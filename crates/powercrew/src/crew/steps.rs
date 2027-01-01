//! Runs one step of a recipe: moves the place to the version, gets Unity ready, chooses the tests, runs, reads what came
//! out. All of it is one process under `powercrew run`, so that it has one turn and does not care whether the service lives.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use powercrew_core::Millis;
use powercrew_core::classify::{self, Class};
use powercrew_core::crew::recipe::{Editor, Exit, Mode, Place, Refused, Step, Tests, Values, fill, matches};
use powercrew_core::crew::step::{Failure, Report, StepKey, StepResult, StepState};
use powercrew_core::crew::{Commit, RequestId, StepId, Version};
use powercrew_core::kinds::{OTHER, Priority};
use powercrew_core::units::show_time;
use serde::{Deserialize, Serialize};

use super::git::Repository;
use super::jobs::{self, Job, State};
use super::unity::{CLICK, WRONG};
use crate::paths::{Home, write_atomically};
use crate::run::{NOT_NOW, tell_open_editor};
use crate::settings::Settings;
use crate::shim::real_program;

/// All that a step needs, written down before it starts. The service never reads the recipe again for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: StepId,
    /// From 1. From the second on, the Editor is closed and opened again.
    pub attempt: u32,
    pub request: Option<RequestId>,
    pub key: StepKey,
    pub step: Step,
    pub tests: Tests,
    pub spot: Spot,
    /// What the change is compared with, for `{from}`.
    pub from: Commit,
    /// What runs, for `{to}`. Its tree is that of the key.
    pub to: Version,
    /// Files of the project that it writes: `commits` of the step and the `files` that are made by it.
    pub writes: Vec<String>,
    pub priority: Priority,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Spot {
    /// The folder of the request, as it is. Its content is `to`.
    Request(PathBuf),
    /// A place of this project, which is moved to `to` first.
    Place { home: PathBuf, main: String, name: String, place: Place },
}

/// What is left of a step that is over.
#[derive(Clone, Debug, PartialEq)]
pub struct Over {
    pub result: StepResult,
    /// For the owner, by `shows`. They are still in the folder of the run.
    pub shows: Vec<PathBuf>,
}

/// For a step without a limit of its own, and for what it needs before it can begin. Long enough for a first import, and
/// nobody waits for ever for a program that hangs.
const LONGEST: Duration = Duration::from_secs(60 * 60);
/// How long a program that took too long has to finish by itself.
const GOODBYE: Duration = Duration::from_secs(5);
/// How much an agent gets to read: letters of the output, or failures and letters of each of them.
const NOTE: usize = 4_000;
const FAILURES: usize = 8;
const FAILURE: usize = 600;
/// The kind of work that an open Editor is.
const UNITY: &str = "unity";
const LOOK: Duration = Duration::from_millis(50);

/// Starts it as the job `job-step-<id>-<attempt>`, or does nothing if that job was started already.
pub fn start(home: &Home, run: &Run) -> Result<()> {
    if jobs::look(home, &job(run))? != State::Unknown {
        return Ok(());
    }
    home.create()?;
    let (file, folder) = (folder(home, run).join("run.json"), run.spot.folder());
    fs::create_dir_all(file.parent().context("it is in a folder")?)?;
    write_atomically(&file, &serde_json::to_string(run)?)?;
    if let Spot::Place { .. } = run.spot {
        // A job joins the Editor of the project that it was started in, so it starts there before there is anything.
        fs::create_dir_all(&folder)?;
    }
    let (kind, joins) = kind(home, run);
    let command = vec![this_program()?.into(), "step".into(), file.into()];
    let (environment, input, output) = (None, None, None);
    let priority = run.priority;
    jobs::start(home, &Job { name: job(run), kind, priority, joins, folder, command, environment, input, output })
}

/// `None` while it waits or runs. A job that is gone without a result, one without a turn and one that took too long are
/// all `StepState::Machine`.
pub fn look(home: &Home, run: &Run) -> Result<Option<Over>> {
    if jobs::look(home, &job(run))? == State::Running {
        return Ok(None);
    }
    let result = fs::read_to_string(folder(home, run).join("result.json")).ok();
    if let Some(result) = result.and_then(|text| serde_json::from_str(&text).ok()) {
        let out = out(home, run);
        let shows = found(&out, &run.step.shows).into_iter().map(|name| out.join(name)).collect();
        return Ok(Some(Over { result, shows }));
    }
    let said = tail(&home.jobs().join(format!("{}.log", job(run))));
    let lost = Trouble::machine(format!("It ended without a result.\n{said}"));
    Ok(Some(Over { result: lost.result(run), shows: Vec::new() }))
}

/// Stops it. It is over when `look` says so.
pub fn stop(home: &Home, run: &Run) {
    // Asked politely, the step would leave before its program does, and the next one would find that program in its place.
    let _ = jobs::signal(home, &job(run), libc::SIGKILL);
}

fn job(run: &Run) -> String {
    format!("job-step-{}-{}", run.id, run.attempt)
}

fn folder(home: &Home, run: &Run) -> PathBuf {
    home.crew_steps().join(format!("{}-{}", run.id, run.attempt))
}

