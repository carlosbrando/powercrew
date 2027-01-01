//! What Powercrew reads from the machine, and the signals it sends.
//!
//! Everything here works as an ordinary user, without spawning programs and without private interfaces, except for
//! the few questions macOS only answers through its own tools (`power`).

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;

/// The memory of the whole machine.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Memory {
    pub ram: u64,
    /// Anonymous memory without the purgeable part, plus wired memory, plus the original size of what is compressed.
    pub demand: u64,
    /// The kernel's own percentage of memory it counts as available.
    pub level: u8,
    pub swap: u64,
}

/// A process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: i32,
    pub parent: i32,
    pub group: i32,
    pub user: u32,
    /// Tells this process from a later one with the same number.
    pub start: u64,
    pub stopped: bool,
    pub zombie: bool,
}

pub fn memory() -> io::Result<Memory> {
    os::memory()
}

/// Every process this user can see.
pub fn processes() -> io::Result<Vec<Process>> {
    os::processes()
}

pub fn process(pid: i32) -> Option<Process> {
    os::process(pid)
}

/// The memory a process is charged for, compressed parts included.
pub fn footprint(pid: i32) -> Option<u64> {
    os::footprint(pid)
}

pub fn executable(pid: i32) -> Option<PathBuf> {
    os::executable(pid)
}

/// The words that started a process of this user, beginning with the name it was called by. They can hold private text:
/// use them to recognise the work and let them go.
pub fn command_line(pid: i32) -> Option<Vec<String>> {
    os::command_line(pid)
}

