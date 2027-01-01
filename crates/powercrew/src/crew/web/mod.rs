//! The phone: addresses, the cookie, who may ask, and files. It listens on this computer only, and Tailscale brings the
//! phone there.

mod answer;
pub mod app;
pub mod pair;
pub mod push;
mod tailscale;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::convert::Infallible;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;
use http_body_util::{BodyExt, LengthLimitError, Limited};
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::{
    ACCEPT_LANGUAGE, CONTENT_TYPE, COOKIE, HOST, HeaderMap, HeaderName, HeaderValue, ORIGIN, SET_COOKIE,
};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use powercrew_core::crew::api::{Act, Ask, Done, FileKind, Kept, News, Pair, Subscription};
use powercrew_core::crew::{DeviceId, RequestId};
use ring::rand::{SecureRandom, SystemRandom};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::task::{AbortHandle, JoinSet, spawn_blocking};
use tokio::time::{sleep, timeout};

use self::answer::Answer;
use self::tailscale::Tailscale;
use crate::text::{self, Lang};

/// What the web asks of the crew. All of them come back at once and can wait for the disk, so they are called where that
/// harms nobody. An error is a trouble of the computer: the phone gets a 500 and tries again.
pub trait Crew: Send + Sync + 'static {
    /// The number of the last news. It changes when there are some.
    fn number(&self) -> watch::Receiver<u64>;
    /// `None`: this device was forgotten.
    fn news(&self, device: DeviceId, ask: &Ask) -> Result<Option<News>>;
    /// It is on the disk when this comes back. The same `once` gets the same answer.
    fn act(&self, device: DeviceId, act: Act) -> Result<Result<Done, Refusal>>;
    /// Keeps a picture. Its content was checked.
    fn keep(&self, kind: FileKind, bytes: &[u8]) -> Result<Kept>;
    fn file(&self, id: &str) -> Result<Option<(PathBuf, FileKind)>>;

    /// Whose cookie has this hash.
    fn device(&self, hash: &str) -> Result<Option<DeviceId>>;
    fn pair(&self, name: &str, hash: &str) -> Result<DeviceId>;
    /// `None` after the phone said that it is gone.
    fn subscribe(&self, device: DeviceId, subscription: Option<&Subscription>) -> Result<()>;
}

/// An act that was not done, with its status and a sentence for the owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// 404: it is gone. 409: too late, or not now.
    pub status: u16,
    pub no: String,
}

/// More than a family of phones needs.
const CONNECTIONS: usize = 32;
/// Tailscale closes a connection that nobody uses after 90 seconds. It has to be the first to do so, or a touch could
/// run into a door that is just closing.
const IDLE: Duration = Duration::from_secs(100);
/// How often to look whether Tailscale shows us to the world.
const LOOK: Duration = Duration::from_secs(60);
/// How long the phone waits for news, see `Ask`.
const PATIENCE: Duration = Duration::from_secs(25);
/// The time in which a body has to arrive.
const ARRIVES: Duration = Duration::from_secs(60);
const LONGEST_TEXT: usize = 64 << 10;
const LARGEST_PICTURE: usize = 8 << 20;
const LONGEST_NAME: usize = 40;

/// Only this exact name, for https and the whole site, so no other page or program can put one there.
const SECRET: &str = "__Host-pc=";
/// Browsers keep nothing for longer than 400 days. Each start of the page begins them again.
const COOKIE_RULES: &str = "Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=34560000";

/// Answers until the program ends. `address` is the only one that it answers to, such as
/// `https://mac.example.ts.net`. While Tailscale shows it to the whole world, it answers nobody.
pub async fn serve<C: Crew>(
    listener: TcpListener,
    address: String,
    codes: Arc<pair::Codes>,
    crew: Arc<C>,
) -> Result<()> {
    let limits = Limits { patience: PATIENCE, arrives: ARRIVES, look: LOOK };
    serve_within(limits, listener, &address, Tailscale::find(), codes, crew).await
}

/// How long everything may take.
struct Limits {
    patience: Duration,
    arrives: Duration,
    look: Duration,
}

async fn serve_within<C: Crew>(
    limits: Limits,
    listener: TcpListener,
    address: &str,
    tailscale: Option<Tailscale>,
    codes: Arc<pair::Codes>,
    crew: Arc<C>,
) -> Result<()> {
    let host = authority(address).context("`address` in the settings has to look like https://mac.example.ts.net")?;
    let listens = listener.local_addr()?;
    

    listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let origin = format!("https://{host}");
    let door = Arc::new(Door { host: host.to_owned(), origin, public: AtomicBool::new(false), limits, codes, crew });
    door.look(tailscale.as_ref(), listens.port()).await;
    let look = async {
        loop {
            sleep(door.limits.look).await;
            door.look(tailscale.as_ref(), listens.port()).await;
        }
    };
    tokio::select! {
        () = open(listener, &door) => {}
        () = look => {}
    }
    Ok(())
}

