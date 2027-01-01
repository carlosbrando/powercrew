//! Jobs that go on after the command that started them. The output goes to a file and so does the exit code.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use powercrew_core::Millis;
use powercrew_core::proto::ProcId;

use serde::{Deserialize, Serialize};

use super::{NOT_NOW, proc_id};
use crate::RunArgs;
use crate::paths::{Home, write_atomically};
use crate::settings;
use crate::text::{self, Lang};

/// How much of the output `wait` prints.
const TAIL: u64 = 64 << 10;
const KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 3600);
/// Every record has this length, so that the result fits in the place of the first one, for a disk that is full by then.
const LENGTH: usize = 120;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub watcher: ProcId,
    pub code: Option<i32>,
}

impl Record {
    pub fn read(path: &Path) -> Option<Record> {
        serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
    }

    fn text(&self) -> io::Result<String> {
        Ok(format!("{:<LENGTH$}", serde_json::to_string(self)?))
    }

    fn write_over(&self, path: &Path) -> io::Result<()> {
        File::options().write(true).open(path)?.write_all(self.text()?.as_bytes())
    }

    pub fn is_watched(&self) -> bool {
        proc_id(self.watcher.pid) == Some(self.watcher)
    }
}

pub fn file(home: &Home, name: &str, extension: &str) -> Result<PathBuf> {
    // The name becomes part of a path.
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!(
            settings::language(home)
                .pick(format!("`{name}` is not the name of a job"), format!("`{name}` não é o nome de um trabalho"),)
        );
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
    if args.quiet {
        command.arg("--quiet");
    }
    if args.joins {
        command.arg("--joins");
    }
    command.arg("--").args(&args.command);
    command.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
    launch(home, lang, &name, command)?;
    println!("{name}");
    let alone = lang.pick("it goes on by itself. For the result:", "continua sozinho. Para ver o resultado:");
    text::say(format!("{alone} `powercrew wait {name}`"));
    Ok(0)
}

/// Starts `powercrew run --record <name>` on its own, and comes back when it has written its record. What it says when it
/// cannot start is in its log.
pub fn launch(home: &Home, lang: Lang, name: &str, mut command: Command) -> Result<Child> {
    // SAFETY: `setsid` is safe to call between fork and exec.
    unsafe {
        command.pre_exec(|| {
            // It outlives the terminal, the agent and the shell that asked for it.
            if libc::setsid() == -1 { Err(io::Error::last_os_error()) } else { Ok(()) }
        });
    }
    let mut child = command.spawn().context("cannot start the job")?;
    let path = file(home, name, "json")?;
    // From here on the job speaks for itself.
    while !path.exists() {
        if child.try_wait()?.is_some() && !path.exists() {
            let said = fs::read_to_string(file(home, name, "log")?).unwrap_or_default();
            match said.trim_end() {
                "" => bail!(
                    "{}",
                    lang.pick(
                        "the job did not start. Is the disk full?",
                        "o trabalho não começou. O disco está cheio?"
                    )
                ),
                said => bail!("{said}"),
            }
        }
        sleep(Duration::from_millis(20));
    }
    Ok(child)
}

/// Runs the job and writes its result down.
pub fn record(home: &Home, name: &str, work: impl FnOnce() -> Result<i32>) -> Result<i32> {
    let path = file(home, name, "json")?;
    let watcher = proc_id(std::process::id() as i32).context("cannot read this process")?;
    write_atomically(&path, &Record { watcher, code: None }.text()?).context("cannot write the result")?;
    let result = work();
    let code = match &result {
        Ok(code) => *code,
        Err(error) => {
            text::say(format!("{error:#}"));
            1
        }
    };
    let record = Record { watcher, code: Some(code) };
    insist(Duration::from_secs(2), || record.write_over(&path)).context("cannot write the result")?;
    Ok(code)
}

/// While the disk is full, tries again for a few minutes. Somebody may make room, and until then whoever waits for the
/// result goes on waiting.
fn insist(every: Duration, write: impl Fn() -> io::Result<()>) -> io::Result<()> {
    let is_full = |error: &io::Error| matches!(error.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded);
    for _ in 0..300 {
        match write() {
            Err(error) if is_full(&error) => sleep(every),
            over => return over,
        }
    }
    write()
}

pub fn wait(home: &Home, lang: Lang, name: &str, patience: Option<Millis>) -> Result<i32> {
    let (path, log) = (file(home, name, "json")?, file(home, name, "log")?);
    if !log.exists() {
        bail!("{} `{name}`", lang.pick("there is no job called", "não existe o trabalho"));
    }
    let start = Instant::now();
    loop {
        // It can be in the middle of being written.
        let record = Record::read(&path).or_else(|| {
            sleep(Duration::from_millis(200));
            Record::read(&path)
        });
        // Looked at before the result, which is the last thing it writes.
        let is_watched = record.as_ref().is_some_and(Record::is_watched);
        let code = record.and_then(|record| record.code).or_else(|| Record::read(&path).filter(|_| !is_watched)?.code);
        if let Some(code) = code {
            print_end(&log)?;
            return Ok(code);
        }
        if !is_watched {
            print_end(&log)?;
            bail!("{}", lang.pick("the job was cut short", "o trabalho foi interrompido"));
        }
        if patience.is_some_and(|patience| start.elapsed() >= Duration::from_millis(patience)) {
            text::say(lang.pick(
                "not over yet: in line or running; `powercrew why` says why",
                "ainda não acabou: na fila ou rodando; o `powercrew why` diz o motivo",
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
        let goes_on = || Record::read(&entry.path().with_extension("json")).is_some_and(|record| record.is_watched());
        if old.is_some_and(|age| age > KEPT_FOR) && !goes_on() {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn a_name_cannot_leave_the_folder() {
        let home = Home::at(Path::new("/somewhere"));
        for wrong in ["", "../x", "a/b", "a.b", "a b"] {
            assert!(file(&home, wrong, "log").is_err(), "{wrong}");
        }
        assert_eq!(file(&home, "job-1-2", "log").unwrap(), Path::new("/somewhere/jobs/job-1-2.log"));
    }

    #[test]
    fn the_result_needs_no_more_of_the_disk_than_the_record_of_the_start() {
        let place = tempfile::tempdir().unwrap();
        let path = place.path().join("job.json");
        let watcher = ProcId { pid: i32::MAX, start: u64::MAX };
        write_atomically(&path, &Record { watcher, code: None }.text().unwrap()).unwrap();
        let before = fs::metadata(&path).unwrap();
        let record = Record { watcher, code: Some(-255) };
        record.write_over(&path).unwrap();
        let after = fs::metadata(&path).unwrap();
        assert_eq!((after.ino(), after.len()), (before.ino(), before.len()));
        assert_eq!(Record::read(&path), Some(record));
    }

    #[test]
    fn a_result_waits_for_room_on_the_disk() {
        let tries = Cell::new(0);
        let fails = |times: u32, kind: ErrorKind| {
            tries.set(0);
            insist(Duration::ZERO, || {
                tries.set(tries.get() + 1);
                if tries.get() > times { Ok(()) } else { Err(kind.into()) }
            })
        };
        assert!(fails(2, ErrorKind::StorageFull).is_ok() && tries.get() == 3);
        assert!(fails(u32::MAX, ErrorKind::StorageFull).is_err());
        assert!(fails(2, ErrorKind::NotFound).is_err() && tries.get() == 1, "nobody wants it any more");
    }

    #[test]
    fn a_length_of_time_survives_the_trip_to_the_job() {
        assert_eq!(powercrew_core::units::duration(&format!("{}ms", 90_000)), Some(90_000));
    }
}
