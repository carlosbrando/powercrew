//! macOS, through the calls that `libSystem` offers to every user.

use std::ffi::{CStr, c_char, c_int};
use std::mem::{MaybeUninit, size_of};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::{io, ptr};

use crate::{Memory, Process};

/// Unlike `CLOCK_MONOTONIC`, it stands still while the Mac sleeps.
pub const AWAKE_CLOCK: libc::clockid_t = libc::CLOCK_UPTIME_RAW;

/// Reads a sysctl of a fixed size.
fn sysctl<T: Copy>(name: &CStr) -> io::Result<T> {
    let mut value = MaybeUninit::<T>::zeroed();
    let mut size = size_of::<T>();
    // SAFETY: `value` has room for `size` bytes, and nothing is written to the system.
    let failed = unsafe { libc::sysctlbyname(name.as_ptr(), value.as_mut_ptr().cast(), &mut size, ptr::null_mut(), 0) };
    if failed != 0 {
        return Err(io::Error::last_os_error());
    }
    if size != size_of::<T>() {
        return Err(io::Error::other(format!("{} has an unexpected size", name.to_string_lossy())));
    }
    // SAFETY: the system filled all of it, and it is only used with plain numbers and C structs of numbers.
    Ok(unsafe { value.assume_init() })
}

pub fn memory() -> io::Result<Memory> {
    let ram: u64 = sysctl(c"hw.memsize")?;
    let level: c_int = sysctl(c"kern.memorystatus_level")?;
    let swap: libc::xsw_usage = sysctl(c"vm.swapusage")?;
    let page = u64::from(sysctl::<u32>(c"vm.pagesize")?);

    let mut stats = MaybeUninit::<libc::vm_statistics64>::zeroed();
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: `stats` has room for `count` integers, which is what the constant stands for.
    let failed = unsafe {
        #[allow(deprecated, reason = "the replacement is a crate for this one call")]
        libc::host_statistics64(host(), libc::HOST_VM_INFO64, stats.as_mut_ptr().cast(), &mut count)
    };
    if failed != libc::KERN_SUCCESS {
        return Err(io::Error::other(format!("host_statistics64 failed: {failed}")));
    }
    // SAFETY: the system filled it, and zero is valid for the fields that an older system leaves out.
    let stats = unsafe { stats.assume_init() };
    let anonymous = u64::from(stats.internal_page_count).saturating_sub(u64::from(stats.purgeable_count));
    let pages = anonymous + u64::from(stats.wire_count) + stats.total_uncompressed_pages_in_compressor;
    Ok(Memory { ram, demand: pages * page, level: level.clamp(0, 100) as u8, swap: swap.xsu_used })
}

/// The port of the host. Asking again adds a reference to it, so it is asked once.
fn host() -> libc::mach_port_t {
    static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
    *HOST.get_or_init(|| {
        // SAFETY: `mach_host_self` has no preconditions.
        #[allow(deprecated, reason = "the replacement is a crate for this one call")]
        unsafe {
            libc::mach_host_self()
        }
    })
}

pub fn processes() -> io::Result<Vec<Process>> {
    // SAFETY: with no buffer, it only returns how many there are.
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
    if count <= 0 {
        return Err(io::Error::last_os_error());
    }
    // Some more, for those that start in between.
    let mut pids = vec![0 as libc::pid_t; count as usize + 64];
    let bytes = (pids.len() * size_of::<libc::pid_t>()) as c_int;
    // SAFETY: `pids` has room for `bytes` bytes.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    if count <= 0 {
        return Err(io::Error::last_os_error());
    }
    pids.truncate(count as usize);
    Ok(pids.into_iter().filter_map(process).collect())
}

pub fn process(pid: i32) -> Option<Process> {
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = size_of::<libc::proc_bsdinfo>() as c_int;
    // SAFETY: `info` has room for `size` bytes.
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) };
    // The system refuses this question about other users' processes.
    if got != size {
        return None;
    }
    // SAFETY: the system filled all of it.
    let info = unsafe { info.assume_init() };
    Some(Process {
        pid,
        parent: info.pbi_ppid as i32,
        group: info.pbi_pgid as i32,
        user: info.pbi_uid,
        start: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
        stopped: info.pbi_status == libc::SSTOP,
        zombie: info.pbi_status == libc::SZOMB,
    })
}

