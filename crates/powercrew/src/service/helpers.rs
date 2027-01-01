//! Small things the service asks the system to do.

use std::fs::File;
use std::future::pending;
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{fs, io};

use powercrew_core::units::size;
use powercrew_host::{Memory, Tree, signal_family};
use tokio::sync::oneshot;

use crate::paths::{Home, tilde};

/// Writes a line to the log, with the time.
pub fn log(text: &str) {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    // The disk can be full, and that is no reason to stop.
    let _ = writeln!(io::stderr(), "{} {}", timestamp(seconds), tilde(text));
}

/// The log is opened by whoever starts the service, so it is emptied in place.
pub fn keep_log_small(home: &Home) {
    const LARGEST: u64 = 5 << 20;
    if fs::metadata(home.log()).is_ok_and(|meta| meta.len() > LARGEST)
        && let Ok(file) = File::options().write(true).open(home.log())
    {
        let _ = file.set_len(0);
    }
}

pub fn changed_at(file: &Path) -> Option<SystemTime> {
    fs::metadata(file).and_then(|meta| meta.modified()).ok()
}

/// The memory of this computer, or a made up one: `selftest` and the tests cannot fill a real one.
pub fn memory() -> io::Result<Memory> {
    match std::env::var_os(PRETEND) {
        None => powercrew_host::memory(),
        Some(path) => pretended(&fs::read_to_string(path)?)
            .ok_or_else(|| io::Error::other(format!("{PRETEND} must hold ram, demand, level and swap"))),
    }
}

/// Names a file with four numbers: ram, demand, level and swap.
pub const PRETEND: &str = "POWERCREW_PRETEND";

/// While pretending, only programs in the same folder are recognised, so that what else runs here does not matter.
pub fn pretended_folder() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os(PRETEND)?).parent()?.to_owned();
    Some(fs::canonicalize(&folder).unwrap_or(folder))
}

/// Ends when whoever started a service that pretends is gone, even if it was killed. That one holds the other end of a
/// pipe at our standard input, and the system closes it.
pub async fn starter_left() {
    let input = io::stdin().as_fd().try_clone_to_owned().map(File::from);
    let is_pipe = |input: &File| input.metadata().is_ok_and(|input| input.file_type().is_fifo());
    let leash = input.ok().filter(|input| std::env::var_os(PRETEND).is_some() && is_pipe(input));
    let Some(mut leash) = leash else { return pending().await };
    let (held, released) = oneshot::channel::<()>();
    std::thread::spawn(move || {
        let _ = io::copy(&mut leash, &mut io::sink());
        drop(held);
    });
    let _ = released.await;
}

fn pretended(text: &str) -> Option<Memory> {
    let numbers: Vec<u64> = text.split_whitespace().map(size).collect::<Option<_>>()?;
    let [ram, demand, level, swap] = numbers[..] else { return None };
    Some(Memory { ram, demand, level: u8::try_from(level).ok()?, swap })
}