/// The name of an address, with its port when it has one.
fn authority(address: &str) -> Option<&str> {
    let host = address.strip_prefix("https://")?.trim_end_matches('/');
    let (name, port) = host.split_once(':').unwrap_or((host, "443"));
    (tailscale::is_host(name) && port.parse::<u16>().is_ok()).then_some(host)
}

/// The page of a request, for a notice.
pub fn page(address: &str, request: Option<RequestId>) -> String {
    match request {
        Some(request) => format!("{address}/#/r/{request}"),
        None => format!("{address}/#/mac"),
    }
}

/// Somebody who is connected.
struct Guest {
    /// Whether a phone of the owner ever asked something through it.
    known: Arc<AtomicBool>,
    task: AbortHandle,
}

/// Lets everybody in. When it is full, whoever came first has to go, and those before all others who never showed who they
/// are. So nobody keeps the owner out by holding connections open. A phone that is cut off asks again.
async fn open<C: Crew>(listener: tokio::net::TcpListener, door: &Arc<Door<C>>) {
    let mut guests: VecDeque<Guest> = VecDeque::new();
    // Everybody leaves when this is dropped.
    let mut tasks = JoinSet::new();
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            // Too many open files, which passes.
            sleep(Duration::from_millis(100)).await;
            continue;
        };
        while tasks.try_join_next().is_some() {}
        guests.retain(|guest| !guest.task.is_finished());
        if guests.len() >= CONNECTIONS {
            let stranger = guests.iter().position(|guest| !guest.known.load(Relaxed));
            if let Some(guest) = guests.remove(stranger.unwrap_or_default()) {
                guest.task.abort();
            }
        }
        let known = Arc::new(AtomicBool::new(false));
        let task = tasks.spawn(talk(stream, Arc::clone(door), Arc::clone(&known)));
        guests.push_back(Guest { known, task });
    }
}

