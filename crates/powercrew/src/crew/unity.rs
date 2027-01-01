//! `powercrew unity`: an open Editor that is proven to have the version that is asked for. It knows nothing of the crew.
//!
//! Compiling also says that it is done when the Editor still has the old code. So the version is compiled into the
//! project, in a class of its own, and the Editor is asked which one it has.

mod nunit;

use std::collections::HashMap;
use std::fmt::{self, Display};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, io, process};

use anyhow::{Context, Result, ensure};
use powercrew_core::classify::{self, Sighting};
use powercrew_core::crew::step::{Failure, Report};
use powercrew_host::Tree;
use serde_json::Value;

use crate::paths::Home;
use crate::{run, text};

/// The exit codes: fine, the change is wrong, the computer is wrong, and a window of Unity waits for a click.
pub const WRONG: i32 = 1;
pub const MACHINE: i32 = run::NOT_NOW;
pub const CLICK: i32 = 18;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Open the Editor if there is none, compile, and prove that it has this version
    Ready(Ready),
    /// Do the same and run tests. Without any test, it fails
    Test(Test),
}

#[derive(clap::Args)]
pub struct Ready {
    /// The folder of the project
    #[arg(long)]
    pub project: PathBuf,
    /// The git tree that is in the folder
    #[arg(long)]
    pub version: String,
    /// Close the Editor first
    #[arg(long)]
    pub reopen: bool,
    /// Leave no Editor open: each run has its own
    #[arg(long)]
    pub cold: bool,
}

#[derive(clap::Args)]
pub struct Test {
    #[command(flatten)]
    pub ready: Ready,
    /// A file with the names of the tests, one per line. Without it, all of them
    #[arg(long)]
    pub tests: Option<PathBuf>,
    /// A category that does not run. Can be repeated
    #[arg(long)]
    pub skip: Vec<String>,
    /// Where `tests.json` goes
    #[arg(long)]
    pub out: PathBuf,
    /// PlayMode or EditMode
    #[arg(long, default_value = "PlayMode")]
    pub mode: String,
}

/// Says what is wrong on standard error, in English, because an agent reads it.
pub fn command(command: Command) -> Result<i32> {
    let code = match command {
        Command::Ready(ready) => Unity::at(&ready).and_then(|unity| unity.ready(&ready)).map(|()| 0),
        Command::Test(test) => run_tests(&test),
    };
    Ok(code.unwrap_or_else(|error| {
        text::say(format!("{error:#}"));
        error.downcast_ref::<Trouble>().map_or(MACHINE, |trouble| trouble.code)
    }))
}

/// What ends the command with a code of its own. Any other error is one of the computer.
#[derive(Debug)]
struct Trouble {
    code: i32,
    says: String,
}

impl Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.says)
    }
}

impl std::error::Error for Trouble {}

fn trouble(code: i32, says: impl Into<String>) -> anyhow::Error {
    Trouble { code, says: says.into() }.into()
}

/// The longest import of a project that was never opened here.
const OPENING: &str = "7200";
const WORKING: &str = "3600";
/// Without news for this long, a run of tests is over. One test may take long, and none takes this.
const SILENCE: Duration = Duration::from_secs(15 * 60);
/// How often an Editor that says that it is busy is asked again. Each time it may take minutes to be ready.
const PATIENCE: usize = 4;
/// For what it was doing before, such as a test of somebody who was ended.
const BUSY: Duration = Duration::from_secs(5 * 60);

struct Unity {
    project: PathBuf,
    version: String,
}

impl Unity {
    fn at(ready: &Ready) -> Result<Unity> {
        let project = fs::canonicalize(&ready.project).context("the folder of the project")?;
        ensure!(project.join("Assets").is_dir(), "This is not the folder of a Unity project.");
        let version = ready.version.clone();
        ensure!(!version.is_empty() && version.chars().all(|c| c.is_ascii_alphanumeric()), "This is not a version.");
        let unity = Unity { project, version };
        fs::create_dir_all(unity.ours())?;
        Ok(unity)
    }

