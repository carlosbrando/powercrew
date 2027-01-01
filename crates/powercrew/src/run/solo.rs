//! The turns without the service: one heavy command at a time, and one at a time inside of each job.
//!
//! They are locks on single bytes of one file, and the system lets go of them when their process ends. Everybody wants
//! the first byte. When a job around this work has it, that one waits for us, so we want the byte with the number of the
//! process that watches it, and so on.

use std::fs::File;
use std::os::fd::AsRawFd;

use powercrew_core::proto::ProcId;

/// Takes the turn, if nobody has it. `around` are the processes that watch the jobs around this work.
pub fn take(file: &File, around: &[ProcId]) -> bool {
    let mut byte = 0;
    // Each step leads to another of them.
    for _ in 0..=around.len() {
        let mut lock = lock(byte, 1);
        // SAFETY: the descriptor belongs to `file`, which is alive, and `lock` is what this call reads.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &mut lock) == 0 } {
            return true;
        }
        match holder(file, lock) {
            Some(pid) if around.iter().any(|watcher| watcher.pid == pid) => byte = pid,
            _ => return false,
        }
    }
    false
}

/// Whether somebody else has a turn.
pub fn is_taken(file: &File) -> bool {
    const WHOLE_FILE: i32 = 0;
    holder(file, lock(0, WHOLE_FILE)).is_some()
}

/// The process that stands in the way of this lock.
fn holder(file: &File, mut lock: libc::flock) -> Option<i32> {
    // SAFETY: as above, and here the call also writes its answer to `lock`.
    let answered = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) == 0 };
    (answered && lock.l_type != libc::F_UNLCK as libc::c_short).then_some(lock.l_pid)
}

fn lock(start: i32, length: i32) -> libc::flock {
    // SAFETY: a struct of numbers, for which zero is valid.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as libc::c_short;
    lock.l_whence = libc::SEEK_SET as libc::c_short;
    lock.l_start = start.into();
    lock.l_len = length.into();
    lock
}