pub fn footprint(pid: i32) -> Option<u64> {
    let mut usage = MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: `usage` is what `RUSAGE_INFO_V4` fills.
    let failed = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, usage.as_mut_ptr().cast()) };
    // SAFETY: zero is valid for every field.
    (failed == 0).then(|| unsafe { usage.assume_init() }.ri_phys_footprint)
}

pub fn executable(pid: i32) -> Option<PathBuf> {
    let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `path` has room for as many bytes as it says.
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if length <= 0 {
        return None;
    }
    path.truncate(length as usize);
    Some(PathBuf::from(std::ffi::OsString::from_vec(path)))
}

pub fn command_line(pid: i32) -> Option<Vec<String>> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let most: c_int = sysctl(c"kern.argmax").ok()?;
    let mut bytes = vec![0u8; most as usize];
    let mut size = bytes.len();
    // SAFETY: `bytes` has room for `size` bytes, and nothing is written to the system.
    let failed = unsafe {
        libc::sysctl(name.as_mut_ptr(), name.len() as u32, bytes.as_mut_ptr().cast(), &mut size, ptr::null_mut(), 0)
    };
    if failed != 0 {
        return None;
    }
    bytes.truncate(size);
    parse_arguments(&bytes)
}

/// The layout is: how many arguments, the path of the program, padding, the arguments, the environment.
fn parse_arguments(bytes: &[u8]) -> Option<Vec<String>> {
    let (count, rest) = bytes.split_at_checked(size_of::<c_int>())?;
    let count = c_int::from_ne_bytes(count.try_into().ok()?).max(0) as usize;
    let after_path = &rest[rest.iter().position(|byte| *byte == 0)?..];
    let arguments = &after_path[after_path.iter().position(|byte| *byte != 0)?..];
    let parts: Vec<&[u8]> = arguments.split(|byte| *byte == 0).take(count).collect();
    (parts.len() == count).then(|| parts.iter().map(|part| String::from_utf8_lossy(part).into_owned()).collect())
}

unsafe extern "C" {
    // <notify.h>, part of libSystem.
    fn notify_register_check(name: *const c_char, token: *mut c_int) -> u32;
    fn notify_get_state(token: c_int, state: *mut u64) -> u32;
}

/// The thermal pressure that macOS announces: 0 nominal, 1 moderate, 2 heavy, 3 trapping, 4 sleeping. A thin laptop
/// reaches 2 in any long build and works on, only slower.
pub fn is_hot() -> Option<bool> {
    static TOKEN: OnceLock<Option<c_int>> = OnceLock::new();
    let token = (*TOKEN.get_or_init(|| {
        let mut token = 0;
        // SAFETY: the name is a C string and `token` a valid place to write to.
        let failed = unsafe { notify_register_check(c"com.apple.system.thermalpressurelevel".as_ptr(), &mut token) };
        (failed == 0).then_some(token)
    }))?;
    let mut level = 0;
    // SAFETY: the token came from a successful registration and `level` is a valid place to write to.
    let failed = unsafe { notify_get_state(token, &mut level) };
    (failed == 0).then_some(level >= 3)
}

/// For a key, the system names the program that shows the terminal, because that one wrote the key into it. It lives in
/// another session than what runs in the terminal. A `kill` that is over already has no session any more.
pub fn is_from_keyboard(sender: i32) -> bool {
    // SAFETY: plain questions about a process.
    let (theirs, ours) = unsafe { (libc::getsid(sender), libc::getsid(0)) };
    let is_gone = theirs == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    sender == 0 || !is_gone && theirs != ours
}

pub fn on_power() -> Option<bool> {
    let output = Command::new("/usr/bin/pmset").args(["-g", "batt"]).stdin(Stdio::null()).output().ok()?;
    let said = String::from_utf8_lossy(&output.stdout);
    let first = said.lines().next()?;
    first.contains("drawing from").then(|| first.contains("AC Power"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_found_after_the_padding() {
        let mut bytes = 3i32.to_ne_bytes().to_vec();
        bytes.extend(b"/bin/sh\0\0\0\0sh\0-c\0a b\0HOME=/x\0");
        assert_eq!(parse_arguments(&bytes).unwrap(), ["sh", "-c", "a b"]);
        assert_eq!(parse_arguments(b""), None);
        assert_eq!(parse_arguments(&9i32.to_ne_bytes()), None);
    }

    #[test]
    fn this_mac_says_whether_it_is_hot_and_plugged_in() {
        assert!(is_hot().is_some());
        assert!(on_power().is_some());
    }
}
