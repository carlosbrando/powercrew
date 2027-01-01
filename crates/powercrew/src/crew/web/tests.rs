use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::Instant;

use powercrew_core::crew::api::No;
use serde_json::Value;
use tokio::runtime::Runtime;

use super::*;

const HOST: &str = "mac.example.ts.net";
const ROUTE: &str = r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"mac.example.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:PORT"}}}}FUNNEL}"#;
const ONCE: &str = "00000000-0000-4000-8000-000000000001";

/// A program in the form of a script.
pub fn stand_in(path: &Path, script: &str) {
    fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    // While another test starts a program, this file can still be open for writing there, and then it does not start.
    let start = Instant::now();
    let mut command = Command::new(path);
    command.arg("/dev/null").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    while command.status().is_err() {
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}

/// Remembers what it was asked, and answers with the examples.
struct Examples {
    number: watch::Sender<u64>,
    devices: Mutex<BTreeMap<String, DeviceId>>,
    asked: Mutex<Vec<String>>,
    files: PathBuf,
}

impl Examples {
    fn note(&self, what: String) {
        self.asked.lock().unwrap().push(what);
    }
}

impl Crew for Examples {
    fn number(&self) -> watch::Receiver<u64> {
        self.number.subscribe()
    }

    fn news(&self, device: DeviceId, ask: &Ask) -> Result<Option<News>> {
        self.note(format!("news {ask:?}"));
        let mut news: News = serde_json::from_str(include_str!("../../../tests/http/news.json"))?;
        news.now = *self.number.borrow();
        Ok(self.devices.lock().unwrap().values().any(|known| *known == device).then_some(news))
    }

    fn act(&self, device: DeviceId, act: Act) -> Result<Result<Done, Refusal>> {
        if let Act::Say { text, .. } = &act
            && text == "slow"
        {
            self.note("begins".into());
            sleep(Duration::from_millis(300));
        }
        self.note(format!("{device} {act:?}"));
        match act {
            Act::Forget { .. } => {
                self.devices.lock().unwrap().clear();
                self.number.send_modify(|number| *number += 1);
            }
            Act::Answer { .. } => return Ok(Err(Refusal { status: 409, no: "This was already answered.".into() })),
            Act::Play { .. } => anyhow::bail!("the disk is full"),
            Act::Undo { .. } => panic!("a mistake"),
            _ => {}
        }
        Ok(Ok(Done { ok: true, request: None }))
    }

    fn keep(&self, kind: FileKind, bytes: &[u8]) -> Result<Kept> {
        self.note(format!("keep {kind:?} {}", bytes.len()));
        Ok(Kept { id: "f_9c01".into() })
    }

    fn file(&self, id: &str) -> Result<Option<(PathBuf, FileKind)>> {
        self.note(format!("file {id}"));
        let path = self.files.join(id);
        let kind = if id.starts_with("film") { FileKind::Mp4 } else { FileKind::Text };
        Ok(path.exists().then_some((path, kind)))
    }

    fn device(&self, hash: &str) -> Result<Option<DeviceId>> {
        Ok(self.devices.lock().unwrap().get(hash).copied())
    }

    fn pair(&self, name: &str, hash: &str) -> Result<DeviceId> {
        self.note(format!("pair {name:?}"));
        self.devices.lock().unwrap().insert(hash.to_owned(), 7);
        Ok(7)
    }

    fn subscribe(&self, device: DeviceId, subscription: Option<&Subscription>) -> Result<()> {
        self.note(format!("{device} {}", subscription.unwrap().endpoint));
        Ok(())
    }
}

#[derive(Debug)]
struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Reply {
    fn read(stream: &mut TcpStream) -> Option<Reply> {
        let mut bytes = Vec::new();
        // Whoever is cut off in the middle has still got what came before.
        let _ = stream.read_to_end(&mut bytes);
        let end = bytes.windows(4).position(|part| part == b"\r\n\r\n")?;
        let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
        Some(Reply { status: head.split(' ').nth(1)?.parse().ok()?, head, body: bytes[end + 4..].to_vec() })
    }

    fn header(&self, name: &str) -> &str {
        let lines = self.head.lines().filter_map(|line| line.split_once(": "));
        lines.into_iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map_or("", |(_, value)| value)
    }

    fn json<T: DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body).unwrap()
    }
}

