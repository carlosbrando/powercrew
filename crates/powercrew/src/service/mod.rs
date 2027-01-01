//! The service: it counts turns, watches the machine and decides. One thread decides, so the rules never race.

mod engine;
mod helpers;
mod scan;

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::pin::pin;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use powercrew_core::proto::{ToClient, ToService};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;
use tokio::time::{MissedTickBehavior, interval, timeout};

use self::engine::{ConnId, Engine};
pub use self::helpers::PRETEND;
pub use self::helpers::show_notification;
use self::helpers::{keep_log_small, log, starter_left};
use crate::paths::{Home, name_of};

/// Something for the engine to deal with.
#[allow(clippy::large_enum_variant, reason = "most of them are the large one")]
enum Event {
    Opened { conn: ConnId, pid: Option<i32>, out: mpsc::Sender<ToClient> },
    Said { conn: ConnId, message: ToService },
    Closed { conn: ConnId },
    Power(Option<bool>),
}

/// A message is a few hundred bytes. Anything longer is a mistake.
const LONGEST_LINE: u64 = 1 << 20;
/// Messages waiting for a client that does not read. Past this, it is cut off.
const BACKLOG: usize = 256;

pub fn run(home: &Home) -> Result<i32> {
    home.create()?;
    let _lock = only_one(home)?;
    keep_log_small(home);
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    runtime.block_on(serve(home))?;
    // A helper that is still busy must not keep the service from leaving.
    runtime.shutdown_timeout(Duration::from_secs(1));
    Ok(0)
}

fn only_one(home: &Home) -> Result<File> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(home.service_lock())?;
    // SAFETY: the descriptor belongs to `file`, which is alive.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        bail!("the service is already running");
    }
    Ok(file)
}

fn listen(home: &Home) -> Result<UnixListener> {
    let path = home.socket()?;
    // We hold the lock, so whoever left it is gone.
    match fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error).context("cannot clear the socket"),
        _ => {}
    }
    let listener = UnixListener::bind(&path).with_context(|| format!("cannot listen at {}", name_of(&path)))?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

async fn serve(home: &Home) -> Result<()> {
    let (events, mut inbox) = mpsc::channel(1024);
    let mut engine = Engine::new(home.clone(), events.clone())?;
    let listener = listen(home)?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut starter_left = pin!(starter_left());
    let mut tick = interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut next: ConnId = 0;
    log(&format!("powercrew {} is watching", env!("CARGO_PKG_VERSION")));
    loop {
        tokio::select! {
            _ = tick.tick() => engine.tick(),
            Some(event) = inbox.recv() => engine.handle(event),
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    next += 1;
                    welcome(stream, next, &events);
                }
                Err(error) => {
                    log(&format!("cannot accept a connection: {error}"));
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            _ = terminate.recv() => break,
            _ = interrupt.recv() => break,
            () = &mut starter_left => break,
        }
    }
    engine.say_goodbye();
    // Time for the last messages to leave.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let _ = fs::remove_file(home.socket()?);
    log("stopped");
    Ok(())
}

/// Serves one client. The folder is closed to other users already; this check does not depend on it.
fn welcome(stream: UnixStream, conn: ConnId, events: &mpsc::Sender<Event>) {
    let Ok(peer) = stream.peer_cred() else { return };
    if peer.uid() != powercrew_host::user() {
        log("another user tried to connect");
        return;
    }
    let pid = peer.pid();
    let events = events.clone();
    let (reader, mut writer) = stream.into_split();
    let (out, mut outbox) = mpsc::channel::<ToClient>(BACKLOG);
    tokio::spawn(async move {
        while let Some(message) = outbox.recv().await {
            let Ok(mut line) = serde_json::to_string(&message) else { continue };
            line.push('\n');
            if !matches!(timeout(Duration::from_secs(5), writer.write_all(line.as_bytes())).await, Ok(Ok(()))) {
                break;
            }
        }
    });
    tokio::spawn(async move {
        if events.send(Event::Opened { conn, pid, out }).await.is_err() {
            return;
        }
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        loop {
            line.clear();
            match (&mut reader).take(LONGEST_LINE).read_line(&mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) if !line.ends_with('\n') => break,
                Ok(_) => {}
            }
            // A newer command may say things this version does not know.
            if let Ok(message) = serde_json::from_str(&line)
                && events.send(Event::Said { conn, message }).await.is_err()
            {
                break;
            }
        }
        let _ = events.send(Event::Closed { conn }).await;
    });
}
