//! The signals that reach this process while a command waits or runs, and who sent them.

use std::ffi::{c_int, c_void};
use std::future::pending;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::ptr;
use std::sync::atomic::{AtomicI32, Ordering};

use powercrew_core::proto::ProcId;

/// Those that ask a program to stop, and those that want something else from it.
const HEARD: [c_int; 6] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT, libc::SIGUSR1, libc::SIGUSR2];

#[derive(Clone, Copy, Debug)]
pub struct Heard {
    pub number: i32,
    /// The process that sent it. 0 is the system.
    pub sender: i32,
}

impl Heard {
    pub fn asks_to_stop(self) -> bool {
        matches!(self.number, libc::SIGINT | libc::SIGTERM | libc::SIGHUP)
    }

    /// Whether one of these processes sent it, to us alone. macOS does not say who it was when we were stopped, as we are
    /// while a job around us is paused. The system itself never sends SIGTERM.
    pub fn is_from(self, watchers: &[ProcId]) -> bool {
        let is_unknown = self.sender == 0 && self.number == libc::SIGTERM;
        watchers.iter().any(|watcher| is_unknown || watcher.pid == self.sender)
    }

    /// Whether somebody pressed Ctrl-C or Ctrl-\ in the terminal. Everybody who is in front there hears it.
    pub fn is_a_key(self) -> bool {
        matches!(self.number, libc::SIGINT | libc::SIGQUIT) && powercrew_host::is_from_keyboard(self.sender)
    }
}

pub struct Signals {
    inbox: tokio::net::UnixDatagram,
    /// What the handler writes to, for as long as it listens.
    _outbox: UnixDatagram,
    listening: Vec<c_int>,
    /// Whether Ctrl-C was among them.
    pub interrupted: bool,
}

impl Signals {
    pub fn listen() -> io::Result<Signals> {
        let (inbox, outbox) = UnixDatagram::pair()?;
        inbox.set_nonblocking(true)?;
        outbox.set_nonblocking(true)?;
        let inbox = tokio::net::UnixDatagram::from_std(inbox)?;
        OUTBOX.store(outbox.as_raw_fd(), Ordering::SeqCst);
        let listening = HEARD.into_iter().filter(|number| listen_to(*number)).collect();
        Ok(Signals { inbox, _outbox: outbox, listening, interrupted: false })
    }

    /// The next one. Safe to drop half way.
    pub async fn next(&mut self) -> Heard {
        let mut news = [0; 8];
        if self.inbox.recv(&mut news).await.is_err() {
            pending::<()>().await;
        }
        let [number, sender] = [0, 4].map(|at| i32::from_ne_bytes(news[at..at + 4].try_into().expect("four bytes")));
        self.interrupted |= number == libc::SIGINT;
        Heard { number, sender }
    }

    /// The next one that ends the wait for a turn. The others are for a command that did not start yet.
    pub async fn give_up(&mut self) -> i32 {
        loop {
            let number = self.next().await.number;
            if !matches!(number, libc::SIGUSR1 | libc::SIGUSR2) {
                return number;
            }
        }
    }
}

impl Drop for Signals {
    fn drop(&mut self) {
        for number in &self.listening {
            // SAFETY: a plain signal setting. Nobody writes to the socket after it.
            unsafe { libc::signal(*number, libc::SIG_DFL) };
        }
    }
}

/// Where the handler leaves the news.
static OUTBOX: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_signal(number: c_int, info: *mut libc::siginfo_t, _: *mut c_void) {
    // SAFETY: the system hands over a valid `info`, and `send` is one of the few things allowed in here.
    unsafe {
        let news = [number, (*info).si_pid()];
        libc::send(OUTBOX.load(Ordering::SeqCst), news.as_ptr().cast(), size_of_val(&news), 0);
    }
}

/// `nohup` and scripts tell a command to ignore a signal. Listening to it would undo that, for the command as well.
fn listen_to(number: c_int) -> bool {
    // SAFETY: an all-zero `sigaction` is valid, and the handler does nothing that is not allowed in one.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        libc::sigaction(number, ptr::null(), &mut now);
        if now.sa_sigaction == libc::SIG_IGN {
            return false;
        }
        let mut ours: libc::sigaction = std::mem::zeroed();
        ours.sa_sigaction = on_signal as *const () as libc::sighandler_t;
        ours.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
        libc::sigaction(number, &ours, ptr::null_mut()) == 0
    }
}