/// A door with a phone that belongs to it.
struct House {
    place: tempfile::TempDir,
    port: u16,
    crew: Arc<Examples>,
    codes: Arc<pair::Codes>,
    secret: String,
    _runtime: Runtime,
}

impl House {
    fn new() -> House {
        House::with(None)
    }

    /// `funnel` is what Tailscale says besides the route, when it is there.
    fn with(funnel: Option<&str>) -> House {
        let place = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let secret = BASE64.encode([5; 32]);
        let crew = Arc::new(Examples {
            number: watch::Sender::new(812),
            devices: Mutex::new(BTreeMap::from([(digest(&secret), 1)])),
            asked: Mutex::default(),
            files: place.path().to_owned(),
        });
        let tailscale = funnel.map(|funnel| {
            stand_in(&place.path().join("tailscale"), include_str!("../../../tests/support/tailscale.sh"));
            fs::write(place.path().join("tailscale.routes"), routes(port, funnel)).unwrap();
            Tailscale(place.path().join("tailscale"))
        });
        let codes = Arc::new(pair::Codes::default());
        let limits = Limits {
            patience: Duration::from_secs(2),
            arrives: Duration::from_secs(3),
            look: Duration::from_millis(50),
        };
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (theirs, asked) = (Arc::clone(&codes), Arc::clone(&crew));
        runtime.spawn(async move {
            serve_within(limits, listener, &format!("https://{HOST}"), tailscale, theirs, asked).await.unwrap();
        });
        House { place, port, crew, codes, secret, _runtime: runtime }
    }

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        stream
    }

    /// Sends the lines as they are.
    fn raw(&self, head: &str, body: &[u8]) -> Option<Reply> {
        let mut stream = self.connect();
        // It can be refused, and the door closed, before all of it is sent.
        let _ = stream.write_all(&[head.as_bytes(), b"\r\n\r\n", body].concat());
        Reply::read(&mut stream)
    }

    fn get(&self, path: &str, more: &str) -> Reply {
        self.raw(&format!("GET {path} HTTP/1.1\r\n{}{more}", self.who()), b"").unwrap()
    }

    fn post(&self, path: &str, body: impl AsRef<[u8]>) -> Reply {
        self.post_as(path, "application/json", body)
    }

    fn post_as(&self, path: &str, kind: &str, body: impl AsRef<[u8]>) -> Reply {
        let (who, size) = (self.who(), body.as_ref().len());
        let head = format!(
            "POST {path} HTTP/1.1\r\n{who}\r\nOrigin: https://{HOST}\r\nContent-Type: {kind}\r\nContent-Length: {size}"
        );
        self.raw(&head, body.as_ref()).unwrap()
    }

    fn who(&self) -> String {
        format!("Host: {HOST}\r\nConnection: close\r\nCookie: other=1; __Host-pc={}", self.secret)
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.crew.asked.lock().unwrap())
    }
}

fn routes(port: u16, funnel: &str) -> String {
    ROUTE.replace("FUNNEL", funnel).replace("PORT", &port.to_string())
}