/// `{out}` of a run. Empty when the step starts.
pub fn out(home: &Home, run: &Run) -> PathBuf {
    folder(home, run).join("out")
}

/// Where the files of `writes` are after a run that was fine, each with its path in the project. The place has moved on by
/// then.
pub fn written(home: &Home, run: &Run) -> PathBuf {
    folder(home, run).join("written")
}

impl Spot {
    fn folder(&self) -> PathBuf {
        match self {
            Spot::Request(folder) => folder.clone(),
            Spot::Place { home, name, .. } => home.join(name),
        }
    }

    fn has_unity(&self) -> bool {
        matches!(self, Spot::Place { place, .. } if place.unity)
    }

    /// Whether an Editor stays open there.
    fn is_warm(&self) -> bool {
        matches!(self, Spot::Place { place, .. } if place.unity && place.editor == Editor::Warm)
    }

    /// Brings the version there. Nobody else moves the place while the file is held.
    fn prepare(&self, to: &Version) -> Result<Option<File>> {
        let Spot::Place { home, main, name, place } = self else { return Ok(None) };
        let held = File::create(home.join(format!("{name}.lock")))?;
        held.lock()?;
        Repository { home: home.clone(), main: main.clone() }.move_place(name, place, to)?;
        Ok(Some(held))
    }
}

/// The kind of work, and whether it uses up no more than the Editor that is open. Only tests and work of the kind `unity`
/// do: for all others phase 1 would forget what they need besides, such as the phone and the memory of Xcode.
fn kind(home: &Home, run: &Run) -> (String, bool) {
    let settings = Settings::load(home).unwrap_or_else(|_| Settings::starting(home));
    let kinds = settings.kinds_in(&run.spot.folder());
    let tests = run.step.tests.map(|mode| ["unity", "test", "--mode", name_of(mode)].map(str::to_owned).to_vec());
    let words: Vec<&str> = tests.as_ref().unwrap_or(&run.step.run).iter().map(String::as_str).collect();
    let known = words.split_first().and_then(|(program, args)| match classify::command(&kinds, program, args) {
        Class::Heavy { kind, .. } => Some(kind),
        Class::Light { kind } => kind,
        _ => None,
    });
    // A kind of the project is not known in a place that is still empty, and a job with an unknown one does not start.
    let named = run.step.kind.clone().filter(|kind| kinds.contains(kind));
    let usual = if run.spot.has_unity() { UNITY } else { OTHER };
    let kind = named.or(known).unwrap_or_else(|| usual.to_owned());
    let joins = run.spot.is_warm() && kinds.get(&kind).lingers;
    (kind, joins)
}

fn name_of(mode: Mode) -> &'static str {
    match mode {
        Mode::PlayMode => "PlayMode",
        Mode::EditMode => "EditMode",
    }
}

/// `powercrew step <file>`, which is what the job runs. The file holds the `Run`, and the result goes next to it.
pub fn carry_out(home: &Home, file: &Path) -> Result<i32> {
    let run: Run = serde_json::from_str(&fs::read_to_string(file)?)?;
    // The governor can end a job in the middle and start it again. The old result goes first.
    let folder = folder(home, &run);
    for name in ["result.json", "output.txt", "tests.txt"] {
        let _ = fs::remove_file(folder.join(name));
    }
    for folder in [out(home, &run), written(home, &run)] {
        let _ = fs::remove_dir_all(&folder);
        // It fails if the old one is still there.
        fs::create_dir(folder)?;
    }
    let result = match run.spot.prepare(&run.to) {
        Ok(_held) => Work { home, run: &run, folder: run.spot.folder(), powercrew: &this_program()? }.result(),
        Err(error) => Trouble::from(error).result(&run),
    };
    write_atomically(&folder.join("result.json"), &serde_json::to_string(&result)?)?;
    Ok(match result.state {
        StepState::Ok => 0,
        StepState::Machine => NOT_NOW,
        StepState::Owner => CLICK,
        _ => 1,
    })
}

/// Why a step is not fine, and what there is to read about it.
struct Trouble {
    state: StepState,
    note: String,
}

impl Trouble {
    fn fix(note: impl Into<String>) -> Trouble {
        Trouble { state: StepState::Fix, note: note.into() }
    }

    fn machine(note: impl Into<String>) -> Trouble {
        Trouble { state: StepState::Machine, note: note.into() }
    }

    fn result(self, run: &Run) -> StepResult {
        let Trouble { state, note } = self;
        StepResult { state, failed: Vec::new(), note, tries: run.attempt, ran: None, of: None }
    }
}

/// What nobody foresaw is not the fault of the change.
impl<E: Into<anyhow::Error>> From<E> for Trouble {
    fn from(error: E) -> Trouble {
        Trouble::machine(format!("{:#}", error.into()))
    }
}

/// A step whose version is in its folder.
struct Work<'a> {
    home: &'a Home,
    run: &'a Run,
    folder: PathBuf,
    powercrew: &'a Path,
}

