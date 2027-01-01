//! Work of the crew that goes on without the service: rounds and steps, each under a `powercrew run` of its own.

use std::ffi::OsString;
use std::fs::{self, File};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use anyhow::{Result, ensure};
use powercrew_core::kinds::Priority;

use crate::paths::Home;
use crate::run::detached::{self, Record};
use crate::text::Lang;

pub struct Job {
    /// It begins with `job-`, and no other job ever has it.
    pub name: String,
    pub kind: String,
    pub priority: Priority,
    /// It works in the Editor that is open.
    pub joins: bool,
    pub folder: PathBuf,
    /// The program and its arguments. They can be seen by others, so no words of the owner are in them.
    pub command: Vec<OsString>,
    /// The whole environment. `None`: that of the service.
    pub environment: Option<Vec<(String, OsString)>>,
    /// Without one, there is nothing to read.
    pub input: Option<PathBuf>,
    /// Without one, both go to the log of the job. Otherwise only what it says about errors does.
    pub output: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nobody started it.
    Unknown,
    Running,
    Over(i32),
    /// It is gone without a result: the computer was started again, or somebody ended its watcher.
    Lost,
}

/// Starts it, and comes back when it can be found with `look`, whatever happens to the service.
pub fn start(home: &Home, job: &Job) -> Result<()> {
    ensure!(look(home, &job.name)? == State::Unknown, "{} was started before", job.name);
    fs::create_dir_all(home.jobs())?;
    let log = File::create(detached::file(home, &job.name, "log")?)?;
    let mut command = Command::new(this_program()?);
    if let Some(environment) = &job.environment {
        command.env_clear().envs(environment.iter().map(|(name, value)| (name, value)));
    }
    command.env("POWERCREW_HOME", home.folder()).current_dir(&job.folder);
    command.args(["run", "--record", &job.name, "--wait", "forever", "--quiet"]);
    command.args(["--kind", &job.kind, "--priority", job.priority.name()]);
    if job.joins {
        command.arg("--joins");
    }
    command.arg("--").args(&job.command);
    command.stdin(job.input.as_ref().map_or_else(|| Ok(Stdio::null()), |path| File::open(path).map(Stdio::from))?);
    let output = job.output.as_ref().map_or_else(|| log.try_clone(), File::create)?;
    command.stdout(output).stderr(log);
    let mut child = detached::launch(home, Lang::En, &job.name, command)?;
    // While the service lives it is the parent, and a child that nobody waits for never leaves.
    thread::spawn(move || child.wait());
    Ok(())
}

pub fn look(home: &Home, name: &str) -> Result<State> {
    let path = detached::file(home, name, "json")?;
    if !path.exists() {
        return Ok(State::Unknown);
    }
    // It can be in the middle of being written.
    let read = || {
        Record::read(&path).or_else(|| {
            thread::sleep(Duration::from_millis(200));
            Record::read(&path)
        })
    };
    // The result is the last thing that it writes, so it is read after looking whether the watcher is there.
    let is_watched = read().is_some_and(|record| record.is_watched());
    Ok(match read().and_then(|record| record.code) {
        Some(code) => State::Over(code),
        None if is_watched => State::Running,
        None => State::Lost,
    })
}

/// The process that stays with it, and its start.
pub fn watcher(home: &Home, name: &str) -> Option<(i32, u64)> {
    let record = Record::read(&detached::file(home, name, "json").ok()?)?;
    Some((record.watcher.pid, record.watcher.start))
}

/// Sends a signal to what runs there: its watcher passes it on. SIGKILL goes to all of it, the watcher included, and then
/// the job is `Lost`. When it is over, nobody is reached.
pub fn signal(home: &Home, name: &str, number: i32) -> Result<()> {
    let record = Record::read(&detached::file(home, name, "json")?);
    let Some(record) = record.filter(|record| record.code.is_none() && record.is_watched()) else { return Ok(()) };
    let watcher = (record.watcher.pid, record.watcher.start);
    if number == libc::SIGKILL {
        powercrew_host::signal_family(watcher, None, &[], number);
    } else {
        powercrew_host::signal(watcher.0, watcher.1, number)?;
    }
    Ok(())
}

#[cfg(not(test))]
pub fn this_program() -> Result<PathBuf> {
    Ok(std::env::current_exe()?)
}

/// A test of a part is a program of its own, in a folder below the real one.
#[cfg(test)]
pub fn this_program() -> Result<PathBuf> {
    let me = std::env::current_exe()?;
    let built = me.ancestors().map(|folder| folder.join("powercrew")).find(|path| path.is_file());
    Ok(built.expect("`cargo test` builds it"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Instant;

    fn job(place: &Path, name: &str, script: &str) -> Job {
        Job {
            name: name.to_owned(),
            kind: "agent".to_owned(),
            priority: Priority::Request,
            joins: false,
            folder: place.to_owned(),
            command: ["/bin/sh", "-c", script].map(OsString::from).to_vec(),
            environment: Some(vec![("PATH".into(), "/usr/bin:/bin".into()), ("HOME".into(), place.into())]),
            input: None,
            output: None,
        }
    }

    fn end(home: &Home, name: &str) -> State {
        let start = Instant::now();
        loop {
            match look(home, name).unwrap() {
                State::Running if start.elapsed() < Duration::from_secs(20) => thread::sleep(Duration::from_millis(20)),
                state => return state,
            }
        }
    }

    #[test]
    fn a_job_reads_and_writes_files_and_its_end_is_known() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(&place.path().join("h"));
        let (input, output) = (place.path().join("in"), place.path().join("out"));
        fs::write(&input, "hello\n").unwrap();
        let mut job =
            job(place.path(), "job-round-1", "cat; echo \"${CARGO_MANIFEST_DIR:-clean}\"; echo oops >&2; exit 4");
        (job.input, job.output) = (Some(input), Some(output.clone()));
        assert_eq!(look(&home, &job.name).unwrap(), State::Unknown);
        start(&home, &job).unwrap();
        assert_eq!(end(&home, &job.name), State::Over(4));
        assert_eq!(fs::read_to_string(output).unwrap(), "hello\nclean\n");
        assert!(fs::read_to_string(home.jobs().join("job-round-1.log")).unwrap().contains("oops"));
        assert!(start(&home, &job).is_err(), "the same job never runs twice");
    }

    #[test]
    fn a_job_that_lost_its_watcher_is_lost() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(&place.path().join("h"));
        let job = job(place.path(), "job-round-2", "echo > ready; exec sleep 60");
        start(&home, &job).unwrap();
        wait_for(&place.path().join("ready"));
        signal(&home, &job.name, libc::SIGKILL).unwrap();
        assert_eq!(end(&home, &job.name), State::Lost);
        signal(&home, &job.name, libc::SIGKILL).unwrap();
    }

    #[test]
    fn a_job_hears_a_signal_through_its_watcher() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(&place.path().join("h"));
        let script = "trap 'echo saved > saved; exit 7' INT; echo > ready; while :; do sleep 0.05; done";
        let job = job(place.path(), "job-round-3", script);
        start(&home, &job).unwrap();
        wait_for(&place.path().join("ready"));
        signal(&home, &job.name, libc::SIGINT).unwrap();
        assert_eq!(end(&home, &job.name), State::Over(7));
        assert!(place.path().join("saved").exists());
    }

    fn wait_for(path: &Path) {
        let start = Instant::now();
        while !path.exists() {
            assert!(start.elapsed() < Duration::from_secs(20), "it never came");
            thread::sleep(Duration::from_millis(20));
        }
    }
}