/// `2026-12-31 20:01:02Z`. The calendar arithmetic is Howard Hinnant's `civil_from_days`.
fn timestamp(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400 + 719_468, seconds % 86_400);
    let (era, day_of_era) = (days / 146_097, days % 146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 { month_from_march + 3 } else { month_from_march - 9 };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

/// Shows a notification on this computer.
pub fn notify(text: &str) {
    log(text);
    show_notification(text);
}

pub fn show_notification(text: &str) {
    if !cfg!(target_os = "macos") || std::env::var_os(PRETEND).is_some() {
        return;
    }
    // The text goes as an argument, so nothing in it can be taken for a script.
    let script = ["on run argv", "display notification (item 1 of argv) with title \"Powercrew\"", "end run"];
    let mut command = Command::new("/usr/bin/osascript");
    for line in script {
        command.args(["-e", line]);
    }
    run_aside(command.arg("--").arg(text), Duration::from_secs(20));
}

/// Whether a command took advantage of the absence of the service to run by itself. It will present itself in a moment.
pub fn somebody_runs_alone(lock: &Path) -> bool {
    // SAFETY: the descriptor belongs to `file`, which is alive. Closing it lets the lock go.
    fs::File::open(lock).is_ok_and(|file| unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0)
}

/// Closes a warm Editor through its own tool, and only if there is nothing to save.
pub fn close_editor(unity: PathBuf, project: &str) {
    let mut command = Command::new(unity);
    command.args(["close", project, "--if-saved", "--timeout", "60"]);
    run_aside(&mut command, Duration::from_secs(90));
}

/// Runs a program in the background and collects it, by force when it takes too long.
fn run_aside(command: &mut Command, patience: Duration) {
    let child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let Ok(mut child) = child else { return };
    std::thread::spawn(move || {
        let start = Instant::now();
        while matches!(child.try_wait(), Ok(None)) {
            if start.elapsed() > patience {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            sleep(Duration::from_millis(100));
        }
    });
}

/// Ends processes whose watcher is gone: politely, and by force after five seconds.
pub fn end_family(members: Vec<(i32, u64)>) {
    std::thread::spawn(move || {
        let Some(&root) = members.first() else { return };
        signal_family(root, None, &members, libc::SIGTERM);
        signal_family(root, None, &members, libc::SIGCONT);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            let left = Tree::read().is_ok_and(|tree| members.iter().any(|&(pid, start)| tree.is_alive(pid, start)));
            if !left {
                return;
            }
            sleep(Duration::from_millis(100));
        }
        signal_family(root, None, &members, libc::SIGKILL);
    });
}

/// Keeps the computer awake while it is plugged in.
#[derive(Default)]
pub struct Awake {
    child: Option<Child>,
}

impl Awake {
    const PROGRAM: &str = "/usr/bin/caffeinate";

    pub fn set(&mut self, on: bool) {
        if let Some(child) = &mut self.child
            && !matches!(child.try_wait(), Ok(None))
        {
            self.child = None;
        }
        if on && self.child.is_none() && Path::new(Awake::PROGRAM).exists() {
            // `-w` ends it with us, even if we crash. `-s` only holds on power.
            let me = std::process::id().to_string();
            let mut command = Command::new(Awake::PROGRAM);
            command.args(["-i", "-s", "-w", &me]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            self.child = command.spawn().ok();
        } else if !on && let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calendar_is_right() {
        assert_eq!(timestamp(0), "1970-01-01 00:00:00Z");
        assert_eq!(timestamp(951_782_400), "2000-02-29 00:00:00Z");
        assert_eq!(timestamp(1_798_747_262), "2026-12-31 20:01:02Z");
        assert_eq!(timestamp(4_107_542_399), "2100-02-28 23:59:59Z");
    }

    #[test]
    fn a_made_up_computer_is_read() {
        let memory = pretended("36GB 12GB 70 0\n").unwrap();
        assert_eq!((memory.ram, memory.demand, memory.level, memory.swap), (36 << 30, 12 << 30, 70, 0));
        assert!(pretended("36GB 12GB").is_none() && pretended("a b c d").is_none());
    }

    #[test]
    fn those_who_ignore_the_goodbye_are_ended_by_force() {
        let mut child = Command::new("sh").args(["-c", "trap '' TERM; while :; do sleep 0.1; done"]).spawn().unwrap();
        let pid = child.id() as i32;
        let start = powercrew_host::process(pid).unwrap().start;
        sleep(Duration::from_millis(200));
        end_family(vec![(pid, start)]);
        let since = Instant::now();
        while child.try_wait().unwrap().is_none() {
            assert!(since.elapsed() < Duration::from_secs(15));
            sleep(Duration::from_millis(50));
        }
        assert!(since.elapsed() >= Duration::from_secs(4), "it had time to finish by itself");
    }
}