impl Work<'_> {
    fn result(&self) -> StepResult {
        let fine = Trouble { state: StepState::Ok, note: String::new() };
        let mut result = self.act().err().unwrap_or(fine).result(self.run);
        if let Some(report) = self.report() {
            (result.ran, result.of) = (Some(report.ran), report.of);
            if !report.failed.is_empty() && matches!(result.state, StepState::Ok | StepState::Fix) {
                result.state = StepState::Fix;
                result.note = failures(&report.failed);
                result.failed = report.failed.into_iter().map(|failure| failure.test).collect();
            }
        }
        result
    }

    fn act(&self) -> Result<(), Trouble> {
        let step = &self.run.step;
        let words = fill(&step.run, &step.args, &self.values()).map_err(|refused| {
            let (name, why) = match refused {
                Refused::Unknown(name) => (name, "is not one of this step"),
                Refused::Missing(name) => (name, "is missing"),
                Refused::Letters(name) => (name, "is empty, begins with `-` or has a letter that it cannot have"),
            };
            Trouble::fix(format!("The argument `{name}` {why}."))
        })?;
        if self.run.spot.is_warm() {
            self.open_editor()?;
        }
        match step.tests {
            Some(mode) => self.test(mode)?,
            None => self.start(&words)?,
        }
        self.keep_what_it_wrote()
    }

    fn values(&self) -> Values {
        let Run { request, from, to, key, .. } = self.run;
        let mut own = BTreeMap::from([
            ("out".to_owned(), out(self.home, self.run).to_string_lossy().into_owned()),
            ("from".to_owned(), from.0.clone()),
            ("to".to_owned(), to.commit.0.clone()),
        ]);
        own.extend(request.map(|request| ("request".to_owned(), request.to_string())));
        Values { own, args: key.args.clone() }
    }

    fn open_editor(&self) -> Result<(), Trouble> {
        let mut command = Command::new(self.powercrew);
        command.args(["unity", "ready"]);
        self.add_version(&mut command, self.run.attempt > 1);
        self.ask_unity(command, LONGEST)?;
        // A job that did not join the Editor needs it all the same, and one that nobody uses is closed.
        tell_open_editor(self.home, &self.folder, None);
        Ok(())
    }

    fn add_version(&self, command: &mut Command, reopen: bool) {
        command.arg("--project").arg(&self.folder).args(["--version", &self.run.to.tree.0]);
        if reopen {
            command.arg("--reopen");
        }
    }

    fn test(&self, mode: Mode) -> Result<(), Trouble> {
        let (run, is_cold) = (self.run, !self.run.spot.is_warm());
        let tests = match run.key.args.get("only") {
            _ if !run.key.tests.is_empty() => run.key.tests.clone(),
            Some(only) => vec![only.clone()],
            None => self.choose().unwrap_or_else(|trouble| {
                let say = |mut output: File| writeln!(output, "No tests were chosen, so all run. {}", trouble.note);
                let _ = self.output().and_then(say);
                Vec::new()
            }),
        };
        let mut command = Command::new(self.powercrew);
        command.args(["unity", "test"]);
        self.add_version(&mut command, is_cold && run.attempt > 1);
        command.arg("--out").arg(out(self.home, run)).args(["--mode", name_of(mode)]);
        command.args(run.tests.skip.iter().map(|category| format!("--skip={category}")));
        if is_cold {
            command.arg("--cold");
        }
        if !tests.is_empty() {
            command.arg("--tests").arg(self.list(&tests)?);
        }
        self.ask_unity(command, self.limit())?;
        // What was not tested must never look as if it was.
        if self.report().is_none_or(|report| report.ran == 0) {
            return Err(Trouble::machine("Unity says that all is fine, but no test ran."));
        }
        Ok(())
    }

    /// The tests that the project names for this change. None: all of them.
    fn choose(&self) -> Result<Vec<String>, Trouble> {
        if self.run.tests.choose.is_empty() {
            return Ok(Vec::new());
        }
        let values = Values { args: BTreeMap::new(), ..self.values() };
        let words = fill(&self.run.tests.choose, &BTreeMap::new(), &values)
            .map_err(|refused| Trouble::fix(format!("{refused:?}")))?;
        let path = self.file("chosen.txt");
        let code = self.wait(self.spawn(self.program(&words), File::create(&path)?)?, LONGEST)?;
        if code != 0 {
            return Err(Trouble::fix(format!("The program that names them ended with {code}.")));
        }
        let text = fs::read_to_string(path)?;
        Ok(text.lines().map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect())
    }

    fn start(&self, words: &[String]) -> Result<(), Trouble> {
        let mut command = self.program(words);
        if !self.run.key.tests.is_empty() {
            command.env("POWERCREW_TESTS", self.list(&self.run.key.tests)?);
        }
        let child = self.spawn(command, self.output()?).map_err(|error| {
            // An agent can mend a program of the project, and cannot install one.
            let is_theirs = words[0].contains('/') && !words[0].starts_with('/');
            let state = if is_theirs { StepState::Fix } else { StepState::Machine };
            Trouble { state, note: format!("`{}` cannot be started: {error}", words[0]) }
        })?;
        let code = self.wait(child, self.limit())?;
        let state = match (self.run.step.exits.get(&code), code) {
            (Some(Exit::Owner), _) => StepState::Owner,
            (Some(Exit::Machine), _) | (None, NOT_NOW) => StepState::Machine,
            (None, 0) => return Ok(()),
            (Some(Exit::Fix), _) | (None, _) => StepState::Fix,
        };
        Err(Trouble { state, note: self.end_of_output() })
    }

    fn ask_unity(&self, command: Command, limit: Duration) -> Result<(), Trouble> {
        let child = self.spawn(command, self.output()?)?;
        let state = match self.wait(child, limit)? {
            0 => return Ok(()),
            WRONG => StepState::Fix,
            CLICK => StepState::Owner,
            _ => StepState::Machine,
        };
        Err(Trouble { state, note: self.end_of_output() })
    }

    /// A name that has a shim leads to the program behind it, because this job has the turn already.
    fn program(&self, words: &[String]) -> Command {
        let name = &words[0];
        let behind = || classify::listed(name).and_then(|_| real_program(self.home, name));
        let program = if name.contains('/') { self.folder.join(name) } else { behind().unwrap_or_else(|| name.into()) };
        let mut command = Command::new(program);
        command.args(&words[1..]);
        command
    }

    fn spawn(&self, mut command: Command, output: File) -> io::Result<Child> {
        command.current_dir(&self.folder).stdin(Stdio::null()).stdout(output).stderr(self.output()?).spawn()
    }

    /// Its exit code. Whoever killed it was not the change.
    fn wait(&self, mut child: Child, limit: Duration) -> Result<i32, Trouble> {
        let (mut spent, mut last) = (Duration::ZERO, Instant::now());
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if spent >= limit {
                end(child)?;
                let limit = show_time(limit.as_millis() as Millis);
                return Err(Trouble::machine(format!("It took longer than {limit}.\n{}", self.end_of_output())));
            }
            sleep(LOOK);
            // No time passes for a step that is paused, or while the computer sleeps.
            spent += last.elapsed().min(LOOK * 10);
            last = Instant::now();
        };
        match status.signal() {
            Some(libc::SIGKILL | libc::SIGTERM | libc::SIGINT | libc::SIGHUP) => {
                Err(Trouble::machine(format!("Somebody ended it.\n{}", self.end_of_output())))
            }
            signal => Ok(status.code().or(signal.map(|signal| 128 + signal)).unwrap_or(1)),
        }
    }

    fn limit(&self) -> Duration {
        self.run.step.limit.map_or(LONGEST, |limit| Duration::from_millis(limit.0))
    }

    fn file(&self, name: &str) -> PathBuf {
        folder(self.home, self.run).join(name)
    }

    fn list(&self, tests: &[String]) -> io::Result<PathBuf> {
        let path = self.file("tests.txt");
        fs::write(&path, tests.join("\n") + "\n")?;
        Ok(path)
    }

    fn output(&self) -> io::Result<File> {
        File::options().create(true).append(true).open(self.file("output.txt"))
    }

    fn end_of_output(&self) -> String {
        tail(&self.file("output.txt"))
    }

    fn report(&self) -> Option<Report> {
        serde_json::from_str(&fs::read_to_string(self.file("out/tests.json")).ok()?).ok()
    }

    fn keep_what_it_wrote(&self) -> Result<(), Trouble> {
        let names = found(&self.folder, &self.run.writes);
        let is_there = |pattern: &String| names.iter().any(|name| matches(pattern, name));
        if let Some(missing) = self.run.writes.iter().find(|pattern| !is_there(pattern)) {
            return Err(Trouble::fix(format!("It ended well, but `{missing}` is not there.")));
        }
        for name in &names {
            let to = written(self.home, self.run).join(name);
            fs::create_dir_all(to.parent().context("it is in a folder")?)?;
            fs::copy(self.folder.join(name), to)?;
        }
        Ok(())
    }
}

