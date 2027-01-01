//! Linux, read from `/proc`. Here for development, tests and machines that help the Mac.

use std::path::PathBuf;
use std::{fs, io};

use crate::{Memory, Process};

pub const AWAKE_CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;

pub fn memory() -> io::Result<Memory> {
    let text = fs::read_to_string("/proc/meminfo")?;
    let field = |name: &str| {
        text.lines()
            .find_map(|line| {
                line.strip_prefix(name)?.strip_prefix(':')?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()
            })
            .unwrap_or(0)
            * 1024
    };
    let ram = field("MemTotal");
    if ram == 0 {
        return Err(io::Error::other("/proc/meminfo has no MemTotal"));
    }
    let swap = field("SwapTotal").saturating_sub(field("SwapFree"));
    let demand =
        field("AnonPages") + field("Shmem") + field("SUnreclaim") + field("KernelStack") + field("PageTables") + swap;
    let level = (field("MemAvailable") * 100 / ram).min(100) as u8;
    Ok(Memory { ram, demand, level, swap })
}

pub fn processes() -> io::Result<Vec<Process>> {
    let pids = fs::read_dir("/proc")?.filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok());
    Ok(pids.filter_map(process).collect())
}

pub fn process(pid: i32) -> Option<Process> {
    use std::os::unix::fs::MetadataExt;
    let folder = format!("/proc/{pid}");
    let stat = fs::read_to_string(format!("{folder}/stat")).ok()?;
    // The name comes second, in brackets, and may itself contain spaces and brackets.
    let fields: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
    let state = *fields.first()?;
    Some(Process {
        pid,
        parent: fields.get(1)?.parse().ok()?,
        group: fields.get(2)?.parse().ok()?,
        user: fs::metadata(folder).ok()?.uid(),
        start: fields.get(19)?.parse().ok()?,
        stopped: matches!(state, "T" | "t"),
        zombie: matches!(state, "Z" | "X"),
    })
}

pub fn footprint(pid: i32) -> Option<u64> {
    let text = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let field = |name: &str| {
        text.lines().find_map(|line| line.strip_prefix(name)?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok())
    };
    // A zombie has none of them.
    Some((field("RssAnon:")? + field("RssShmem:").unwrap_or(0) + field("VmSwap:").unwrap_or(0)) * 1024)
}

pub fn executable(pid: i32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/exe")).ok()
}

pub fn command_line(pid: i32) -> Option<Vec<String>> {
    let bytes = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let bytes = bytes.strip_suffix(b"\0")?;
    Some(bytes.split(|byte| *byte == 0).map(|part| String::from_utf8_lossy(part).into_owned()).collect())
}

pub fn is_hot() -> Option<bool> {
    None
}

/// The terminal is part of the kernel, which has no number.
pub fn is_from_keyboard(sender: i32) -> bool {
    sender == 0
}

pub fn on_power() -> Option<bool> {
    let supplies = fs::read_dir("/sys/class/power_supply").ok()?;
    let mains = supplies.filter_map(|entry| fs::read_to_string(entry.ok()?.path().join("online")).ok());
    mains.map(|online| online.trim() == "1").reduce(|one, other| one || other)
}