    /// Our corner of `Library`, which Unity does not import and git does not see.
    fn ours(&self) -> PathBuf {
        self.project.join("Library/Powercrew")
    }

    fn folder(&self) -> &str {
        self.project.to_str().unwrap_or_default()
    }

    fn ready(&self, ready: &Ready) -> Result<()> {
        match self.editor() {
            Some(editor) if editor.window => {
                return Err(trouble(
                    CLICK,
                    "Somebody has this project open in a window of Unity. Close it and try again.",
                ));
            }
            Some(_) if ready.reopen || ready.cold => self.close()?,
            _ => {}
        }
        if ready.cold {
            return Ok(());
        }
        self.write_stamp()?;
        if self.editor().is_none() {
            self.open()?;
        }
        // For as long as this process lives, nobody closes the Editor as one that is not used.
        run::tell_open_editor(&Home::find()?, &self.project, Some(self.folder().to_owned()));
        // An Editor without a window stands still between two commands.
        self.ask(&["command", "editor", "set_auto_tick", "--enabled", "true"])?.fine("Unity does not answer")?;
        self.settle()?;
        let mut has = String::new();
        for _ in 0..2 {
            self.compile()?;
            has = self.settle()?;
            if has == self.version {
                return Ok(());
            }
        }
        let says = format!("Unity still has the version {has} after compiling {} twice.", self.version);
        Err(trouble(MACHINE, says))
    }

    /// What is part of the project while an Editor is open. The first file tells git to leave all of it alone. The diary is
    /// not compiled in a project without the package for tests.
    fn write_stamp(&self) -> Result<()> {
        let class =
            format!("public static class PowercrewStamp {{ public const string Version = \"{}\"; }}\n", self.version);
        let definition = r#"{"name": "PowercrewStamp", "includePlatforms": ["Editor"], "autoReferenced": false}"#;
        for (path, text) in [
            (".gitignore", "*\n"),
            ("PowercrewStamp.asmdef", definition),
            ("PowercrewStamp.cs", &class),
            ("Diary/PowercrewDiary.asmdef", include_str!("unity/Diary.asmdef")),
            ("Diary/PowercrewDiary.cs", include_str!("unity/Diary.cs")),
        ] {
            let path = self.project.join("Assets/PowercrewStamp").join(path);
            // A new date would make Unity compile again.
            if fs::read_to_string(&path).is_ok_and(|old| old == text) {
                continue;
            }
            fs::create_dir_all(path.parent().expect("it is in a folder"))?;
            fs::write(path, text)?;
        }
        Ok(())
    }

    /// The Editor that has this project open, and not the workers that it starts.
    fn editor(&self) -> Option<Sighting> {
        let tree = Tree::read().ok()?;
        let look = |pid: i32| {
            let exe = powercrew_host::executable(pid).filter(|exe| exe.ends_with("Unity"))?;
            let line = powercrew_host::command_line(pid)?;
            let line: Vec<&str> = line.iter().map(String::as_str).collect();
            let project = |sighting: &Sighting| fs::canonicalize(sighting.project.as_deref()?).ok();
            classify::process(&exe.to_string_lossy(), &line).filter(|one| project(one).as_ref() == Some(&self.project))
        };
        let mut editors: HashMap<i32, Sighting> =
            tree.iter().filter_map(|process| Some((process.pid, look(process.pid)?))).collect();
        let is_worker = |pid: i32| tree.ancestors(pid).any(|above| editors.contains_key(&above.pid));
        let top = editors.keys().copied().find(|pid| !is_worker(*pid))?;
        editors.remove(&top)
    }