/// Ends a program and all that it started. The Editor of the place is not among them.
fn end(mut child: Child) -> io::Result<()> {
    let pid = child.id() as i32;
    let root = (pid, powercrew_host::process(pid).map_or(0, |process| process.start));
    let family = powercrew_host::signal_family(root, None, &[], libc::SIGTERM);
    let asked = Instant::now();
    let is_there = |(pid, start): &(i32, u64)| {
        powercrew_host::process(*pid).is_some_and(|process| process.start == *start && !process.zombie)
    };
    while family.iter().any(is_there) && asked.elapsed() < GOODBYE {
        sleep(LOOK);
    }
    powercrew_host::signal_family(root, None, &family, libc::SIGKILL);
    child.wait().map(drop)
}

/// The files of a folder that fit one of the patterns. Links are left out, because they can lead to somewhere else.
fn found(folder: &Path, patterns: &[String]) -> BTreeSet<String> {
    let stays_inside =
        |pattern: &&String| Path::new(pattern).components().all(|part| matches!(part, Component::Normal(_)));
    let fitting = |pattern: &String| {
        // A project can have a hundred thousand files, so only the part that the pattern names is looked at.
        let start = match pattern.split_once('*') {
            Some((before, _)) => before.rsplit_once('/').map_or("", |(start, _)| start),
            None => pattern.trim_end_matches('/'),
        };
        files_below(folder, start).into_iter().filter(|name| matches(pattern, name)).collect::<Vec<_>>()
    };
    patterns.iter().filter(stays_inside).flat_map(fitting).collect()
}

