//! Tries the whole thing on this computer with tiny processes that pretend to be large. It has a folder and a service
//! of its own, so nothing that is really running is seen or touched.

use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use powercrew_core::proto::Doing;
use powercrew_host::Memory;

use crate::paths::Home;
use crate::run::{JOB_VARIABLE, NEVER, NOT_NOW};
use crate::service::PRETEND;
use crate::text::Lang;
use crate::{client, text};

/// Not the temporary folder of macOS, whose path is too long for a socket.
const TEMPORARY: &str = "/tmp";
/// The name of the folder, before the number of the process.
const NAME: &str = "powercrew-selftest-";

const CALM: &str = "36GB 8GB 80 0";
const SHORT: &str = "36GB 30GB 38 0";
const VERY_SHORT: &str = "36GB 34GB 20 0";
const SETTINGS: &str = "mode = \"full\"\nkeep_awake = false\n[limits]\ndisk_floor = \"1MB\"\n\
    [kinds.test]\nmemory = \"2GB\"\nneeds = [\"test\"]\n";

/// Says something worth showing next to the name of the step, or nothing.
type Step = fn(&mut Place) -> Result<String>;

pub fn selftest(lang: Lang) -> Result<i32> {
    let mut place = Place::new(lang)?;
    let steps: [(&str, Step); 8] = [
        (lang.pick("reads the memory and the processes", "lê a memória e os processos"), read),
        (lang.pick("the service starts", "o serviço liga"), start),
        (lang.pick("exit codes and output pass through", "códigos de saída e textos passam"), pass_through),
        (lang.pick("the second waits for the first", "o segundo espera o primeiro"), wait_in_line),
        (lang.pick("what does not fit is refused at once", "o que não cabe é recusado na hora"), refuse),
        (lang.pick("pauses when memory is short, and resumes", "pausa com pouca memória, e retoma"), pause),
        (lang.pick("ends work in an emergency", "encerra trabalho numa emergência"), emergency),
        (lang.pick("work goes on without the service", "o trabalho segue sem o serviço"), lose_service),
    ];
    let mut failed = 0;
    for (name, step) in steps {
        match step(&mut place) {
            Ok(note) if note.is_empty() => println!("ok    {name}"),
            Ok(note) => println!("ok    {name} ({note})"),
            Err(error) => {
                failed += 1;
                println!("{} {name}: {error:#}", lang.pick("FAIL ", "FALHA"));
            }
        }
    }
    if failed > 0 {
        println!("\n{}\n{}", lang.pick("What the service said:", "O que o serviço disse:"), place.log());
        return Ok(1);
    }
    Ok(0)
}

struct Place {
    lang: Lang,
    folder: PathBuf,
    home: Home,
    service: Option<Child>,
}