    fn open(&self) -> Result<()> {
        let log = self.project.join("Logs/Editor.log");
        forget(&log)?;
        let args = ["open", self.folder(), "--batchmode", "--until-ready", "--timeout", OPENING, "--format", "json"];
        let said = self.unity(&args)?;
        let Err(error) = said.fine("Unity did not open") else { return Ok(()) };
        if !said.waits_for_a_click() {
            // With a mistake in the code it may stay open and answer nobody.
            let _ = self.close();
        }
        said.compiles(&String::from_utf8_lossy(&fs::read(log).unwrap_or_default()))?;
        Err(error)
    }

    /// Without saving: nobody works in an Editor without a window.
    fn close(&self) -> Result<()> {
        if self.editor().is_none() {
            return Ok(());
        }
        let args = ["close", self.folder(), "--force", "--timeout", "60", "--format", "json"];
        self.unity(&args)?.fine("Unity did not close")?;
        ensure!(self.editor().is_none(), "Unity said that it closed, and it is still there.");
        Ok(())
    }

    fn compile(&self) -> Result<()> {
        let said = self.ask(&["recompile", "--timeout", WORKING])?;
        said.compiles("")?;
        said.fine("Unity did not compile")
    }

    /// Ends what somebody left running in the Editor, and waits until it is quiet. Says which version is loaded there.
    fn settle(&self) -> Result<String> {
        let (start, answer) = (Instant::now(), self.ours().join("answer"));
        let ask = [&*answer.to_string_lossy(), &self.version];
        while start.elapsed() < BUSY {
            forget(&answer)?;
            self.script("Ready.cs", include_str!("unity/Ready.cs"), "PowercrewReady.Look", &ask)?;
            let text = fs::read_to_string(&answer).context("Unity gave no answer")?;
            if let Some((version, "quiet")) = text.trim_end().split_once('\n') {
                return Ok(version.to_owned());
            }
            sleep(Duration::from_millis(500));
        }
        Err(trouble(MACHINE, "Unity does not finish what it was doing before."))
    }

    /// Runs a method inside the Editor. `ask` is what it reads, one thing per line.
    fn script(&self, name: &str, code: &str, entry: &str, ask: &[&str]) -> Result<()> {
        let file = self.ours().join(name);
        fs::write(&file, code)?;
        fs::write(self.ours().join("ask"), ask.join("\n"))?;
        let file = file.to_string_lossy();
        self.ask(&["command", "script", "run", "--file", &file, "--entry", entry, "--timeout", WORKING])?
            .fine("Unity could not run a script")
    }

    /// A command that works inside the open Editor. While it compiles or loads code it turns everybody away, and then it
    /// has not begun with what was asked.
    fn ask(&self, args: &[&str]) -> Result<Said> {
        let here = ["--project-path", self.folder(), "--format", "json"];
        let mut left = PATIENCE;
        loop {
            let said = self.unity(&[args, &here].concat())?;
            left -= 1;
            if said.code != 0 && self.editor().is_none() {
                return Err(trouble(MACHINE, "Unity closed by itself."));
            }
            if !said.is_busy() || left == 0 {
                return Ok(said);
            }
            sleep(Duration::from_secs(1));
            self.unity(&[&["status", "--until-ready", "--timeout", "300"][..], &here].concat())?;
        }
    }

    /// Goes through `powercrew run`, which knows what each command costs, and that an Editor stays behind after `open`.
    fn unity(&self, args: &[&str]) -> Result<Said> {
        // Files, because what it leaves open can hold a pipe for hours.
        let [out, log] = ["said.json", "said.log"].map(|name| self.ours().join(name));
        let mut command = process::Command::new(env::current_exe()?);
        command.args(["run", "--quiet", "--", "unity"]).args(args).current_dir(&self.project);
        command.stdin(Stdio::null()).stdout(File::create(&out)?).stderr(File::create(&log)?);
        let code = command.status()?.code().unwrap_or(MACHINE);
        let [out, log] = [fs::read(out)?, fs::read(log)?].map(|text| String::from_utf8_lossy(&text).into_owned());
        let json = out.find('{').and_then(|start| serde_json::from_str(&out[start..]).ok()).unwrap_or_default();
        Ok(Said { code, json, log })
    }