fn files_below(folder: &Path, start: &str) -> Vec<String> {
    let (mut files, mut left) = (Vec::new(), vec![start.to_owned()]);
    while let Some(name) = left.pop() {
        let path = folder.join(&name);
        match fs::symlink_metadata(&path) {
            Ok(file) if file.is_file() => files.push(name),
            Ok(file) if file.is_dir() => {
                let inner = fs::read_dir(path).into_iter().flatten().flatten();
                let inner = inner.filter_map(|inner| inner.file_name().into_string().ok());
                left.extend(inner.map(|inner| format!("{name}/{inner}").trim_start_matches('/').to_owned()));
            }
            _ => {}
        }
    }
    files
}

fn failures(failed: &[Failure]) -> String {
    let tell = |failure: &Failure| {
        let says: String = failure.says.trim().chars().take(FAILURE).collect();
        format!("{}\n{says}", failure.test)
    };
    let mut told: Vec<String> = failed.iter().take(FAILURES).map(tell).collect();
    if failed.len() > FAILURES {
        told.push(format!("And {} more.", failed.len() - FAILURES));
    }
    told.join("\n\n")
}

/// The end of a file, as far as an agent wants to read it.
fn tail(path: &Path) -> String {
    let mut bytes = Vec::new();
    let _ = File::open(path).and_then(|mut file| {
        let longest = 4 * NOTE as u64;
        let start = file.metadata()?.len().saturating_sub(longest);
        file.seek(SeekFrom::Start(start))?;
        file.take(longest).read_to_end(&mut bytes)
    });
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim();
    text.chars().skip(text.chars().count().saturating_sub(NOTE)).collect()
}

#[cfg(not(test))]
fn this_program() -> Result<PathBuf> {
    Ok(std::env::current_exe()?)
}

/// A test of a part is a program of its own, in a folder below the real one.
#[cfg(test)]
fn this_program() -> Result<PathBuf> {
    let me = std::env::current_exe()?;
    let built = me.ancestors().map(|folder| folder.join("powercrew")).find(|path| path.is_file());
    built.context("`cargo test` builds it")
}

#[cfg(test)]
mod tests {
    use super::*;
    use powercrew_core::crew::Tree;
    use powercrew_core::crew::recipe::{Recipe, parse};
    use powercrew_core::units::Span;

    const UNITY_GAME: &str = include_str!("../../../../examples/unity-game/powercrew.toml");
    const PLAIN: &str = include_str!("../../../../examples/rust-program/powercrew.toml");

    struct Try {
        place: tempfile::TempDir,
        home: Home,
    }

    impl Try {
        fn new() -> Try {
            let place = tempfile::tempdir().unwrap();
            fs::create_dir(place.path().join("work")).unwrap();
            let home = Home::at(&place.path().join("h"));
            Try { place, home }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.place.path().join("work").join(name)
        }

        fn run(&self, step: Step) -> Run {
            Run {
                id: 7,
                attempt: 1,
                request: Some(12),
                key: StepKey::new("one", &Tree("t1".into())),
                step,
                tests: Tests::default(),
                spot: Spot::Request(self.path("")),
                from: Commit("c0".into()),
                to: Version { commit: Commit("c1".into()), tree: Tree("t1".into()) },
                writes: Vec::new(),
                priority: Priority::Request,
            }
        }

        fn script(&self, script: &str) -> Run {
            self.run(Step { run: ["/bin/sh", "-c", script].map(str::to_owned).to_vec(), ..Step::default() })
        }

        /// As the job does it, without a job.
        fn carry_out(&self, run: &Run) -> (StepResult, i32) {
            let file = folder(&self.home, run).join("run.json");
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, serde_json::to_string(run).unwrap()).unwrap();
            let code = carry_out(&self.home, &file).unwrap();
            (self.over(run).result, code)
        }

        fn over(&self, run: &Run) -> Over {
            let start = Instant::now();
            loop {
                if let Some(over) = look(&self.home, run).unwrap() {
                    return over;
                }
                assert!(start.elapsed() < Duration::from_secs(60), "it never ended");
                sleep(LOOK);
            }
        }

