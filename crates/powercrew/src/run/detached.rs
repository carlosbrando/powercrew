//! Jobs that go on after the command that started them. The output goes to a file and so does the exit code.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use powercrew_core::Millis;
use powercrew_core::proto::ProcId;

use serde::{Deserialize, Serialize};

use super::{NOT_NOW, proc_id};
use crate::RunArgs;
use crate::paths::{Home, write_atomically};
use crate::text::{self, Lang};

/// How much of the output `wait` prints.
const TAIL: u64 = 64 << 10;
const KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 3600);

#[derive(Serialize, Deserialize)]
struct Record {
    watcher: ProcId,
    code: Option<i32>,
}

fn file(home: &Home, name: &str, extension: &str) -> Result<PathBuf> {
    // The name becomes part of a path.
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!("`{name}` is not the name of a job");
    }
    Ok(home.jobs().join(format!("{name}.{extension}")))
}

/// Starts the same command again, on its own, and prints its name.
pub fn start(home: &Home, lang: Lang, args: &RunArgs) -> Result<i32> {
    home.create()?;
    fs::create_dir_all(home.jobs())?;
    forget_old(home);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let name = format!("job-{:x}-{:x}", now.as_millis(), std::process::id());
    let log = File::create(file(home, &name, "log")?)?;
    let mut command = Command::new(std::env::current_exe()?);
    command.args(["run", "--record", &name, "--priority", args.priority.name()]);
    if let Some(kind) = &args.kind {
        command.args(["--kind", kind]);
    }
    if let Some(memory) = args.memory {
        command.args(["--memory", &memory.to_string()]);
    }
    // Nobody is holding their breath, so without a limit it waits as long as it takes.
    match args.wait {
        Some(wait) if wait != Millis::MAX => command.args(["--wait", &format!("{wait}ms")]),
        _ => command.args(["--wait", "forever"]),
    };
    command.arg("--").args(&args.command);
    command.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
    // SAFETY: `setsid` is safe to call between fork and exec.
    unsafe {
        command.pre_exec(|| {
            // It outlives the terminal, the agent and the shell that asked for it.
            if libc::setsid() == -1 { Err(io::Error::last_os_error()) } else { Ok(()) }
        });
    }
    let mut child = command.spawn().context("cannot start the job")?;
    let path = file(home, &name, "json")?;
    // From here on the job speaks for itself.
    while !path.exists() {
        if child.try_wait()?.is_some() && !path.exists() {
            bail!("{}", fs::read_to_string(file(home, &name, "log")?).unwrap_or_default().trim_end());
        }
        sleep(Duration::from_millis(20));
    }
    println!("{name}");
    let alone = lang.pick("it goes on by itself. For the result:", "continua sozinho. Para ver o resultado:");
    text::say(format!("{alone} `powercrew wait {name}`"));
    Ok(0)
}

/// Runs the job and writes its result down.
pub fn record(home: &Home, name: &str, work: impl FnOnce() -> Result<i32>) -> Result<i32> {
    let path = file(home, name, "json")?;
    let watcher = proc_id(std::process::id() as i32).context("cannot read this process")?;
    let write = |code| -> Result<()> {
        write_atomically(&path, &serde_json::to_string(&Record { watcher, code })?).context("cannot write the result")
    };
    write(None)?;
    let result = work();
    let code = match &result {
        Ok(code) => *code,
        Err(error) => {
            text::say(format!("{error:#}"));
            1
        }
    };
    write(Some(code))?;
    Ok(code)
}

pub fn wait(home: &Home, lang: Lang, name: &str, patience: Option<Millis>) -> Result<i32> {
    let (path, log) = (file(home, name, "json")?, file(home, name, "log")?);
    if !log.exists() {
        bail!("{} `{name}`", lang.pick("there is no job called", "não existe o trabalho"));
    }
    let start = Instant::now();
    loop {
        let record: Option<Record> = fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok());
        if let Some(Record { watcher, code }) = record {
            // Looked at before the result, which is the last thing it writes.
            let gone = proc_id(watcher.pid) != Some(watcher);
            let code = code.or_else(|| {
                let text = gone.then(|| fs::read_to_string(&path).ok()).flatten()?;
                serde_json::from_str::<Record>(&text).ok()?.code
            });
            if let Some(code) = code {
                print_end(&log)?;
                return Ok(code);
            }
            if gone {
                print_end(&log)?;
                bail!("{}", lang.pick("the job was cut short", "o trabalho foi interrompido"));
            }
        }
        if patience.is_some_and(|patience| start.elapsed() >= Duration::from_millis(patience)) {
            text::say(lang.pick(
                "it is still running: call `powercrew wait` again",
                "ainda está rodando: chame o `powercrew wait` de novo",
            ));
            return Ok(NOT_NOW);
        }
        sleep(Duration::from_millis(200));
    }
}

fn print_end(log: &PathBuf) -> Result<()> {
    let mut file = File::open(log)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(TAIL)))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if length > TAIL {
        println!("[… {}]", log.file_name().unwrap_or_default().to_string_lossy());
    }
    io::stdout().write_all(&bytes)?;
    Ok(())
}

fn forget_old(home: &Home) {
    let Ok(entries) = fs::read_dir(home.jobs()) else { return };
    for entry in entries.flatten() {
        let old = entry.metadata().and_then(|meta| meta.modified()).ok().and_then(|time| time.elapsed().ok());
        if old.is_some_and(|age| age > KEPT_FOR) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_name_cannot_leave_the_folder() {
        let home = Home::at(Path::new("/somewhere"));
        for wrong in ["", "../x", "a/b", "a.b", "a b"] {
            assert!(file(&home, wrong, "log").is_err(), "{wrong}");
        }
        assert_eq!(file(&home, "job-1-2", "log").unwrap(), Path::new("/somewhere/jobs/job-1-2.log"));
    }

    #[test]
    fn a_length_of_time_survives_the_trip_to_the_job() {
        assert_eq!(powercrew_core::units::duration(&format!("{}ms", 90_000)), Some(90_000));
    }
}