    /// In the open Editor.
    fn run_warm(&self, mode: &str, filters: &[String]) -> Result<Report> {
        // A name of its own, so that what a run from before still writes is not taken for this one.
        let path = self.ours().join(format!("{}.diary", SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()));
        let name = path.to_string_lossy();
        let ask: Vec<&str> = [&*name, mode].into_iter().chain(filters.iter().map(String::as_str)).collect();
        self.script("Tests.cs", include_str!("unity/Tests.cs"), "PowercrewTests.Run", &ask)?;
        let (mut text, mut news) = (String::new(), Instant::now());
        loop {
            sleep(Duration::from_millis(300));
            // Before reading, because it can write the end and leave.
            let is_gone = self.editor().is_none();
            let now = fs::read_to_string(&path).unwrap_or_default();
            if now.len() > text.len() {
                (text, news) = (now, Instant::now());
            }
            let diary = Diary::read(&text);
            if diary.is_over {
                forget(&self.ours().join("died"))?;
                forget(&path)?;
                return Ok(diary.report);
            }
            if is_gone || news.elapsed() > SILENCE {
                return self.after_a_crash(diary, if is_gone { "closed by itself" } else { "stopped answering" });
            }
        }
    }

    /// The computer is to blame, unless the same version does it twice in the same test.
    fn after_a_crash(&self, mut diary: Diary, why: &str) -> Result<Report> {
        let _ = self.close();
        let (file, test) = (self.ours().join("died"), diary.running);
        let place = format!("{}\n{test}", self.version);
        if !test.is_empty() && fs::read_to_string(&file).is_ok_and(|before| before == place) {
            let says = format!("Unity {why} in the middle of this test, twice in a row.");
            diary.report.failed.push(Failure { test, says });
            return Ok(diary.report);
        }
        fs::write(&file, place)?;
        Err(trouble(MACHINE, format!("Unity {why} while it ran tests. The last one was: {test}")))
    }

    /// In an Editor of its own, which is only Unity's own code.
    fn run_cold(&self, mode: &str, filters: &[String], out: &Path) -> Result<Report> {
        let xml = out.join("unity.xml");
        forget(&xml)?;
        let some = |first: char| {
            filters.iter().filter(|filter| filter.starts_with(first)).cloned().collect::<Vec<_>>().join(";")
        };
        let (names, skip, file) = (some('^'), some('!'), xml.to_string_lossy());
        let mut args = vec!["test", self.folder(), "--mode", mode, "--output", &file, "--timeout", OPENING];
        args.extend(["--format", "json"]);
        if !names.is_empty() {
            args.extend(["--filter", &names]);
        }
        if !skip.is_empty() {
            args.extend(["--", "-testCategory", &skip]);
        }
        let said = self.unity(&args)?;
        if !matches!(said.code, 0 | 8) {
            said.compiles(&said.log)?;
            return Err(said.fine("Unity did not finish the tests").expect_err("its code says so"));
        }
        let report = fs::read_to_string(&xml).ok().and_then(|xml| nunit::read(&xml));
        let report = report.context("Unity said that it ran the tests and left no whole report.")?;
        if said.code == 8 && report.failed.is_empty() {
            return Err(trouble(WRONG, "Unity said that tests failed, and the report does not say which."));
        }
        Ok(report)
    }
}