/// Awake time since an arbitrary start. It stands still while the machine sleeps.
pub fn awake() -> Duration {
    // SAFETY: an all-zero `timespec` is a valid value.
    let mut time: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: `time` is a valid place to write to and the clock exists on every supported system.
    unsafe { libc::clock_gettime(os::AWAKE_CLOCK, &mut time) };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// Whether the machine is slowing itself down because of heat. `None` when it does not say.
pub fn is_hot() -> Option<bool> {
    os::is_hot()
}

/// Whether the machine is plugged in. Spawns a small system tool on macOS, so ask rarely.
pub fn on_power() -> Option<bool> {
    os::on_power()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Disk {
    pub free: u64,
    pub total: u64,
}

/// The disk that holds this folder.
pub fn disk(folder: &Path) -> io::Result<Disk> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(folder.as_os_str().as_bytes())?;
    // SAFETY: an all-zero `statvfs` is a valid value.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is a valid C string and `stat` a valid place to write to.
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let block = stat.f_frsize as u64;
    Ok(Disk { free: stat.f_bavail as u64 * block, total: stat.f_blocks as u64 * block })
}

pub fn user() -> u32 {
    // SAFETY: `getuid` has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// The processes of a machine, arranged by parent.
pub struct Tree {
    by_pid: HashMap<i32, Process>,
    children: HashMap<i32, Vec<i32>>,
}

impl Tree {
    pub fn read() -> io::Result<Tree> {
        Ok(Tree::new(processes()?))
    }

    pub fn new(processes: Vec<Process>) -> Tree {
        let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
        for process in &processes {
            children.entry(process.parent).or_default().push(process.pid);
        }
        Tree { by_pid: processes.into_iter().map(|process| (process.pid, process)).collect(), children }
    }

    pub fn get(&self, pid: i32) -> Option<&Process> {
        self.by_pid.get(&pid)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Process> {
        self.by_pid.values()
    }

    /// Whether this exact process is still there. A zombie is not.
    pub fn is_alive(&self, pid: i32, start: u64) -> bool {
        self.get(pid).is_some_and(|process| process.start == start && !process.zombie)
    }

    /// The parent, the parent's parent and so on, nearest first.
    pub fn ancestors(&self, pid: i32) -> impl Iterator<Item = &Process> {
        let mut seen = HashSet::from([pid]);
        let mut next = self.get(pid).map(|process| process.parent);
        std::iter::from_fn(move || {
            let process = self.get(next?)?;
            // A table read while it changes could hold a loop.
            if !seen.insert(process.pid) {
                return None;
            }
            next = Some(process.parent);
            Some(process)
        })
    }

    /// The process and everything it started that is still attached to it.
    pub fn family(&self, pid: i32) -> Vec<Process> {
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        let mut queue = vec![pid];
        while let Some(pid) = queue.pop() {
            if seen.insert(pid)
                && let Some(process) = self.get(pid)
            {
                found.push(*process);
                queue.extend(self.children.get(&pid).into_iter().flatten());
            }
        }
        found
    }
}

/// Sends a signal to one exact process. `false` means that it is gone, or that its number belongs to another now.
pub fn signal(pid: i32, start: u64, signal: i32) -> io::Result<bool> {
    // Never the caller's group (0), everyone (-1) or `launchd`.
    if pid <= 1 || !process(pid).is_some_and(|process| process.start == start && !process.zombie) {
        return Ok(false);
    }
    // SAFETY: `kill` has no memory preconditions; the target was checked just above.
    if unsafe { libc::kill(pid, signal) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) { Ok(false) } else { Err(error) }
}

/// Everything under `root`, everything in the group `group` and the exact processes in `known`, with what they started.
/// Never ourselves.
fn relatives(tree: &Tree, root: (i32, u64), group: Option<i32>, known: &[(i32, u64)]) -> HashMap<i32, Process> {
    let tops = std::iter::once(&root).chain(known);
    let tops = tops.filter(|(pid, start)| tree.get(*pid).is_some_and(|process| process.start == *start));
    let mut members: HashMap<i32, Process> =
        tops.flat_map(|(pid, _)| tree.family(*pid)).map(|process| (process.pid, process)).collect();
    if let Some(group) = group {
        members.extend(tree.iter().filter(|process| process.group == group).map(|process| (process.pid, *process)));
    }
    members.remove(&(std::process::id() as i32));
    members
}

/// How often the family is looked at again while it is being stopped or killed. A program that starts others without
/// pause is stopped faster than it can multiply, because its starters stop first.
const ROUNDS: usize = 20;

/// Sends a signal to a whole family: everything under `root`, everything in the group `group` and the exact
/// processes in `known`. Returns those it reached. To ask a family to stop, see [`whom_to_ask`].
pub fn signal_family(root: (i32, u64), group: Option<i32>, known: &[(i32, u64)], sign: i32) -> Vec<(i32, u64)> {
    let rounds = if matches!(sign, libc::SIGSTOP | libc::SIGKILL) { ROUNDS } else { 1 };
    let mut known = known.to_vec();
    let mut reached: HashSet<(i32, u64)> = HashSet::new();
    for _ in 0..rounds {
        let Ok(tree) = Tree::read() else { break };
        let before = reached.len();
        for process in relatives(&tree, root, group, &known).values() {
            let id = (process.pid, process.start);
            if !reached.contains(&id) && signal(process.pid, process.start, sign).unwrap_or(false) {
                reached.insert(id);
            }
        }
        if reached.len() == before {
            break;
        }
        known.extend(&reached);
    }
    reached.into_iter().collect()
}

/// Who of a family has to hear that it should stop. It is one look, because whoever is started after the request may be
/// putting the work away. What is below another process of this same program is left out: that one passes the request
/// on, and many programs that are asked twice leave without saving.
pub fn whom_to_ask(root: (i32, u64), group: Option<i32>, known: &[(i32, u64)]) -> Vec<(i32, u64)> {
    let Ok(tree) = Tree::read() else { return vec![root] };
    let family = relatives(&tree, root, group, known);
    let program = |pid: i32| executable(pid).and_then(|path| path.file_name().map(ToOwned::to_owned));
    let ours = program(std::process::id() as i32);
    let watchers: HashSet<i32> = family.keys().copied().filter(|pid| ours.is_some() && program(*pid) == ours).collect();
    let is_watched = |pid: i32| tree.ancestors(pid).any(|above| watchers.contains(&above.pid));
    family.values().filter(|process| !is_watched(process.pid)).map(|process| (process.pid, process.start)).collect()
}

/// Whether somebody pressed a key in the terminal, such as Ctrl-C, and not a program called `kill`. `sender` is the
/// process that the system names together with the signal.
pub fn is_from_keyboard(sender: i32) -> bool {
    os::is_from_keyboard(sender)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;

    struct Shell(Child);

    impl Shell {
        fn new(script: &str) -> Shell {
            let child = Command::new("sh").arg("-c").arg(script).stdin(Stdio::null()).stdout(Stdio::null()).spawn();
            Shell(child.unwrap())
        }

        fn id(&self) -> (i32, u64) {
            let pid = self.0.id() as i32;
            (pid, process(pid).unwrap().start)
        }
    }

    impl Drop for Shell {
        fn drop(&mut self) {
            if let Some(process) = process(self.0.id() as i32) {
                signal_family((process.pid, process.start), None, &[], libc::SIGKILL);
            }
            let _ = self.0.wait();
        }
    }

    fn eventually(what: &str, mut check: impl FnMut() -> bool) {
        let start = Instant::now();
        while !check() {
            assert!(start.elapsed() < Duration::from_secs(10), "never happened: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn alive(id: (i32, u64)) -> bool {
        Tree::read().unwrap().is_alive(id.0, id.1)
    }

    #[test]
    fn the_machine_can_be_read() {
        let memory = memory().unwrap();
        assert!(memory.ram > 1 << 29, "{memory:?}");
        assert!(memory.demand > 1 << 24 && memory.demand < memory.ram * 4, "{memory:?}");
        assert!((1..=100).contains(&memory.level), "{memory:?}");
        let disk = disk(Path::new("/")).unwrap();
        assert!(disk.total > 1 << 30 && disk.free <= disk.total, "{disk:?}");
        assert!(super::disk(Path::new("/no/such/place")).is_err());
        assert!(awake() > Duration::ZERO);
        let _ = (is_hot(), on_power());
    }

    #[test]
    fn this_process_can_be_read() {
        let pid = std::process::id() as i32;
        let me = process(pid).unwrap();
        assert_eq!((me.pid, me.user, me.stopped, me.zombie), (pid, user(), false, false));
        assert!(me.start > 0);
        assert!(processes().unwrap().contains(&me));
        assert!(footprint(pid).unwrap() > 1 << 18);
        assert_eq!(executable(pid).unwrap().file_name(), std::env::current_exe().unwrap().file_name());
        assert_eq!(command_line(pid).unwrap(), std::env::args().collect::<Vec<_>>());
        assert_eq!(process(i32::MAX), None);
        assert_eq!(footprint(i32::MAX), None);
        assert_eq!(command_line(i32::MAX), None);
    }

    #[test]
    fn arguments_keep_their_spaces() {
        let shell = Shell(Command::new("sh").args(["-c", "sleep 30; :", "one", "a b", ""]).spawn().unwrap());
        eventually("its arguments are readable", || {
            command_line(shell.id().0).is_some_and(|line| line[1..] == ["-c", "sleep 30; :", "one", "a b", ""])
        });
    }

    #[test]
    fn memory_in_use_shows_in_the_footprint() {
        let before = footprint(std::process::id() as i32).unwrap();
        let block = vec![7u8; 200 << 20];
        let after = footprint(std::process::id() as i32).unwrap();
        assert!(block.iter().step_by(4096).all(|byte| *byte == 7));
        assert!(after > before + (150 << 20), "{before} {after}");
    }

    #[test]
    fn a_family_stops_and_goes_on_together() {
        let shell = Shell::new("sleep 60 & sh -c 'sleep 60 & wait' & wait");
        eventually("four processes", || Tree::read().unwrap().family(shell.id().0).len() == 4);
        let all_stopped = |stopped: bool| {
            let family = Tree::read().unwrap().family(shell.id().0);
            family.len() == 4 && family.iter().all(|process| process.stopped == stopped)
        };
        assert_eq!(signal_family(shell.id(), None, &[], libc::SIGSTOP).len(), 4);
        eventually("everyone stopped", || all_stopped(true));
        signal_family(shell.id(), None, &[], libc::SIGCONT);
        eventually("everyone goes on", || all_stopped(false));
    }

    #[test]
    fn someone_who_left_the_family_is_still_reached_when_known() {
        let mut shell = Shell::new("sleep 60 & echo; wait");
        let mut child = None;
        eventually("the child", || {
            child = Tree::read().unwrap().family(shell.id().0).into_iter().find(|p| p.pid != shell.0.id() as i32);
            child.is_some()
        });
        let child = child.unwrap();
        let root = shell.id();
        shell.0.kill().unwrap();
        shell.0.wait().unwrap();
        assert!(alive((child.pid, child.start)), "it outlives its parent");
        signal_family(root, None, &[(child.pid, child.start)], libc::SIGKILL);
        eventually("it is gone", || !alive((child.pid, child.start)));
    }

    #[test]
    fn what_puts_the_work_away_is_not_asked_to_stop() {
        let place = std::env::temp_dir().join(format!("powercrew-host-{}", std::process::id()));
        let saved = || std::fs::read_to_string(&place).unwrap_or_default();
        let script = format!(
            "trap 'sleep 0.3 && echo saved > {place:?}; exit' TERM; \
             for i in 1 2 3 4 5 6 7 8; do sleep 60 & done; echo ready > {place:?}; wait"
        );
        let mut shell = Shell::new(&script);
        eventually("it is ready", || saved() == "ready\n");
        for (pid, start) in whom_to_ask(shell.id(), None, &[]) {
            signal(pid, start, libc::SIGTERM).unwrap();
        }
        eventually("it ends", || shell.0.try_wait().unwrap().is_some());
        let saved = saved();
        std::fs::remove_file(&place).unwrap();
        assert_eq!(saved, "saved\n");
    }

    #[test]
    fn a_program_is_not_the_keyboard() {
        assert!(!is_from_keyboard(std::process::id() as i32));
        assert!(is_from_keyboard(0));
        // Gone, as the program `kill` is when its signal arrives.
        assert!(!is_from_keyboard(i32::MAX));
    }

    #[test]
    fn a_number_that_was_reused_is_never_signalled() {
        let shell = Shell::new("sleep 60");
        let (pid, start) = shell.id();
        assert!(!signal(pid, start + 1, libc::SIGKILL).unwrap());
        assert!(alive((pid, start)));
        for pid in [-1, 0, 1] {
            assert!(!signal(pid, 0, libc::SIGKILL).unwrap());
        }
    }

    #[test]
    fn ancestors_go_up_and_never_in_circles() {
        let make = |pid, parent| Process { pid, parent, group: 0, user: 0, start: 1, stopped: false, zombie: false };
        let tree = Tree::new(vec![make(1, 0), make(2, 1), make(3, 2), make(8, 9), make(9, 8)]);
        assert_eq!(tree.ancestors(3).map(|process| process.pid).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(tree.ancestors(8).map(|process| process.pid).collect::<Vec<_>>(), [9]);
        assert_eq!(tree.family(8).len(), 2);
        assert!(tree.is_alive(3, 1) && !tree.is_alive(3, 2) && !tree.is_alive(4, 1));
    }
}