        /// A program that no process of this test ever had open for writing, because then it could not be started.
        fn program(&self, name: &str, script: &str) -> PathBuf {
            let path = self.place.path().join(name);
            let write = "printf '#!/bin/sh\n%s\n' \"$2\" > \"$1\"; chmod +x \"$1\"";
            let written = Command::new("/bin/sh").args(["-c", write, "sh"]).arg(&path).arg(script).status();
            assert!(written.unwrap().success());
            path
        }
    }

    fn wait_for(path: &Path) {
        let start = Instant::now();
        while fs::read_to_string(path).unwrap_or_default().is_empty() {
            assert!(start.elapsed() < Duration::from_secs(60), "it never came");
            sleep(LOOK);
        }
    }

    fn is_alive(pid: &Path) -> bool {
        let pid = fs::read_to_string(pid).unwrap().trim().parse().unwrap();
        powercrew_host::process(pid).is_some_and(|process| !process.zombie)
    }

    #[test]
    fn an_exit_code_says_who_is_to_blame() {
        let world = Try::new();
        let exits = BTreeMap::from([(3, Exit::Owner), (4, Exit::Machine), (75, Exit::Fix)]);
        let none = BTreeMap::new();
        for (script, exits, expected, code) in [
            ("exit 0", &none, StepState::Ok, 0),
            ("echo wrong; exit 1", &none, StepState::Fix, 1),
            ("echo wrong >&2; exit 3", &none, StepState::Fix, 1),
            ("echo wrong; exit 75", &none, StepState::Machine, 75),
            ("exit 0", &exits, StepState::Ok, 0),
            ("echo wrong; exit 3", &exits, StepState::Owner, CLICK),
            ("echo wrong; exit 4", &exits, StepState::Machine, 75),
            ("echo wrong; exit 75", &exits, StepState::Fix, 1),
            ("echo wrong; exit 5", &exits, StepState::Fix, 1),
            ("echo wrong; kill -9 $$", &none, StepState::Machine, 75),
            ("echo wrong; kill -6 $$", &none, StepState::Fix, 1),
        ] {
            let mut run = world.script(script);
            run.step.exits = exits.clone();
            let (result, given) = world.carry_out(&run);
            assert_eq!((result.state, given), (expected, code), "{script}");
            assert_eq!(result.note.contains("wrong"), expected != StepState::Ok, "{script}: {}", result.note);
            assert_eq!((result.tries, result.ran, result.failed.len()), (1, None, 0));
        }
    }

    #[test]
    fn a_program_that_is_not_there_is_mended_by_whoever_can() {
        let world = Try::new();
        for (program, expected) in [
            ("tools/none", StepState::Fix),
            ("/no/program", StepState::Machine),
            ("no-such-program", StepState::Machine),
        ] {
            let (result, _) = world.carry_out(&world.run(Step { run: vec![program.into()], ..Step::default() }));
            assert_eq!(result.state, expected, "{}", result.note);
            assert!(result.note.contains(program), "{}", result.note);
        }
    }

    #[test]
    fn a_step_that_takes_too_long_ends_with_all_that_it_started() {
        let world = Try::new();
        let mut run = world.script("trap '' TERM; echo begins; sleep 60 & echo $! > child.pid; wait; sleep 60");
        run.step.limit = Some(Span(500));
        let (result, code) = world.carry_out(&run);
        assert_eq!((result.state, code), (StepState::Machine, 75));
        assert!(result.note.contains("longer") && result.note.contains("begins"), "{}", result.note);
        assert!(!is_alive(&world.path("child.pid")));
    }

    #[test]
    fn a_report_says_which_tests_failed() {
        let world = Try::new();
        let report =
            |ran: u32, failed: &str| format!("echo '{{\"ran\":{ran},\"of\":9,\"failed\":[{failed}]}}' > \"$0\"");
        let failed = "{\"test\":\"Boats.Float\",\"says\":\"it sank\"}";
        for (script, state, names) in [
            (report(2, ""), StepState::Ok, vec![]),
            (format!("{}; exit 1", report(2, failed)), StepState::Fix, vec!["Boats.Float"]),
            // A program that forgets its exit code does not let a failure through.
            (report(2, failed), StepState::Fix, vec!["Boats.Float"]),
            (format!("{}; exit 75", report(1, failed)), StepState::Machine, vec![]),
        ] {
            let mut run = world.script(&script);
            run.step.run.push("{out}/tests.json".into());
            let (result, _) = world.carry_out(&run);
            assert_eq!((result.state, result.failed), (state, names.iter().map(|name| (*name).to_owned()).collect()));
            assert_eq!(result.of, Some(9));
            assert_eq!(result.note.contains("it sank"), state == StepState::Fix);
        }
        let mut again = world.script("cat \"$POWERCREW_TESTS\" > asked");
        again.key.tests = vec!["Boats.Float".into(), "Boats.Sink(1, 2)".into()];
        assert_eq!(world.carry_out(&again).0.state, StepState::Ok);
        assert_eq!(fs::read_to_string(world.path("asked")).unwrap(), "Boats.Float\nBoats.Sink(1, 2)\n");
    }

    #[test]
    fn what_a_step_writes_is_kept_before_the_place_moves_on() {
        let world = Try::new();
        let secret = world.place.path().join("secret");
        fs::write(&secret, "s").unwrap();
        let mut run = world.script(
            "mkdir -p art/a; echo hull > art/a/hull.fbx; echo x > art/notes.txt; echo 8 > build; \
             ln -s ../secret art/link.fbx; echo film > \"$0/film.mp4\"; echo log > \"$0/log.txt\"",
        );
        run.step.run.push("{out}".into());
        run.step.shows = vec!["*.mp4".into()];
        run.writes = vec!["build".into(), "art/**/*.fbx".into()];
        assert_eq!(world.carry_out(&run).0.state, StepState::Ok);
        assert_eq!(files_below(&written(&world.home, &run), "").len(), 2);
        assert_eq!(fs::read_to_string(written(&world.home, &run).join("art/a/hull.fbx")).unwrap(), "hull\n");
        assert_eq!(world.over(&run).shows, [out(&world.home, &run).join("film.mp4")]);
        for wrong in ["scene.unity", "art/link.fbx", "../secret", secret.to_str().unwrap()] {
            let mut run = world.script("true");
            run.writes = vec![wrong.into()];
            let (result, _) = world.carry_out(&run);
            assert!(result.state == StepState::Fix && result.note.contains(wrong), "{}", result.note);
        }
    }

    #[test]
    fn an_argument_that_could_be_an_option_runs_nothing() {
        let world = Try::new();
        let mut run = world.script("echo \"$1 $2\" > asked");
        run.step.run.extend(["sh", "{name}", "{request}-{from}-{to}"].map(str::to_owned));
        run.step.args = BTreeMap::from([("name".into(), "[a-z-]+".into())]);
        run.key.args = BTreeMap::from([("name".into(), "--all".into())]);
        let (result, _) = world.carry_out(&run);
        assert!(result.state == StepState::Fix && result.note.contains("`name`"), "{}", result.note);
        assert!(!world.path("asked").exists());
        run.key.args = BTreeMap::from([("name".into(), "a-b".into())]);
        assert_eq!(world.carry_out(&run).0.state, StepState::Ok);
        assert_eq!(fs::read_to_string(world.path("asked")).unwrap(), "a-b 12-c0-c1\n");
    }

    #[test]
    fn each_kind_of_work_gets_the_turn_that_it_needs() {
        let world = Try::new();
        let recipe = parse(UNITY_GAME).unwrap();
        let of = |recipe: &Recipe, name: &str| {
            let step = recipe.steps[name].clone();
            let place = step.place.as_ref().map(|name| (name.clone(), recipe.places[name].clone()));
            let mut run = world.run(step);
            if let Some((name, place)) = place {
                run.spot = Spot::Place { home: world.path(""), main: "main".into(), name, place };
            }
            let (kind, joins) = kind(&world.home, &run);
            format!("{kind} {joins}")
        };
        for (step, expected) in [
            ("rules", "dotnet false"),
            ("hull", "blender false"),
            ("play-tests", "playmode true"),
            ("pond", "unity true"),
            ("iphone", "iphone false"),
        ] {
            assert_eq!(of(&recipe, step), expected, "{step}");
        }
        assert_eq!(of(&parse(PLAIN).unwrap(), "tests"), "cargo false");
        let mut other = recipe;
        other.places.get_mut("unity").unwrap().editor = Editor::Cold;
        other.steps.get_mut("play-tests").unwrap().tests = Some(Mode::EditMode);
        assert_eq!(of(&other, "play-tests"), "unity false");
        let hull = other.steps.get_mut("hull").unwrap();
        (hull.run[0], hull.kind) = ("tools/hull".into(), Some("sculpt".into()));
        assert_eq!(of(&other, "hull"), "other false", "nobody knows that kind yet");
        fs::create_dir(world.path("art")).unwrap();
        fs::write(world.path("art/powercrew.toml"), "[kinds.sculpt]\nmemory = \"3GB\"").unwrap();
        assert_eq!(of(&other, "hull"), "sculpt false");
        hull_in_xcode(&mut other);
        assert_eq!(of(&other, "hull"), "xcode false");
    }

    fn hull_in_xcode(recipe: &mut Recipe) {
        let hull = recipe.steps.get_mut("hull").unwrap();
        (hull.run, hull.kind) = (vec!["xcodebuild".into(), "-scheme".into(), "Boats".into()], None);
    }

    /// Says what it was asked, and ends as `ready.code` and `test.code` say.
    const POWERCREW: &str = "
        echo \"$*\" | sed \"s|$PWD|.|g\" >> asked
        case $* in *'unity ready '*) command=ready ;; *) command=test ;; esac
        for word; do
            [ \"$before\" = --out ] && [ -e report ] && cp report \"$word/tests.json\"
            [ \"$before\" = --tests ] && cp \"$word\" list
            before=$word
        done
        echo \"$command says\"
        exit \"$(cat $command.code)\"";

    #[test]
    fn tests_run_in_the_open_editor_once_it_has_the_version() {
        let world = Try::new();
        let powercrew = world.program("fake-powercrew", POWERCREW);
        let recipe = parse(UNITY_GAME).unwrap();
        let folder = fs::canonicalize(world.path("")).unwrap();
        let try_it = |run: &Run, ready: i32, test: i32, report: &str| {
            for (name, text) in [("ready.code", ready.to_string()), ("test.code", test.to_string())] {
                fs::write(world.path(name), text).unwrap();
            }
            for name in ["asked", "report", "list"] {
                let _ = fs::remove_file(world.path(name));
            }
            if !report.is_empty() {
                fs::write(world.path("report"), report).unwrap();
            }
            let _ = fs::remove_dir_all(out(&world.home, run));
            fs::create_dir_all(out(&world.home, run)).unwrap();
            let work = Work { home: &world.home, run, folder: folder.clone(), powercrew: &powercrew };
            let result = work.result();
            (result, fs::read_to_string(world.path("asked")).unwrap())
        };
        let place = |run: &mut Run, name: &str, editor: Editor| {
            let place = Place { editor, ..recipe.places[name].clone() };
            run.spot = Spot::Place { home: world.path(""), main: "main".into(), name: name.into(), place };
        };
        let mut run = world.run(recipe.steps["play-tests"].clone());
        place(&mut run, "unity", Editor::Warm);
        run.tests =
            Tests { choose: vec!["/bin/sh".into(), "-c".into(), "echo Boats.Float".into()], skip: vec!["Slow".into()] };
        let fine = "{\"ran\":1,\"of\":9,\"failed\":[]}";

        let (result, asked) = try_it(&run, 0, 0, fine);
        assert_eq!((result.state, result.ran, result.of), (StepState::Ok, Some(1), Some(9)), "{}", result.note);
        let (ready, test) = asked.split_once('\n').unwrap();
        assert_eq!(ready, "unity ready --project . --version t1");
        assert!(test.starts_with("unity test --project . --version t1 --out "), "{test}");
        assert!(test.contains(" --mode PlayMode --skip=Slow --tests "), "{test}");
        assert_eq!(fs::read_to_string(world.path("list")).unwrap(), "Boats.Float\n");

        for (ready, test, report, expected) in [
            (1, 0, fine, StepState::Fix),
            (75, 0, fine, StepState::Machine),
            (18, 0, fine, StepState::Owner),
            (101, 0, fine, StepState::Machine),
            (0, 1, "{\"ran\":1,\"failed\":[{\"test\":\"Boats.Float\",\"says\":\"sank\"}]}", StepState::Fix),
            (0, 18, "", StepState::Owner),
            (0, 0, "", StepState::Machine),
            (0, 0, "{\"ran\":0,\"failed\":[]}", StepState::Machine),
        ] {
            let (result, asked) = try_it(&run, ready, test, report);
            assert_eq!(result.state, expected, "{ready} {test} {report}");
            assert_eq!(asked.lines().count(), if ready == 0 { 2 } else { 1 });
        }

        // The project cannot say which ones, so all run.
        run.tests.choose[2] = "echo Boats.Float; exit 1".into();
        assert!(!try_it(&run, 0, 0, fine).1.contains("--tests"));
        run.key.args = BTreeMap::from([("only".into(), "Boats.Sink".into())]);
        try_it(&run, 0, 0, fine);
        assert_eq!(fs::read_to_string(world.path("list")).unwrap(), "Boats.Sink\n");
        run.key.tests = vec!["A".into(), "B".into()];
        try_it(&run, 0, 0, fine);
        assert_eq!(fs::read_to_string(world.path("list")).unwrap(), "A\nB\n");

        run.attempt = 2;
        let (_, asked) = try_it(&run, 0, 0, fine);
        assert_eq!(asked.matches("--reopen").count(), 1);
        place(&mut run, "unity", Editor::Cold);
        let (_, asked) = try_it(&run, 0, 0, fine);
        assert!(asked.starts_with("unity test") && asked.contains("--reopen") && asked.contains("--cold"), "{asked}");

        let mut run = world
            .run(Step { run: vec!["/bin/sh".into(), "-c".into(), "exit 3".into()], ..recipe.steps["iphone"].clone() });
        place(&mut run, "phone", Editor::Warm);
        let (result, asked) = try_it(&run, 0, 0, "");
        assert_eq!(result.state, StepState::Owner);
        assert_eq!(asked, "unity ready --project . --version t1\n");
    }

    #[test]
    fn the_plain_example_goes_from_start_to_the_end() {
        let world = Try::new();
        let cargo = world.program("cargo", "echo \"$*\" >> asked; [ \"$1\" != clippy ] || { echo ugly; exit 101; }");
        let recipe = parse(PLAIN).unwrap();
        for (id, (name, expected)) in
            [("style", StepState::Fix), ("tests", StepState::Ok), ("one-test", StepState::Ok)].into_iter().enumerate()
        {
            let mut run = world.run(recipe.steps[name].clone());
            (run.id, run.step.run[0]) = (id as StepId, cargo.to_str().unwrap().to_owned());
            if name == "one-test" {
                run.key.args = BTreeMap::from([("name".into(), "counts::words".into())]);
            }
            start(&world.home, &run).unwrap();
            start(&world.home, &run).unwrap();
            let over = world.over(&run);
            assert_eq!(over.result.state, expected, "{name}: {}", over.result.note);
            start(&world.home, &run).unwrap();
            assert_eq!(world.over(&run), over);
        }
        let asked = fs::read_to_string(world.path("asked")).unwrap();
        assert_eq!(asked, "clippy --all-targets -- -D warnings\ntest\ntest counts::words\n");
    }

    #[test]
    fn a_step_that_is_stopped_is_over_with_all_that_it_started() {
        let world = Try::new();
        let run = world.script("trap '' TERM INT; sleep 60 & echo $! > child.pid; wait; sleep 60");
        assert_eq!(world.over(&run).result.state, StepState::Machine, "nobody waits for what was never started");
        start(&world.home, &run).unwrap();
        wait_for(&world.path("child.pid"));
        assert_eq!(look(&world.home, &run).unwrap(), None);
        stop(&world.home, &run);
        let over = world.over(&run);
        assert_eq!((over.result.state, over.result.tries, over.shows.len()), (StepState::Machine, 1, 0));
        let start = Instant::now();
        while is_alive(&world.path("child.pid")) {
            assert!(start.elapsed() < Duration::from_secs(10), "it is still there");
            sleep(LOOK);
        }
        stop(&world.home, &run);
    }
}