fn run_tests(test: &Test) -> Result<i32> {
    let unity = Unity::at(&test.ready)?;
    fs::create_dir_all(&test.out)?;
    // The tool runs in another folder.
    let out = fs::canonicalize(&test.out)?;
    let file = out.join("tests.json");
    forget(&file)?;
    let mode = ["PlayMode", "EditMode"].into_iter().find(|mode| mode.eq_ignore_ascii_case(&test.mode));
    let mode = mode.context("The mode is PlayMode or EditMode.")?;
    let list = test.tests.as_ref().map(fs::read_to_string).transpose().context("the list of tests")?;
    let names = list.iter().flat_map(|list| list.lines()).map(str::trim).filter(|name| !name.is_empty());
    let mut filters: Vec<String> = names.map(pattern).collect();
    if list.is_some() && filters.is_empty() {
        return Err(trouble(WRONG, "The list of tests is empty, so nothing was tested."));
    }
    filters.extend(test.skip.iter().map(|category| format!("!{category}")));

    unity.ready(&test.ready)?;
    let mut report =
        if test.ready.cold { unity.run_cold(mode, &filters, &out) } else { unity.run_warm(mode, &filters) }?;
    report.of = report.of.filter(|_| list.is_some());
    let part = file.with_extension("part");
    fs::write(&part, serde_json::to_vec(&report)?)?;
    fs::rename(&part, &file)?;

    if report.ran == 0 && report.failed.is_empty() {
        return Err(trouble(
            WRONG,
            "Not one test ran. Either there is none, or none has the names that were asked for.",
        ));
    }
    for Failure { test, says } in &report.failed {
        text::say(format!("{test}: {}", says.lines().next().unwrap_or("it failed")));
    }
    Ok(if report.failed.is_empty() { 0 } else { WRONG })
}

/// What the tool of Unity answered.
struct Said {
    code: i32,
    json: Value,
    log: String,
}

impl Said {
    /// One line for each error that it lists.
    fn errors(&self, key: &str) -> String {
        let errors = self.json["errors"].as_array().into_iter().flatten();
        errors.filter_map(|error| error[key].as_str()).collect::<Vec<_>>().join("\n")
    }

    /// 12 is also an Editor that loads its code again, as long as there is one.
    fn is_busy(&self) -> bool {
        matches!(self.code, 12 | 17) || self.errors("code").contains("EDITOR_NOT_READY")
    }

    fn waits_for_a_click(&self) -> bool {
        let code = self.errors("code");
        self.code == CLICK || code.contains("BLOCKED_BY_DIALOG") && !code.contains("SAFE_MODE")
    }

    fn fine(&self, what: &str) -> Result<()> {
        if self.code == 0 {
            return Ok(());
        }
        let mut says = self.errors("message");
        if says.is_empty() {
            let lines: Vec<&str> = self.log.trim_end().lines().collect();
            says = lines[lines.len().saturating_sub(10)..].join("\n");
        }
        if self.waits_for_a_click() {
            return Err(trouble(CLICK, format!("A window of Unity waits for a click. {says}")));
        }
        Err(trouble(MACHINE, format!("{what} ({}). {says}", self.code)))
    }

    /// An error when what it says, or this log, has mistakes in the code.
    fn compiles(&self, log: &str) -> Result<()> {
        let listed = self.json["data"]["errors"].as_array().into_iter().flatten();
        let listed = listed.map(|one| {
            let [file, code, says] = ["file", "code", "message"].map(|key| one[key].as_str().unwrap_or_default());
            format!("{file}({}): error {code}: {says}", one["line"])
        });
        let said = self.errors("message");
        let told = said.lines().chain(log.lines()).filter(|line| line.contains("error CS")).map(str::to_owned);
        let mut found: Vec<String> = Vec::new();
        for line in listed.chain(told) {
            if !found.contains(&line) && found.len() < 20 {
                found.push(line);
            }
        }
        if self.code == 0 || found.is_empty() {
            return Ok(());
        }
        // Ours do not fit this version of Unity, and no change can mend that.
        let code = if found.iter().all(|line| line.contains("PowercrewStamp")) { MACHINE } else { WRONG };
        Err(trouble(code, format!("The code does not compile in Unity.\n{}", found.join("\n"))))
    }
}

/// What the Editor wrote about a run of tests, up to now.
#[derive(Default)]
struct Diary {
    report: Report,
    /// The test that began and is not over.
    running: String,
    is_over: bool,
}