impl Place {
    fn new(lang: Lang) -> Result<Place> {
        forget_dead(Path::new(TEMPORARY));
        let folder = Path::new(TEMPORARY).join(format!("{NAME}{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&folder).with_context(|| format!("cannot create {folder:?}"))?;
        let home = Home::at(&folder.join("home"));
        let place = Place { lang, folder, home, service: None };
        place.home.create()?;
        fs::write(place.home.settings(), SETTINGS)?;
        place.pretend(CALM)?;
        Ok(place)
    }

    fn pretend(&self, memory: &str) -> Result<()> {
        let new = self.folder.join("new");
        fs::write(&new, memory)?;
        Ok(fs::rename(new, self.folder.join("memory"))?)
    }

    fn command(&self, args: &[&str]) -> Result<Command> {
        let mut command = Command::new(std::env::current_exe()?);
        command.args(args).current_dir(&self.folder).stdin(Stdio::null()).stderr(Stdio::null());
        command.env("POWERCREW_HOME", self.home.folder()).env(PRETEND, self.folder.join("memory"));
        // Under `sudo` the home belongs to somebody else, and a service does not start there.
        command.env("HOME", &self.folder);
        command.env_remove(JOB_VARIABLE);
        Ok(command)
    }

    fn job(&self, options: &[&str], script: &str) -> Result<Job> {
        let args = [&["run", "--quiet", "--wait", "30s"], options, &["--", "sh", "-c", script]].concat();
        Ok(Job(self.command(&args)?.stdout(Stdio::piped()).spawn()?))
    }

    fn until(&self, what: &str, check: impl Fn() -> bool) -> Result<()> {
        let start = Instant::now();
        while !check() {
            if start.elapsed() > Duration::from_secs(20) {
                bail!("{what}");
            }
            sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    fn has(&self, check: impl Fn(&Doing) -> bool) -> bool {
        client::look(&self.home).is_ok_and(|picture| picture.jobs.iter().any(|job| check(&job.state)))
    }

    fn lines(&self, file: &str) -> usize {
        fs::read_to_string(self.folder.join(file)).unwrap_or_default().lines().count()
    }

    fn log(&self) -> String {
        fs::read_to_string(self.home.log()).unwrap_or_default()
    }
}

/// Removes what the self tests of this user that were killed left behind.
fn forget_dead(temporary: &Path) {
    for entry in fs::read_dir(temporary).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let process = name.to_str().and_then(|name| name.strip_prefix(NAME)?.parse::<i32>().ok());
        // This does not follow links, and anybody can put one there.
        let is_ours = entry.metadata().is_ok_and(|entry| entry.is_dir() && entry.uid() == powercrew_host::user());
        // One with our number is of a process that had it before.
        let is_dead = |process| process == std::process::id() as i32 || powercrew_host::process(process).is_none();
        if is_ours && process.is_some_and(is_dead) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Some(mut service) = self.service.take() {
            let _ = service.kill();
            let _ = service.wait();
        }
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// Ends with the test, whatever happens. The watcher takes its command along.
struct Job(Child);

impl Job {
    fn code(mut self) -> Result<(Option<i32>, String)> {
        let start = Instant::now();
        while self.0.try_wait()?.is_none() {
            ensure!(start.elapsed() < Duration::from_secs(60), "it did not end");
            sleep(Duration::from_millis(20));
        }
        let mut said = String::new();
        if let Some(mut out) = self.0.stdout.take() {
            std::io::Read::read_to_string(&mut out, &mut said)?;
        }
        Ok((self.0.wait()?.code(), said))
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            // SAFETY: a plain signal to our own child, which has not been collected yet.
            unsafe { libc::kill(self.0.id() as i32, libc::SIGTERM) };
            let _ = self.0.wait();
        }
    }
}

fn expect(found: Option<i32>, wanted: i32) -> Result<()> {
    ensure!(found == Some(wanted), "exit code {found:?}, not {wanted}");
    Ok(())
}

fn read(place: &mut Place) -> Result<String> {
    let memory = powercrew_host::memory()?;
    ensure!(memory.demand > 0 && memory.demand < memory.ram * 8 && memory.level <= 100, "{memory:?}");
    let me = std::process::id() as i32;
    ensure!(powercrew_host::Tree::read()?.get(me).is_some(), "this process is not in the list");
    ensure!(powercrew_host::footprint(me).is_some_and(|bytes| bytes > 0), "the memory of a process cannot be read");
    ensure!(powercrew_host::executable(me).is_some(), "the program of a process cannot be read");
    Ok(measured(place.lang, &memory))
}

fn measured(lang: Lang, memory: &Memory) -> String {
    let (used, ram, level) = (text::size(lang, memory.demand), text::size(lang, memory.ram), memory.level);
    lang.pick(
        format!("{used} of {ram} in use, system level {level}%"),
        format!("em uso {used} de {ram}, nível do sistema {level}%"),
    )
}

fn start(place: &mut Place) -> Result<String> {
    let log = fs::OpenOptions::new().create(true).append(true).open(place.home.log())?;
    let mut service = place.command(&["service", "run"])?;
    // It leaves when this pipe closes, also if this process is killed.
    place.service = Some(service.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(log).spawn()?);
    place.until("it does not answer", || client::look(&place.home).is_ok())?;
    Ok(String::new())
}

fn pass_through(place: &mut Place) -> Result<String> {
    let (code, said) = place.job(&[], "echo hello; exit 7")?.code()?;
    expect(code, 7)?;
    ensure!(said == "hello\n", "the output was {said:?}");
    let (code, _) = place.job(&[], "kill -9 $$")?.code()?;
    expect(code, 137)?;
    Ok(String::new())
}

fn wait_in_line(place: &mut Place) -> Result<String> {
    let first = place.job(&["--kind", "test"], "echo 1 >> order; sleep 1; echo 1 >> order")?;
    place.until("the first did not start", || place.lines("order") > 0)?;
    let second = place.job(&["--kind", "test"], "echo 2 >> order")?;
    place.until("the second did not wait", || place.has(|state| *state == Doing::Waiting))?;
    let picture = client::look(&place.home).map_err(|trouble| anyhow!(trouble.say(Lang::En)))?;
    let block = picture.jobs.iter().find_map(|job| job.block.as_ref()).context("no reason was given")?;
    let reason = text::block(Lang::En, block);
    ensure!(reason.contains("in use by job"), "the reason was: {reason}");
    expect(first.code()?.0, 0)?;
    expect(second.code()?.0, 0)?;
    ensure!(fs::read_to_string(place.folder.join("order"))? == "1\n1\n2\n", "they ran at the same time");
    Ok(String::new())
}

fn refuse(place: &mut Place) -> Result<String> {
    expect(place.job(&["--memory", "90GB"], "true")?.code()?.0, NEVER)?;
    Ok(String::new())
}

const COUNT: &str = "i=0; while [ $i -lt 40 ]; do i=$((i+1)); echo $i >> count; sleep 0.1; done";

fn pause(place: &mut Place) -> Result<String> {
    // The last one to run is never paused, so there are two.
    let _older = place.job(&["--priority", "delivery"], "echo > older; sleep 60")?;
    place.until("the first did not start", || place.lines("older") > 0)?;
    let job = place.job(&["--kind", "test"], COUNT)?;
    place.until("the second did not start", || place.lines("count") > 2)?;
    place.pretend(SHORT)?;
    place.until("it was not paused", || place.has(|state| matches!(state, Doing::Paused)))?;
    sleep(Duration::from_millis(300));
    let before = place.lines("count");
    sleep(Duration::from_millis(500));
    ensure!(place.lines("count") == before, "it said it was paused and kept running");
    place.pretend(CALM)?;
    expect(job.code()?.0, 0)?;
    ensure!(place.lines("count") == 40, "part of the work was lost");
    Ok(String::new())
}

fn emergency(place: &mut Place) -> Result<String> {
    let job = place.job(&["--kind", "test"], "echo > late; sleep 60")?;
    place.until("it did not start", || place.lines("late") > 0)?;
    place.pretend(VERY_SHORT)?;
    let code = job.code()?.0;
    place.pretend(CALM)?;
    expect(code, NOT_NOW)?;
    place.until("the computer did not calm down", || {
        client::look(&place.home).is_ok_and(|picture| picture.color == powercrew_core::pressure::Color::Green)
    })?;
    Ok(String::new())
}

fn lose_service(place: &mut Place) -> Result<String> {
    let job = place.job(&["--kind", "test"], "echo > going; sleep 1; echo > going; exit 9")?;
    place.until("it did not start", || place.lines("going") > 0)?;
    if let Some(mut service) = place.service.take() {
        service.kill()?;
        service.wait()?;
    }
    expect(job.code()?.0, 9)?;
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn what_it_read_is_said_as_people_write_numbers() {
        let memory = Memory { ram: 36 << 30, demand: 21 << 29, level: 80, swap: 0 };
        assert_eq!(measured(Lang::En, &memory), "10.5 GB of 36.0 GB in use, system level 80%");
        assert_eq!(measured(Lang::Pt, &memory), "em uso 10,5 GB de 36,0 GB, nível do sistema 80%");
    }

    #[test]
    fn only_the_leftovers_of_dead_self_tests_are_removed() {
        let place = tempfile::tempdir().unwrap();
        let mut dead = Command::new("true").spawn().unwrap();
        dead.wait().unwrap();
        let mut alive = Command::new("sleep").arg("60").spawn().unwrap();
        let elsewhere = place.path().join("elsewhere");
        let (living, before_us) = (format!("{NAME}{}", alive.id()), format!("{NAME}{}", std::process::id()));
        for name in ["elsewhere", &format!("{NAME}{}", dead.id()), &living, &before_us, "powercrew-selftest-mine"] {
            fs::create_dir_all(place.path().join(name).join("home")).unwrap();
        }
        // No process has a number like this.
        symlink(&elsewhere, place.path().join(format!("{NAME}{}", i32::MAX))).unwrap();
        forget_dead(place.path());
        alive.kill().unwrap();
        alive.wait().unwrap();
        let mut left: Vec<_> = fs::read_dir(place.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        left.sort();
        let mut expected = ["elsewhere", &living, &format!("{NAME}{}", i32::MAX), "powercrew-selftest-mine"];
        expected.sort();
        assert_eq!(left, expected);
        assert!(elsewhere.join("home").exists());
    }
}