async fn talk<C: Crew>(stream: TcpStream, door: Arc<Door<C>>, known: Arc<AtomicBool>) {
    let service = service_fn(|request| async {
        let lang = language(request.headers());
        let answer = door.answer(request, &known).await;
        Ok::<_, Infallible>(answer.unwrap_or_else(|status| answer::no(status, pair::refused(lang, status))))
    });
    // An error is a phone that left or somebody who does not speak HTTP. Both are normal.
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(IDLE)
        .max_buf_size(LONGEST_TEXT)
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

/// For the few sentences that are not of the crew. A phone that is not known cannot ask for the language of the owner.
fn language(headers: &HeaderMap) -> Lang {
    Lang::from_locale(headers.get(ACCEPT_LANGUAGE).and_then(|value| value.to_str().ok()).unwrap_or_default())
}

struct Door<C> {
    /// The only name that it answers to.
    host: String,
    /// The only page that may change something.
    origin: String,
    /// Tailscale shows it to the whole world.
    public: AtomicBool,
    limits: Limits,
    codes: Arc<pair::Codes>,
    crew: Arc<C>,
}

impl<C: Crew> Door<C> {
    async fn look(&self, tailscale: Option<&Tailscale>, port: u16) {
        let Some(tailscale) = tailscale.cloned() else { return };
        // When it does not answer, what was true before is the best guess.
        if let Ok(Some(public)) = spawn_blocking(move || tailscale.is_public(port)).await {
            self.public.store(public, Relaxed);
        }
    }

    /// Every rule about who may ask is in here and in `check`, before anything is done.
    async fn answer(&self, request: Request<Incoming>, known: &AtomicBool) -> Result<Answer, StatusCode> {
        self.check(&request)?;
        let (head, body) = request.into_parts();
        let (path, headers) = (head.uri.path(), &head.headers);
        let changes = head.method == Method::POST;
        if !changes && let Some((kind, bytes)) = app::file(path) {
            return Ok(answer::page(kind, bytes, headers));
        }
        if changes && path == "/api/pair" {
            return self.pair(self.read_json(body).await?).await;
        }
        let secret = secret(headers).ok_or(StatusCode::UNAUTHORIZED)?;
        let hash = digest(secret);
        let device = self.ask(move |crew| crew.device(&hash)).await?.ok_or(StatusCode::UNAUTHORIZED)?;
        known.store(true, Relaxed);
        match (changes, path) {
            (false, "/api/news") => {
                let ask = ask(head.uri.query().unwrap_or_default()).ok_or(StatusCode::BAD_REQUEST)?;
                let mut answer = answer::json(StatusCode::OK, &self.news(device, ask).await?);
                if ask.since.is_none() {
                    set_secret(&mut answer, secret);
                }
                Ok(answer)
            }
            (true, "/api/do") => {
                let act = self.read_json(body).await?;
                if !is_uuid(once(&act)) {
                    return Err(StatusCode::BAD_REQUEST);
                }
                Ok(match self.ask(move |crew| crew.act(device, act)).await? {
                    Ok(done) => answer::json(StatusCode::OK, &done),
                    Err(refusal) => {
                        answer::no(StatusCode::from_u16(refusal.status).unwrap_or(StatusCode::CONFLICT), &refusal.no)
                    }
                })
            }
            (true, "/api/file") => {
                let picture = self.read(body, LARGEST_PICTURE).await?;
                let kind = kind_of(&picture).ok_or(StatusCode::UNSUPPORTED_MEDIA_TYPE)?;
                let kept = self.ask(move |crew| crew.keep(kind, &picture)).await?;
                Ok(answer::json(StatusCode::OK, &kept))
            }
            (true, "/api/push") => {
                let subscription: Subscription = self.read_json(body).await?;
                push::origin(&subscription.endpoint).ok_or(StatusCode::BAD_REQUEST)?;
                self.ask(move |crew| crew.subscribe(device, Some(&subscription))).await?;
                Ok(answer::json(StatusCode::OK, &Done { ok: true, request: None }))
            }
            (false, path) => {
                let id = path.strip_prefix("/file/").filter(|id| is_id(id)).ok_or(StatusCode::NOT_FOUND)?.to_owned();
                let (headers, only_head) = (headers.clone(), head.method == Method::HEAD);
                let file = self.ask(move |crew| {
                    let Some((path, kind)) = crew.file(&id)? else { return Ok(None) };
                    Ok(Some(answer::file(&path, kind, &headers, only_head)?))
                });
                file.await?.ok_or(StatusCode::NOT_FOUND)
            }
            (true, _) => Err(StatusCode::NOT_FOUND),
        }
    }

    /// What holds for every request, also from this computer: any program and any open web page can reach the port.
    fn check(&self, request: &Request<Incoming>) -> Result<(), StatusCode> {
        let headers = request.headers();
        let only = |name: HeaderName| {
            let mut all = headers.get_all(name).iter().map(HeaderValue::as_bytes);
            all.next().filter(|_| all.next().is_none())
        };
        // The first one can change between two looks, and the second one is on each request.
        if self.public.load(Relaxed) || headers.contains_key("tailscale-funnel-request") {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        // A page elsewhere can lead its own name here. What the browser then says is that name.
        if request.uri().authority().is_some() || only(HOST) != Some(self.host.as_bytes()) {
            return Err(StatusCode::MISDIRECTED_REQUEST);
        }
        if matches!(*request.method(), Method::GET | Method::HEAD) {
            return Ok(());
        }
        if request.method() != Method::POST {
            return Err(StatusCode::METHOD_NOT_ALLOWED);
        }
        let site = headers.get("sec-fetch-site");
        if only(ORIGIN) != Some(self.origin.as_bytes()) || site.is_some_and(|site| site != "same-origin") {
            return Err(StatusCode::FORBIDDEN);
        }
        // A form of another page can send none of these.
        let kind = only(CONTENT_TYPE).and_then(|kind| kind.split(|c| *c == b';').next()).unwrap_or_default();
        let is_right = match request.uri().path() {
            "/api/file" => matches!(kind, b"image/jpeg" | b"image/png"),
            _ => kind.trim_ascii() == b"application/json",
        };
        if is_right { Ok(()) } else { Err(StatusCode::UNSUPPORTED_MEDIA_TYPE) }
    }

    async fn pair(&self, pair: Pair) -> Result<Answer, StatusCode> {
        let name: String = pair.name.trim().chars().filter(|c| !c.is_control()).take(LONGEST_NAME).collect();
        if name.is_empty() {
            return Err(StatusCode::BAD_REQUEST);
        }
        if !self.codes.take(&pair.code) {
            return Err(StatusCode::CONFLICT);
        }
        let mut secret = [0; 32];
        SystemRandom::new().fill(&mut secret).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let secret = BASE64.encode(secret);
        let hash = digest(&secret);
        self.ask(move |crew| crew.pair(&name, &hash)).await?;
        let mut answer = answer::json(StatusCode::OK, &Done { ok: true, request: None });
        set_secret(&mut answer, &secret);
        Ok(answer)
    }

    /// Waits for news, when the phone has the last ones. If the phone leaves, this is dropped.
    async fn news(&self, device: DeviceId, ask: Ask) -> Result<News, StatusCode> {
        let mut number = self.crew.number();
        let last = *number.borrow_and_update();
        if ask.since == Some(last) {
            let _ = timeout(self.limits.patience, number.changed()).await;
        }
        self.ask(move |crew| crew.news(device, &ask)).await?.ok_or(StatusCode::UNAUTHORIZED)
    }

    /// Asks the crew where waiting for the disk harms nobody. It is done to the end, also when the phone leaves.
    async fn ask<T: Send + 'static>(
        &self,
        question: impl FnOnce(&C) -> Result<T> + Send + 'static,
    ) -> Result<T, StatusCode> {
        let crew = Arc::clone(&self.crew);
        match spawn_blocking(move || question(&crew)).await {
            Ok(Ok(answer)) => return Ok(answer),
            Ok(Err(error)) => text::say(format!("the phone got no answer: {error:#}")),
            Err(_) => text::say("the phone got no answer, because of a mistake in powercrew"),
        }
        Err(StatusCode::INTERNAL_SERVER_ERROR)
    }

    async fn read_json<T: DeserializeOwned>(&self, body: Incoming) -> Result<T, StatusCode> {
        let text = self.read(body, LONGEST_TEXT).await?;
        serde_json::from_slice(&text).map_err(|_| StatusCode::BAD_REQUEST)
    }

    async fn read(&self, body: Incoming, limit: usize) -> Result<Bytes, StatusCode> {
        if body.size_hint().lower() > limit as u64 {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        match timeout(self.limits.arrives, Limited::new(body, limit).collect()).await {
            Ok(Ok(body)) => Ok(body.to_bytes()),
            Ok(Err(error)) if error.is::<LengthLimitError>() => Err(StatusCode::PAYLOAD_TOO_LARGE),
            Ok(Err(_)) => Err(StatusCode::BAD_REQUEST),
            Err(_) => Err(StatusCode::REQUEST_TIMEOUT),
        }
    }
}

/// What proves who asks. Anything that we did not make is not looked up.
fn secret(headers: &HeaderMap) -> Option<&str> {
    let lines = headers.get_all(COOKIE).iter().filter_map(|line| line.to_str().ok());
    let secret = lines.flat_map(|line| line.split(';')).find_map(|cookie| cookie.trim().strip_prefix(SECRET))?;
    (secret.len() == 43 && is_id(secret)).then_some(secret)
}

fn set_secret(answer: &mut Answer, secret: &str) {
    let cookie = format!("{SECRET}{secret}; {COOKIE_RULES}").parse().expect("letters and digits");
    answer.headers_mut().insert(SET_COOKIE, cookie);
}

/// What is kept of a secret, so that the database alone opens nothing.
fn digest(secret: &str) -> String {
    answer::hex(&Sha256::digest(secret))
}

fn ask(query: &str) -> Option<Ask> {
    let mut ask = Ask::default();
    for part in query.split('&').filter(|part| !part.is_empty()) {
        let (name, value) = part.split_once('=')?;
        match name {
            "since" => ask.since = Some(value.parse().ok()?),
            "request" => ask.request = Some(value.parse().ok()?),
            "after" => ask.after = Some(value.parse().ok()?),
            _ => return None,
        }
    }
    Some(ask)
}

fn once(act: &Act) -> &str {
    match act {
        Act::New { once, .. } | Act::Say { once, .. } | Act::Answer { once, .. } | Act::Play { once, .. } => once,
        Act::Pause { once, .. } | Act::Go { once, .. } | Act::Drop { once, .. } | Act::Undo { once, .. } => once,
        Act::Forget { once, .. } | Act::TestNotice { once } => once,
    }
}

/// It becomes the name of the message for other programs.
fn is_uuid(text: &str) -> bool {
    let is_right =
        |(place, c): (usize, u8)| if matches!(place, 8 | 13 | 18 | 23) { c == b'-' } else { c.is_ascii_hexdigit() };
    text.len() == 36 && text.bytes().enumerate().all(is_right)
}

/// Nothing with a dot or a slash can be one, so no id is a path.
fn is_id(text: &str) -> bool {
    (1..=64).contains(&text.len()) && text.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}

fn kind_of(picture: &[u8]) -> Option<FileKind> {
    if picture.starts_with(b"\xFF\xD8\xFF") {
        Some(FileKind::Jpeg)
    } else if picture.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(FileKind::Png)
    } else {
        None
    }
}