impl Diary {
    fn read(text: &str) -> Diary {
        let mut diary = Diary::default();
        // The last line can be in the middle of being written.
        for line in text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
            let word = |key: &str| line[key].as_str().unwrap_or_default().to_owned();
            let (began, test, how, is_class) = (word("began"), word("ended"), word("how"), line["suite"] == true);
            diary.report.of = line["all"].as_u64().map(|all| all as u32).or(diary.report.of);
            diary.is_over |= line["over"] == true;
            if !began.is_empty() {
                diary.running = began;
            } else if !test.is_empty() && !is_class {
                diary.running.clear();
                diary.report.ran += u32::from(how != "Skipped");
            }
            if how == "Failed" {
                diary.report.failed.push(Failure { test, says: word("says") });
            }
        }
        diary
    }
}

/// A test, all of its cases or a whole class, for Unity. It takes a list with `;` in between, where `!` has a meaning too,
/// so every letter that could have one is written by its number.
fn pattern(name: &str) -> String {
    let mut pattern = String::from("^");
    for letter in name.encode_utf16() {
        match char::from_u32(letter.into()) {
            Some(letter) if letter.is_ascii_alphanumeric() || letter == '_' => pattern.push(letter),
            _ => pattern.push_str(&format!("\\u{letter:04X}")),
        }
    }
    pattern + "([.(+].*)?$"
}

fn forget(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_a_pattern_without_letters_that_mean_something() {
        assert_eq!(pattern("Boats.Float"), "^Boats\\u002EFloat([.(+].*)?$");
        assert_eq!(pattern("Sink(\"a;b\")"), "^Sink\\u0028\\u0022a\\u003Bb\\u0022\\u0029([.(+].*)?$");
        assert_eq!(pattern("água"), "^\\u00E1gua([.(+].*)?$");
    }

    #[test]
    fn a_diary_knows_the_test_that_was_running() {
        let diary = Diary::read(
            "{\"all\":9}\n{\"began\":\"A\",\"over\":false}\n{\"began\":\"\",\"ended\":\"A\",\"how\":\"Passed\"}\n\
             {\"began\":\"B\"}\n{\"ended\":\"B\",\"how\":\"Skipped\"}\n\
             {\"ended\":\"Class\",\"how\":\"Failed\",\"suite\":true,\"says\":\"no water\"}\n{\"began\":\"C\"}\n{\"ended\":\"C",
        );
        assert_eq!((diary.report.ran, diary.report.of), (1, Some(9)));
        assert_eq!((diary.running.as_str(), diary.is_over), ("C", false));
        assert_eq!(diary.report.failed, [Failure { test: "Class".into(), says: "no water".into() }]);
    }

    #[test]
    fn what_unity_answers_has_one_of_three_meanings() {
        let said = |code: i32, error: &str, log: &str| {
            let json = serde_json::json!({ "errors": [{ "code": error, "message": "" }] });
            let said = Said { code, json, log: log.to_owned() };
            let error = said.compiles(log).and_then(|()| said.fine("It failed")).unwrap_err();
            error.downcast::<Trouble>().unwrap().code
        };
        for code in [2, 3, 6, 10, 11, 12, 14, 17, 75, 127, 137] {
            assert_eq!(said(code, "OTHER", ""), MACHINE, "{code}");
        }
        assert_eq!(said(18, "", ""), CLICK);
        assert_eq!(said(6, "OPEN_BLOCKED_BY_DIALOG_SOFTWARE_TERMS", ""), CLICK);
        assert_eq!(said(6, "OPEN_BLOCKED_BY_DIALOG_SAFE_MODE", ""), MACHINE);
        assert_eq!(said(6, "", "Assets/Boat.cs(3,1): error CS1525: Invalid expression"), WRONG);
        assert_eq!(said(6, "", "Assets/PowercrewStamp/Diary/PowercrewDiary.cs(3,1): error CS0246: no"), MACHINE);
    }
}