fn pause(once: &str) -> String {
    format!(r#"{{"do":"pause","once":"{once}","request":12}}"#)
}

#[test]
fn only_its_own_name_is_answered() {
    let house = House::new();
    let (secret, port) = (&house.secret, house.port);
    let ask = |target: &str, hosts: &str| {
        let head = format!("GET {target} HTTP/1.1\r\n{hosts}Connection: close\r\nCookie: __Host-pc={secret}");
        house.raw(&head, b"").unwrap().status
    };
    assert_eq!(ask("/api/news", &format!("Host: {HOST}\r\n")), 200);
    assert_eq!(ask("/", &format!("Host: {HOST}\r\n")), 200);
    for hosts in [
        String::new(),
        format!("Host: 127.0.0.1:{port}\r\n"),
        format!("Host: localhost:{port}\r\n"),
        "Host: evil.example\r\n".into(),
        format!("Host: {HOST}.evil.example\r\n"),
        format!("Host: {HOST}:8443\r\n"),
        format!("Host: {HOST}\r\nHost: evil.example\r\n"),
        format!("Host: evil.example\r\nX-Forwarded-Host: {HOST}\r\n"),
    ] {
        assert_eq!((ask("/", &hosts), ask("/api/news", &hosts)), (421, 421), "{hosts}");
    }
    assert_eq!(ask("http://evil.example/", &format!("Host: {HOST}\r\n")), 421);
    assert_eq!(house.asked().len(), 1);
}

#[test]
fn nobody_is_answered_while_the_world_can_see_it() {
    let news = |house: &House| house.get("/api/news", "").status;
    for funnel in [
        r#","AllowFunnel":{"mac.example.ts.net:443":true}"#,
        r#","Foreground":{"a1":{"TCP":{"8443":{"TCPForward":"127.0.0.1:PORT"}},"AllowFunnel":{"mac.example.ts.net:8443":true}}}"#,
    ] {
        let house = House::with(Some(funnel));
        assert_eq!((news(&house), house.get("/", "").status, house.asked().len()), (503, 503, 0), "{funnel}");
        fs::write(house.place.path().join("tailscale.routes"), routes(house.port, "")).unwrap();
        let start = Instant::now();
        while news(&house) != 200 {
            assert!(start.elapsed() < Duration::from_secs(20), "it stays closed");
        }
    }
    let house = House::with(Some(r#","AllowFunnel":{"mac.example.ts.net:443":false,"mac.example.ts.net:10000":true}"#));
    assert_eq!(news(&house), 200, "what else the owner shows is not our business");
    assert_eq!(house.get("/", "\r\nTailscale-Funnel-Request: ?1").status, 503);
}

#[test]
fn only_our_own_page_changes_something() {
    let house = House::new();
    let (secret, body) = (&house.secret, pause(ONCE));
    let ask = |method: &str, path: &str, more: &str| {
        let size = body.len();
        let who = format!("Host: {HOST}\r\nConnection: close\r\nCookie: __Host-pc={secret}\r\nContent-Length: {size}");
        house.raw(&format!("{method} {path} HTTP/1.1\r\n{who}\r\n{more}"), body.as_bytes()).unwrap().status
    };
    let (ours, json) = (format!("Origin: https://{HOST}"), "Content-Type: application/json");
    for more in [format!("{ours}\r\n{json}"), format!("{ours}\r\n{json}; charset=utf-8\r\nSec-Fetch-Site: same-origin")]
    {
        assert_eq!(ask("POST", "/api/do", &more), 200, "{more}");
    }
    assert_eq!(house.asked().len(), 2);
    for (more, status) in [
        (json.to_owned(), 403),
        (format!("Origin: null\r\n{json}"), 403),
        (format!("Origin: http://{HOST}\r\n{json}"), 403),
        (format!("Origin: https://{HOST}:8443\r\n{json}"), 403),
        (format!("Origin: https://phone.example.ts.net\r\n{json}"), 403),
        (format!("Origin: https://evil.example\r\n{ours}\r\n{json}"), 403),
        (format!("{ours}\r\n{json}\r\nSec-Fetch-Site: same-site"), 403),
        (format!("{ours}\r\n{json}\r\nSec-Fetch-Site: cross-site"), 403),
        (ours.clone(), 415),
        (format!("{ours}\r\nContent-Type: text/plain"), 415),
        (format!("{ours}\r\nContent-Type: application/x-www-form-urlencoded"), 415),
        (format!("{ours}\r\nContent-Type: text/plain; application/json"), 415),
    ] {
        assert_eq!(ask("POST", "/api/do", &more), status, "{more}");
        assert_ne!(ask("POST", "/api/pair", &more), 200, "{more}");
    }
    let good = format!("{ours}\r\n{json}");
    for method in ["PUT", "DELETE", "PATCH", "OPTIONS", "TRACE"] {
        assert_eq!(ask(method, "/api/do", &good), 405, "{method}");
    }
    assert_eq!(ask("GET", "/api/do", &good), 404, "a link changes nothing");
    assert_eq!(ask("POST", "/", &good), 404);
    assert_eq!(house.asked(), [""; 0]);
}

#[test]
fn only_a_phone_that_was_added_is_answered() {
    let mut house = House::new();
    let good = house.secret.clone();
    let mut try_with = |secret: &str| {
        house.secret = secret.to_owned();
        let no = [house.get("/api/news", ""), house.get("/file/film1", ""), house.post("/api/do", pause(ONCE))];
        no.map(|reply| reply.status)
    };
    for bad in ["", &BASE64.encode([6; 32]), &good[1..], &format!("{good}A"), "\"", &digest(&good)] {
        assert_eq!(try_with(bad), [401; 3], "{bad}");
    }
    house.secret = good;
    assert!(house.asked().is_empty());
    let forget = format!(r#"{{"do":"forget","once":"{ONCE}","device":1}}"#);
    assert_eq!((house.get("/api/news", "").status, house.post("/api/do", forget).status), (200, 200));
    let reply = house.get("/api/news", "\r\nAccept-Language: pt-BR,pt;q=0.9");
    assert_eq!(reply.status, 401);
    assert!(reply.json::<No>().no.contains("celular"), "in the language of the phone");
    assert_eq!(house.get("/", "").status, 200, "how else could it be added");
}

#[test]
fn a_phone_is_added_with_a_code_that_works_once() {
    let mut house = House::new();
    house.secret.clear();
    let pair = |house: &House, code: &str| {
        house.post("/api/pair", json_text(&serde_json::json!({"code": code, "name": " i\r\nPhone\u{1b} "})))
    };
    assert_eq!(pair(&house, "").status, 409, "there is no code yet");
    let code = house.codes.new_code();
    assert_eq!(pair(&house, "MADE-UP-CODE").status, 409);
    let reply = pair(&house, &code);
    assert_eq!((reply.status, reply.json::<Value>()), (200, serde_json::json!({"ok": true, "request": null})));
    let (secret, rules) = reply.header("set-cookie").strip_prefix("__Host-pc=").unwrap().split_once("; ").unwrap();
    assert_eq!(rules, "Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=34560000");
    assert_eq!(BASE64.decode(secret).unwrap().len(), 32);
    assert_eq!(pair(&house, &code).status, 409, "it was used");
    assert_eq!(house.asked(), [r#"pair "iPhone""#]);
    let kept = house.crew.devices.lock().unwrap().keys().any(|hash| hash.contains(secret));
    assert!(!kept, "only its hash is kept");

    house.secret = secret.to_owned();
    let first = house.get("/api/news", "");
    assert_eq!(first.header("set-cookie"), reply.header("set-cookie"), "it goes on for another 400 days");
    assert_eq!(house.get("/api/news?since=1", "").header("set-cookie"), "");
    let code = house.codes.new_code();
    let nameless = house.post("/api/pair", format!(r#"{{"code":"{code}","name":" "}}"#)).status;
    assert_eq!((nameless, pair(&house, &code).status), (400, 200), "the code is still good");
}

fn json_text(value: &Value) -> String {
    value.to_string()
}

#[test]
fn what_agents_wrote_can_only_be_looked_at() {
    let house = House::new();
    fs::write(house.place.path().join("page"), "<script>alert(1)</script>").unwrap();
    fs::write(house.place.path().join("crew.db"), "private").unwrap();
    let page = house.get("/file/page", "");
    assert_eq!((page.status, page.header("content-type")), (200, "text/plain; charset=utf-8"));
    for reply in [page, house.get("/", ""), house.get("/api/news", ""), house.get("/nothing", "")] {
        let policy = reply.header("content-security-policy");
        assert!(policy.starts_with("default-src 'none'; script-src 'self';") && !policy.contains("unsafe"), "{policy}");
        assert!(policy.contains("frame-ancestors 'none'"));
        assert_eq!(reply.header("x-content-type-options"), "nosniff");
        assert_eq!(reply.header("cross-origin-resource-policy"), "same-origin");
        assert_eq!(reply.header("access-control-allow-origin"), "");
    }
    house.asked();
    for path in [
        "/file/crew.db",
        "/file/../crew.db",
        "/file/..%2fcrew.db",
        "/file/%2e%2e/crew.db",
        "/file//etc/passwd",
        "/file/",
        "/file/a%00",
        "/../../etc/passwd",
        "//",
        "/app.js/",
        "/api/",
    ] {
        assert_eq!(house.get(path, "").status, 404, "{path}");
    }
    assert!(house.asked().is_empty(), "nobody even looked");
    assert_eq!((house.get("/file/other", "").status, house.asked().len()), (404, 1));

    for (kind, picture, status) in [
        ("image/jpeg", &b"\xFF\xD8\xFF\xE0 a picture"[..], 200),
        ("image/png", b"\x89PNG\r\n\x1a\n a picture", 200),
        ("image/png", b"<svg onload='alert(1)'/>", 415),
        ("image/jpeg", b"", 415),
        ("image/svg+xml", b"\xFF\xD8\xFF\xE0", 415),
        ("text/html", b"\xFF\xD8\xFF\xE0", 415),
    ] {
        assert_eq!(house.post_as("/api/file", kind, picture).status, status, "{kind}");
    }
    assert_eq!(house.asked(), ["keep Jpeg 14", "keep Png 18"]);
}

#[test]
fn a_body_has_a_size_and_an_end() {
    let house = House::new();
    let say = |size: usize| format!(r#"{{"do":"say","once":"{ONCE}","request":1,"text":"{}"}}"#, "a".repeat(size));
    assert_eq!(house.post("/api/do", say(60_000)).status, 200);
    assert_eq!(house.post("/api/do", say(70_000)).status, 413);
    let picture = |size: usize| [&b"\xFF\xD8\xFF"[..], &vec![0; size - 3]].concat();
    assert_eq!(house.post_as("/api/file", "image/jpeg", picture(8 << 20)).status, 200);
    assert_eq!(house.asked().len(), 2);

    let head =
        format!("POST /api/do HTTP/1.1\r\n{}\r\nOrigin: https://{HOST}\r\nContent-Type: application/json", house.who());
    let huge = house.raw(&format!("{head}\r\nContent-Length: 99999999999"), b"{").unwrap();
    assert_eq!(huge.status, 413, "it is not even waited for");
    let mut endless = house.connect();
    write!(endless, "{head}\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
    let chunk = format!("1000\r\n{}\r\n", "a".repeat(0x1000));
    let start = Instant::now();
    while endless.write_all(chunk.as_bytes()).is_ok() {
        assert!(start.elapsed() < Duration::from_secs(20), "it reads for ever");
    }
    let mut slow = house.connect();
    write!(slow, "{head}\r\nContent-Length: 50\r\n\r\n{{").unwrap();
    assert_eq!(Reply::read(&mut slow).unwrap().status, 408);

    for bad in ["", "{", "[]", r#"{"do":"run"}"#, &"[".repeat(60_000), &pause("x\" --flag"), &pause(&ONCE[1..])] {
        assert_eq!(house.post("/api/do", bad).status, 400, "{}", &bad[..bad.len().min(40)]);
    }
    for query in ["since", "since=", "since=-1", "after=a", "since=1&folder=/", "request=99999999999999999999"] {
        assert_eq!(house.get(&format!("/api/news?{query}"), "").status, 400, "{query}");
    }
    assert!(house.asked().is_empty());
}

#[test]
fn a_header_with_a_line_break_is_no_header() {
    let house = House::new();
    for bad in [
        "GET / HTTP/1.1\r\nHost: evil.example\r\n Host: mac.example.ts.net\r\nConnection: close",
        "GET / HTTP/1.1\r\nHost: evil.example\nHost: mac.example.ts.net\r\nConnection: close",
        "GET / HTTP/1.1\r\nHost: mac.example.ts.net\rX: 1\r\nConnection: close",
        "GET / HTTP/1.1\r\nHost : mac.example.ts.net\r\nConnection: close",
        "GET /\r\nHost: mac.example.ts.net HTTP/1.1\r\nConnection: close",
        "hello",
    ] {
        assert!(house.raw(bad, b"").is_none_or(|reply| matches!(reply.status, 400 | 421)), "{bad:?}");
    }
    let many = format!("\r\nX: {}", "a".repeat(1_000_000));
    let long = house.raw(&format!("GET / HTTP/1.1\r\n{}{many}", house.who()), b"");
    assert!(long.as_ref().is_none_or(|reply| reply.status == 431), "{long:?}");
}

#[test]
fn a_hundred_slow_connections_do_not_keep_the_owner_out() {
    let house = House::new();
    // One that waits for news, and was there before all of them.
    let mut waits = house.connect();
    write!(waits, "GET /api/news?since=812 HTTP/1.1\r\n{}\r\n\r\n", house.who()).unwrap();
    let start = Instant::now();
    while house.crew.number.receiver_count() == 0 {
        assert!(start.elapsed() < Duration::from_secs(20));
    }
    let mut slow: Vec<TcpStream> = (0..100)
        .map(|_| {
            let mut stream = house.connect();
            stream.write_all(b"GET / HTTP/1.1\r\nHo").unwrap();
            stream
        })
        .collect();
    let start = Instant::now();
    assert_eq!(house.get("/api/news", "").status, 200);
    assert!(start.elapsed() < Duration::from_secs(5), "it had to wait for them");
    assert_eq!(Reply::read(&mut waits).unwrap().status, 200);
    let gone =
        slow[0].read(&mut [0; 1]).map_or_else(|error| error.kind() == ErrorKind::ConnectionReset, |size| size == 0);
    assert!(gone, "there is no end to them");

    // Films that stopped in the middle, because their phone is out of reach.
    fs::write(house.place.path().join("film1"), vec![1; 20 << 20]).unwrap();
    let _stuck: Vec<TcpStream> = (0..40)
        .map(|_| {
            let mut stream = house.connect();
            write!(stream, "GET /file/film1 HTTP/1.1\r\n{}\r\n\r\n", house.who()).unwrap();
            stream.read_exact(&mut [0; 1]).unwrap();
            stream
        })
        .collect();
    assert_eq!(house.get("/api/news", "").status, 200);
}

#[test]
fn news_come_with_a_change_or_after_a_while() {
    let house = House::new();
    let start = Instant::now();
    let now = |path: &str| house.get(path, "").json::<News>().now;
    assert_eq!((now("/api/news"), now("/api/news?since=811"), now("/api/news?since=813")), (812, 812, 812));
    assert!(start.elapsed() < Duration::from_secs(2), "they come at once");
    house.asked();

    let start = Instant::now();
    assert_eq!(now("/api/news?since=812&request=12&after=340"), 812);
    assert!(start.elapsed() >= Duration::from_secs(2));
    assert_eq!(house.asked(), ["news Ask { since: Some(812), request: Some(12), after: Some(340) }"]);

    let wait = || {
        let mut stream = house.connect();
        write!(stream, "GET /api/news?since=812 HTTP/1.1\r\n{}\r\n\r\n", house.who()).unwrap();
        let start = Instant::now();
        while house.crew.number.receiver_count() == 0 {
            assert!(start.elapsed() < Duration::from_secs(20));
        }
        (stream, Instant::now())
    };
    let (stream, _) = wait();
    stream.shutdown(Shutdown::Both).unwrap();
    drop(stream);
    let start = Instant::now();
    while house.crew.number.receiver_count() > 0 {
        assert!(start.elapsed() < Duration::from_secs(20));
    }
    assert!(house.asked().is_empty(), "the phone left, and nobody was asked for its news");

    let (mut stream, start) = wait();
    house.crew.number.send_replace(813);
    assert_eq!(Reply::read(&mut stream).unwrap().json::<News>().now, 813);
    assert!(start.elapsed() < Duration::from_secs(2), "it did not wait to the end");

    house.crew.number.send_replace(812);
    let (mut stream, _) = wait();
    house.post("/api/do", format!(r#"{{"do":"forget","once":"{ONCE}","device":1}}"#));
    assert_eq!(Reply::read(&mut stream).unwrap().status, 401, "a phone that was removed hears nothing more");
}

#[test]
fn a_film_comes_in_parts_and_whole() {
    let house = House::new();
    let film: Vec<u8> = (0..300_000_u32).map(|n| (n / 7) as u8).collect();
    fs::write(house.place.path().join("film1"), &film).unwrap();
    let whole = house.get("/file/film1", "");
    assert_eq!((whole.status, whole.header("content-type")), (200, "video/mp4"));
    assert_eq!((whole.header("accept-ranges"), whole.header("content-length")), ("bytes", "300000"));
    assert!(whole.body == film);
    let part = house.get("/file/film1", "\r\nRange: bytes=0-1");
    assert_eq!((part.status, part.header("content-range")), (206, "bytes 0-1/300000"));
    assert_eq!((part.header("content-length"), &part.body[..]), ("2", &film[..2]));
    let end = house.get("/file/film1", "\r\nRange: bytes=100000-");
    assert_eq!((end.status, end.header("content-range")), (206, "bytes 100000-299999/300000"));
    assert!(end.body == film[100_000..]);
    let beyond = house.get("/file/film1", "\r\nRange: bytes=300000-");
    assert_eq!((beyond.status, beyond.header("content-range"), beyond.body.len()), (416, "bytes */300000", 0));
    let head = house.raw(&format!("HEAD /file/film1 HTTP/1.1\r\n{}", house.who()), b"").unwrap();
    assert_eq!((head.status, head.header("content-length"), head.body.len()), (200, "300000", 0));
}

#[test]
fn the_page_is_sent_once_for_each_version() {
    let house = House::new();
    let page = house.get("/app.js", "");
    assert_eq!((page.status, page.header("content-type")), (200, "text/javascript; charset=utf-8"));
    assert_eq!(page.body, app::file("/app.js").unwrap().1);
    let again = house.get("/app.js", &format!("\r\nIf-None-Match: {}", page.header("etag")));
    assert_eq!((again.status, again.body.len()), (304, 0));
    assert_eq!(house.get("/app.js", "\r\nIf-None-Match: \"old\"").status, 200);
}

#[test]
fn every_example_of_the_phone_gets_its_answer() {
    let house = House::new();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/http");
    for file in fs::read_dir(&folder).unwrap() {
        let file = file.unwrap();
        let name = file.file_name().into_string().unwrap();
        if name.starts_with("do-") && name != "do-forget.json" {
            let reply = house.post("/api/do", fs::read(file.path()).unwrap());
            let expected = match name.as_str() {
                "do-answer.json" => (409, "This was already answered."),
                "do-play.json" | "do-undo.json" => (500, "The Mac could not do this now. Try again."),
                _ => (200, ""),
            };
            let no = reply.json::<Value>()["no"].as_str().unwrap_or_default().to_owned();
            assert_eq!((reply.status, &*no), expected, "{name}");
        }
    }
    assert_eq!(house.asked().len(), 9);
    let subscription = fs::read_to_string(folder.join("subscription.json")).unwrap();
    let with_more = subscription.replacen('{', r#"{"expirationTime":null,"#, 1);
    assert_eq!(house.post("/api/push", &with_more).status, 200);
    let other = subscription.replace("web.push.apple.com", "127.0.0.1:631");
    assert_eq!(house.post("/api/push", other).status, 400);
    assert_eq!(house.asked(), ["1 https://web.push.apple.com/made-up"]);
}

#[test]
fn what_the_phone_asked_is_done_also_when_it_leaves() {
    let house = House::new();
    let body = format!(r#"{{"do":"say","once":"{ONCE}","request":1,"text":"slow"}}"#);
    let mut stream = house.connect();
    let kind = format!("Origin: https://{HOST}\r\nContent-Type: application/json\r\nContent-Length: {}", body.len());
    write!(stream, "POST /api/do HTTP/1.1\r\n{}\r\n{kind}\r\n\r\n{body}", house.who()).unwrap();
    let start = Instant::now();
    let until = |count: usize| {
        while house.crew.asked.lock().unwrap().len() < count {
            assert!(start.elapsed() < Duration::from_secs(20), "it was dropped half way");
            sleep(Duration::from_millis(5));
        }
    };
    until(1);
    drop(stream);
    until(2);
}

#[test]
fn it_only_opens_where_tailscale_can_bring_somebody() {
    for (listen, address) in [("0.0.0.0:0", "https://mac.example.ts.net"), ("127.0.0.1:0", "http://mac.example.ts.net")]
    {
        let listener = TcpListener::bind(listen).unwrap();
        let crew = Arc::new(Examples {
            number: watch::Sender::new(1),
            devices: Mutex::default(),
            asked: Mutex::default(),
            files: PathBuf::new(),
        });
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(serve(listener, address.into(), Arc::default(), crew)).unwrap_err();
    }
    for (address, host) in [
        ("https://mac.example.ts.net", Some("mac.example.ts.net")),
        ("https://mac.example.ts.net/", Some("mac.example.ts.net")),
        ("https://mac.example.ts.net:8443", Some("mac.example.ts.net:8443")),
        ("https://", None),
        ("https://mac.example.ts.net/crew", None),
        ("https://me@mac.example.ts.net", None),
        ("https://mac.example.ts.net:port", None),
    ] {
        assert_eq!(authority(address), host, "{address}");
    }
}

#[test]
fn a_notice_opens_the_page_of_its_request() {
    assert_eq!(page("https://mac.example.ts.net", Some(14)), "https://mac.example.ts.net/#/r/14");
    assert_eq!(page("https://mac.example.ts.net", None), "https://mac.example.ts.net/#/mac");
}
