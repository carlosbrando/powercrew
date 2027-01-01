//! Answers the hook that Claude Code calls before each shell command.
//!
//! It sends heavy work to the background, where it can wait for its turn, and leaves the text of the command as it is:
//! the shim of that name does the waiting, and the rules, the aliases and the `PATH` of the person go on deciding. Only
//! a program without a shim gets `powercrew run --` in front, where no rule and no question is about that text. It never
//! grants permission and never refuses anything. When something is unclear it says nothing.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};
use std::{env, fs, io, panic};

use anyhow::{Context, Result, anyhow, ensure};
use powercrew_core::classify::{self, Class, SHIMS};
use powercrew_core::governor::Mode;
use powercrew_core::kinds::{AGENT, Kinds};
use powercrew_core::shell::{self, Line, Next, Simple};
use powercrew_core::{COMMAND, MINUTE};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::paths::{Home, claude_folder, named_by};
use crate::settings::Settings;
use crate::shim;

/// The tool whose commands are looked at, which is also what the hook is registered for.
pub const TOOL: &str = "Bash";

/// In a session without a person, Claude Code ends a background command after half an hour, the wait in line
/// included, unless it was given longer. This is the most it accepts.
const LONGEST: u64 = 120 * MINUTE;

/// How long a session stays patient after the hook said so: enough for the command to start.
const PATIENT: Duration = Duration::from_secs(60);

const MOVED: &str = "Powercrew moved this command to the background, because heavy commands wait for their turn on \
    this computer. You will be told when it ends. Do not start it again. The folder of the session did not change.";

pub fn main(home: &Home, agent: &str) -> i32 {
    panic::set_hook(Box::new(|_| {}));
    let answer = panic::catch_unwind(|| {
        let mut input = String::new();
        io::stdin().read_to_string(&mut input).ok()?;
        if agent == "claude" { answer(home, Surroundings::find, &input) } else { None }
    });
    if let Ok(Some(answer)) = answer {
        // Without anybody listening there is nobody to complain to.
        let _ = writeln!(io::stdout(), "{answer}");
    }
    0
}

/// What the hook knows about the session besides the call itself.
#[derive(Clone)]
struct Surroundings {
    /// The settings folder of Claude Code.
    user: Option<PathBuf>,
    /// The folder the session started in.
    project: Option<PathBuf>,
    /// The settings that a company puts on its computers.
    managed: PathBuf,
    /// Those that it puts on a Mac with its management tools.
    preferences: Vec<PathBuf>,
    /// The words that started Claude Code, when they can be read.
    started_with: Option<Vec<String>>,
    /// Whether commands may run in the background.
    background: bool,
    path: OsString,
}

impl Surroundings {
    fn find() -> Surroundings {
        let managed =
            if cfg!(target_os = "macos") { "/Library/Application Support/ClaudeCode" } else { "/etc/claude-code" };
        Surroundings {
            user: claude_folder().ok(),
            project: named_by("CLAUDE_PROJECT_DIR"),
            managed: named_by("CLAUDE_CODE_MANAGED_SETTINGS_PATH").unwrap_or_else(|| managed.into()),
            preferences: if cfg!(target_os = "macos") { managed_preferences() } else { Vec::new() },
            started_with: words_of_claude(),
            background: env::var_os("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS")
                .is_none_or(|value| value.is_empty() || value == "0" || value == "false"),
            path: env::var_os("PATH").unwrap_or_default(),
        }
    }
}

/// Those for everybody on this Mac, and those for this person.
fn managed_preferences() -> Vec<PathBuf> {
    let all = Path::new("/Library/Managed Preferences");
    let folders = [Some(all.to_owned()), named_by("USER").map(|user| all.join(user))];
    folders.into_iter().flatten().map(|folder| folder.join("com.anthropic.claudecode.plist")).collect()
}

/// The words that started the Claude Code which called us.
fn words_of_claude() -> Option<Vec<String>> {
    let tree = powercrew_host::Tree::read().ok()?;
    tree.ancestors(std::process::id() as i32).find_map(|process| {
        let words = powercrew_host::command_line(process.pid)?;
        let line: Vec<&str> = words.iter().map(String::as_str).collect();
        let seen = classify::process(powercrew_host::executable(process.pid)?.to_str()?, &line)?;
        (seen.kind == AGENT).then_some(words)
    })
}

/// What Claude Code sends.
#[derive(Deserialize)]
struct Call {
    #[serde(default)]
    session_id: String,
    tool_name: String,
    tool_input: Map<String, Value>,
    cwd: PathBuf,
    #[serde(default)]
    permission_mode: String,
    /// Present inside a subagent.
    agent_id: Option<String>,
}

fn answer(home: &Home, look_around: impl FnOnce() -> Surroundings, input: &str) -> Option<String> {
    let call: Call = serde_json::from_str(input).ok()?;
    let settings = Settings::load(home).ok()?;
    if call.tool_name != TOOL || matches!(settings.mode, Mode::Off | Mode::Observe) {
        return None;
    }
    let asked = call.tool_input.get("run_in_background").and_then(Value::as_bool).unwrap_or(false);
    if asked {
        be_patient(home, &call.session_id);
    }
    let command = call.tool_input.get("command")?.as_str()?;
    let line = shell::read(command).ok()?;
    let kinds = settings.kinds_in(&folder(&call.cwd, &line));
    // Whoever writes `&` goes on without looking, and would not notice that the work gave up waiting.
    if line.background && line.commands.iter().chain(&line.inner).any(|command| is_heavy(&kinds, command)) {
        be_patient(home, &call.session_id);
    }
    let heavy: Vec<&Simple> = line.commands.iter().filter(|command| is_heavy(&kinds, command)).collect();
    if heavy.is_empty() {
        return None;
    }

    let around = look_around();
    let rules = Rules::read(&around, &call.cwd);
    let follows = |command: &&&Simple| may_follow(home, &around.path, command) && rules.let_us_in_front(&call, command);
    let places: Vec<usize> = heavy.iter().filter(follows).map(|command| command.start).collect();
    let waits = !places.is_empty() || heavy.iter().any(|command| has_shim(home, &around.path, command));
    // What a subagent leaves in the background ends with the subagent.
    let moves = waits
        && !asked
        && around.background
        && call.agent_id.is_none()
        && heavy.len() == 1
        && one_piece(&line)
        && !rules.speak_of_running();
    if !moves && places.is_empty() {
        return None;
    }

    let mut tool_input = call.tool_input.clone();
    if !places.is_empty() {
        let before = format!("{} run -- ", shell::quote(home.bin().join(COMMAND).to_str()?));
        tool_input.insert("command".into(), shell::insert(command, &places, &before).into());
    }
    // Without a `permissionDecision`, the person's own rules decide, as they would have.
    let mut output = json!({ "hookEventName": "PreToolUse" });
    if moves {
        be_patient(home, &call.session_id);
        tool_input.insert("run_in_background".into(), true.into());
        tool_input.insert("timeout".into(), LONGEST.into());
        output["additionalContext"] = MOVED.into();
    }
    output["updatedInput"] = tool_input.into();
    Some(json!({ "hookSpecificOutput": output }).to_string())
}

fn is_heavy(kinds: &Kinds, command: &Simple) -> bool {
    let Some(program) = &command.program else { return false };
    let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
    matches!(classify::command(kinds, program, &args), Class::Heavy { .. })
}

/// Whether the command leads to a shim, as far as the line and the aliases of the person agree. A session that is older
/// than the shims does not have them in `PATH`.
fn has_shim(home: &Home, path: &OsStr, command: &Simple) -> bool {
    let program = command.program.as_deref().filter(|program| SHIMS.contains(program));
    program.is_some_and(|program| home.shims().join(program).is_symlink())
        && env::split_paths(path).any(|folder| folder == home.shims())
}

/// Whether the command would do the same with us in front. A name that is not a program in `PATH` is an alias or a
/// function, which only the shell can find.
fn may_follow(home: &Home, path: &OsStr, command: &Simple) -> bool {
    let program = command.program.as_deref().filter(|program| !SHIMS.contains(program));
    program.is_some_and(|program| program.contains('/') || shim::in_path(home, program, path).is_some())
}

/// Leaves a mark for what this session is about to start: nobody is looking, so it may wait for as long as it takes.
fn be_patient(home: &Home, session: &str) {
    let Some(mark) = mark(home, session) else { return };
    let _ = fs::create_dir_all(home.sessions());
    for old in fs::read_dir(home.sessions()).into_iter().flatten().flatten() {
        if !is_recent(&old.path()) {
            let _ = fs::remove_file(old.path());
        }
    }
    // Writing nothing into a file that is already empty does not change its time everywhere.
    let _ = fs::File::create(mark).and_then(|mark| mark.set_modified(SystemTime::now()));
}

/// Whether the hook said a moment ago that the session of this command may wait for as long as it takes.
pub fn is_patient(home: &Home) -> bool {
    env::var("CLAUDE_CODE_SESSION_ID").is_ok_and(|session| mark(home, &session).is_some_and(|mark| is_recent(&mark)))
}

fn mark(home: &Home, session: &str) -> Option<PathBuf> {
    let is_plain = !session.is_empty() && session.chars().all(|letter| letter.is_ascii_alphanumeric() || letter == '-');
    is_plain.then(|| home.sessions().join(session))
}

fn is_recent(mark: &Path) -> bool {
    let changed = fs::metadata(mark).and_then(|mark| mark.modified());
    changed.is_ok_and(|changed| changed.elapsed().is_ok_and(|age| age < PATIENT))
}

fn is_cd(command: &Simple) -> bool {
    command.program.as_deref() == Some("cd") && matches!(command.next, Next::And | Next::Then)
}

/// Where the heavy work starts: the folder of the session, or the one that the line goes to first.
fn folder(cwd: &Path, line: &Line) -> PathBuf {
    let first = line.commands.first().filter(|command| is_cd(command)).and_then(|command| command.args.first());
    first.and_then(|folder| fs::canonicalize(cwd.join(folder)).ok()).unwrap_or_else(|| cwd.to_owned())
}

/// Whether the line is a single command, perhaps after a `cd` and perhaps with its output going through others, so
/// that nothing in it depends on being answered now.
fn one_piece(line: &Line) -> bool {
    let commands = match line.commands.as_slice() {
        [first, rest @ ..] if is_cd(first) => rest,
        all => all,
    };
    let Some((last, before)) = commands.split_last() else { return false };
    matches!(last.next, Next::End | Next::Then)
        && before.iter().all(|command| command.next == Next::Pipe)
        && line.commands.iter().all(|command| command.depth == 0)
}

/// The person's own rules about shell commands.
///
/// Claude Code compares them with the command as we return it, and does not know that `powercrew run --` only starts
/// what follows. With us in front, a program that is forbidden would run, and the permission that a person gives to one
/// program would be for all of them.
struct Rules {
    texts: Vec<String>,
    allow_everything: bool,
    /// There may be a rule that we did not see, or a question about every command.
    in_doubt: bool,
}

impl Rules {
    fn read(around: &Surroundings, cwd: &Path) -> Rules {
        let mut sources: Vec<Result<Value>> =
            around.settings_files(cwd).iter().filter_map(|path| read_settings(path).transpose()).collect();
        let preferences = around.preferences.iter().filter(|path| path.try_exists().unwrap_or(true));
        sources.extend(preferences.map(|path| read_preferences(path)));
        match &around.started_with {
            Some(words) => sources.extend(settings_in(words, around.project.as_deref().unwrap_or(cwd))),
            None => sources.push(Err(anyhow!("it is not known how Claude Code was started"))),
        }
        let in_doubt = sources.iter().any(Result::is_err);
        let mut rules = Rules { texts: Vec::new(), allow_everything: false, in_doubt };
        sources.iter().flatten().for_each(|settings| rules.add(settings));
        rules
    }

    fn add(&mut self, settings: &Value) {
        let texts = |pointer: &str| {
            let list = settings.pointer(pointer).and_then(Value::as_array).into_iter().flatten();
            list.filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>()
        };
        let everything = |rule: &String| matches!(rule.as_str(), "Bash" | "Bash(*)" | "Bash(:*)");
        let allowed = texts("/permissions/allow");
        let others = [texts("/permissions/deny"), texts("/permissions/ask")].concat();
        self.allow_everything |= allowed.iter().any(everything);
        self.in_doubt |= others.iter().any(everything);
        self.texts.extend(allowed.iter().chain(&others).filter_map(|rule| about_shell(rule)));
        self.texts.extend(texts("/sandbox/excludedCommands"));
    }

    /// Whether nobody is asked about a command that starts with `powercrew run --`, and no rule is about the program
    /// behind it.
    fn let_us_in_front(&self, call: &Call, command: &Simple) -> bool {
        let nobody_asks =
            self.allow_everything || matches!(call.permission_mode.as_str(), "bypassPermissions" | "auto");
        let program = command.program.as_deref().unwrap_or_default();
        nobody_asks && !self.in_doubt && !self.texts.iter().any(|rule| speaks_of(rule, program))
    }

    /// Whether some rule is about how a command runs, and not about its text.
    fn speak_of_running(&self) -> bool {
        self.texts.iter().any(|rule| rule.starts_with("run_in_background:") || rule.starts_with("timeout:"))
    }
}

fn read_settings(path: &Path) -> Result<Option<Value>> {
    match fs::read_to_string(path) {
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(None),
        text => Ok(Some(serde_json::from_str(&text?)?)),
    }
}

/// Only the tool of macOS reads this kind of file, which can be in more than one format.
fn read_preferences(path: &Path) -> Result<Value> {
    let mut plutil = Command::new("/usr/bin/plutil");
    let output = plutil.args(["-convert", "json", "-o", "-"]).arg(path).stdin(Stdio::null()).output()?;
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// What the words that started Claude Code say about rules, in the form of settings.
fn settings_in(words: &[String], folder: &Path) -> Vec<Result<Value>> {
    let mut found = Vec::new();
    let mut words = words.iter().map(String::as_str).take_while(|word| *word != "--").peekable();
    while let Some(word) = words.next() {
        let (name, mut values) = match word.split_once('=') {
            Some((name, value)) => (name, vec![value]),
            None => (word, Vec::new()),
        };
        let list = match name {
            "--allowedTools" | "--allowed-tools" => "allow",
            "--disallowedTools" | "--disallowed-tools" => "deny",
            "--settings" | "--managed-settings" => {
                let value = values.pop().or_else(|| words.next()).context("nothing follows");
                found.push(value.and_then(|value| given_settings(value, folder)));
                continue;
            }
            // Then the rules come from somewhere else.
            "--initialize-fields"
            | "--managed-settings-in-initialize"
            | "--session-args-file"
            | "--bg-spare"
            | "--preload" => {
                found.push(Err(anyhow!("it was told elsewhere")));
                continue;
            }
            _ => continue,
        };
        if values.is_empty() {
            values.extend(std::iter::from_fn(|| words.next_if(|word| !word.starts_with('-'))));
        }
        found.push(listed_rules(&values.join(" ")).map(|rules| json!({ "permissions": { list: rules } })));
    }
    found
}

/// Settings as they follow `--settings`: the text itself, or the name of a file.
fn given_settings(value: &str, folder: &Path) -> Result<Value> {
    if value.trim_start().starts_with('{') {
        return Ok(serde_json::from_str(value)?);
    }
    let path = folder.join(value);
    ensure!(path.is_file(), "there is no such file");
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

/// The rules in a list such as `Bash(git *), Edit`. What separates them can also be inside the parentheses.
fn listed_rules(text: &str) -> Result<Vec<String>> {
    let mut open = 0;
    let rules = text.split(|letter: char| {
        match letter {
            '(' => open += 1,
            ')' => open -= 1,
            _ => {}
        }
        open == 0 && (letter == ',' || letter.is_whitespace())
    });
    let rules = rules.map(str::to_owned).collect();
    ensure!(open == 0, "a parenthesis is missing");
    Ok(rules)
}

/// The part between the parentheses in `Bash(...)`.
fn about_shell(rule: &str) -> Option<String> {
    Some(rule.strip_prefix(TOOL)?.strip_prefix('(')?.strip_suffix(')')?.trim().to_owned())
}

/// Whether a rule may be about this program. When in doubt, it is.
fn speaks_of(rule: &str, program: &str) -> bool {
    if matches!(rule, "" | "*" | ":*") {
        return false;
    }
    let name = program.rsplit('/').next().unwrap_or(program);
    let start = rule.split('*').next().unwrap_or_default();
    rule.contains(name) || (rule.contains('*') && program.starts_with(start.trim_end_matches(':')))
}

impl Surroundings {
    /// Every file where Claude Code may keep rules: in its own folder, in the project's, and in the company's.
    fn settings_files(&self, cwd: &Path) -> BTreeSet<PathBuf> {
        let mut files = BTreeSet::new();
        // The second holds what a company sends to those who sign in with its account.
        let ours = ["settings.json", "remote-settings.json"];
        files.extend(self.user.iter().flat_map(|folder| ours.map(|name| folder.join(name))));
        for start in self.project.as_deref().into_iter().chain([cwd]) {
            for folder in start.ancestors().map(Path::to_owned).chain(main_checkout(start)) {
                files.insert(folder.join(".claude/settings.json"));
                files.insert(folder.join(".claude/settings.local.json"));
            }
        }
        files.insert(self.managed.join("managed-settings.json"));
        let parts = fs::read_dir(self.managed.join("managed-settings.d")).into_iter().flatten().flatten();
        files.extend(parts.map(|part| part.path()).filter(|path| path.extension().is_some_and(|kind| kind == "json")));
        files
    }
}

/// In a git worktree, the folder of the main copy, where Claude Code keeps what the person allowed.
fn main_checkout(folder: &Path) -> Option<PathBuf> {
    let git = folder.ancestors().map(|folder| folder.join(".git")).find(|path| path.exists())?;
    let text = git.is_file().then(|| fs::read_to_string(&git).ok())??;
    let (main, _) = text.strip_prefix("gitdir:")?.trim().split_once("/.git/")?;
    Some(main.into())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    /// A home where Powercrew holds commands and has its shims, and a project.
    struct Place {
        _folder: tempfile::TempDir,
        home: Home,
        around: Surroundings,
        project: PathBuf,
    }

    impl Place {
        fn new(settings: &str) -> Place {
            let folder = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(folder.path()).unwrap();
            let home = Home::at(&root.join("powercrew"));
            fs::create_dir_all(home.shims()).unwrap();
            for name in ["dotnet", "cargo", "blender"] {
                symlink(home.bin().join(COMMAND), home.shims().join(name)).unwrap();
            }
            fs::write(home.settings(), settings).unwrap();
            let project = root.join("games/one");
            fs::create_dir_all(&project).unwrap();
            let around = Surroundings {
                user: Some(root.join("user")),
                project: Some(project.clone()),
                managed: root.join("managed"),
                preferences: vec![root.join("company.plist")],
                started_with: Some(vec!["claude".into()]),
                background: true,
                path: env::join_paths([home.shims(), root.join("programs")]).unwrap(),
            };
            Place { _folder: folder, home, around, project }
        }

        fn write(&self, path: &Path, text: &str) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn call(&self, tool_input: Value) -> Value {
            json!({
                "session_id": "abc", "cwd": self.project, "permission_mode": "default",
                "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": tool_input
            })
        }

        fn answer(&self, call: &Value) -> Option<Value> {
            let answer = answer(&self.home, || self.around.clone(), &call.to_string())?;
            let answer: Value = serde_json::from_str(&answer).unwrap();
            Some(answer["hookSpecificOutput"].clone())
        }

        fn moves(&self, command: &str) -> bool {
            let Some(answer) = self.answer(&self.call(json!({ "command": command }))) else { return false };
            assert_eq!(answer["updatedInput"]["command"], command);
            answer["updatedInput"]["run_in_background"] == true
        }

        /// The command that comes back when nobody is asked about it, with the path of `powercrew` shortened.
        fn unasked(&self, command: &str) -> Option<String> {
            let mut call = self.call(json!({ "command": command }));
            call["permission_mode"] = "bypassPermissions".into();
            let answer = self.answer(&call)?;
            Some(answer["updatedInput"]["command"].as_str().unwrap().replace(self.home.bin().to_str().unwrap(), "BIN"))
        }

        /// Whether the hook left a mark, which is then taken away.
        fn is_patient(&self) -> bool {
            fs::remove_file(self.home.sessions().join("abc")).is_ok()
        }
    }

    const QUEUE: &str = "mode = \"queue\"";
    const RENDER: &str = "/apps/Blender -b hut.blend -a";

    #[test]
    fn heavy_work_goes_to_the_background_and_its_text_stays() {
        let place = Place::new(QUEUE);
        let input = json!({ "command": "dotnet test", "description": "Run the tests", "timeout": 1000, "new": [1] });
        let answer = place.answer(&place.call(input)).unwrap();
        let expected = json!({
            "command": "dotnet test", "description": "Run the tests", "timeout": 7_200_000, "new": [1],
            "run_in_background": true
        });
        assert_eq!(answer["updatedInput"], expected);
        assert_eq!(answer["hookEventName"], "PreToolUse");
        assert!(answer.get("permissionDecision").is_none(), "it must never grant permission");
        assert!(answer["additionalContext"].as_str().unwrap().contains("The folder of the session did not change"));
        assert!(place.is_patient());
    }

    #[test]
    fn only_a_line_in_one_piece_moves() {
        let place = Place::new(QUEUE);
        for (command, expected) in [
            ("cd x && cargo b", true),
            ("A=1 cargo t 2>&1 | tail -5", true),
            ("HOME=/tmp/x cargo b", true),
            ("dotnet build && dotnet test", false),
            ("cargo b; echo $?", false),
            ("(cd x && cargo b)", false),
        ] {
            assert_eq!((place.moves(command), place.is_patient()), (expected, expected), "{command}");
        }
    }

    #[test]
    fn what_is_in_the_background_already_may_wait_for_as_long_as_it_takes() {
        let place = Place::new(QUEUE);
        let call = place.call(json!({ "command": "./build-all.sh", "run_in_background": true }));
        assert_eq!((place.answer(&call), place.is_patient()), (None, true));
        for (command, expected) in [
            ("dotnet run & sleep 5; curl localhost", true),
            ("(cd web && dotnet run > log 2>&1) &", true),
            ("echo $(cargo b & wait)", true),
            ("server & sleep 5; curl localhost", false),
            ("dotnet test; echo '&'", false),
        ] {
            let call = place.call(json!({ "command": command }));
            assert_eq!((place.answer(&call), place.is_patient()), (None, expected), "{command}");
        }
    }

    #[test]
    fn a_mark_is_for_one_session_and_does_not_last() {
        let place = Place::new(QUEUE);
        let old = place.home.sessions().join("old");
        place.write(&old, "");
        fs::File::open(&old).unwrap().set_modified(SystemTime::now() - 2 * PATIENT).unwrap();
        assert!(!is_recent(&old));
        for session in ["", "..", "a/b", "a b", "../shims/cargo"] {
            let mut call = place.call(json!({ "command": "cargo b" }));
            call["session_id"] = session.into();
            assert!(place.answer(&call).is_some());
            assert!(old.exists(), "{session:?} is no name for a file");
        }
        assert!(place.moves("cargo b"));
        assert!(is_recent(&place.home.sessions().join("abc")) && !old.exists());
    }

    #[test]
    fn a_subagent_and_a_session_without_background_keep_their_commands_in_front() {
        let mut place = Place::new(QUEUE);
        let mut call = place.call(json!({ "command": "cargo b" }));
        call["agent_id"] = "a1".into();
        assert_eq!(place.answer(&call), None);
        place.around.background = false;
        assert!(!place.moves("cargo b"));
        assert!(!place.is_patient());
    }

    #[test]
    fn the_rest_is_left_alone() {
        let place = Place::new(QUEUE);
        for command in [
            "ls -la",
            "dotnet --info",
            "powercrew run -- dotnet test",
            "/home/me/.powercrew/bin/powercrew run -- dotnet test",
            "bash -c 'dotnet test'",
            "cat <<EOF\ndotnet test\nEOF",
            "echo $(dotnet test)",
            "xcodebuild test",
        ] {
            assert_eq!(place.unasked(command), None, "{command}");
        }
        let mut other = place.call(json!({ "command": "dotnet test" }));
        other["tool_name"] = "Monitor".into();
        assert_eq!(place.answer(&other), None);
    }

    #[test]
    fn it_says_nothing_while_nothing_is_held_and_when_something_is_wrong() {
        for settings in ["", "mode = \"off\"", "mode = \"observe\"", "mode = ", "mdoe = \"full\""] {
            assert!(!Place::new(settings).moves("dotnet test"), "{settings}");
        }
        let place = Place::new(QUEUE);
        assert!(place.moves("dotnet test"));
        for input in ["", "{", "[]", "null", "{\"tool_name\":\"Bash\"}"] {
            assert_eq!(answer(&place.home, || place.around.clone(), input), None, "{input}");
        }
        assert_eq!(place.answer(&place.call(json!({ "command": 5 }))), None);
    }

    #[test]
    fn a_command_that_no_shim_would_hold_stays() {
        let mut place = Place::new(QUEUE);
        fs::remove_file(place.home.shims().join("dotnet")).unwrap();
        assert!(!place.moves("dotnet test") && place.moves("cargo b"));
        place.around.path = "/usr/bin:/bin".into();
        assert!(!place.moves("cargo b"), "this session is older than the shims");
    }

    #[test]
    fn a_program_without_a_shim_gets_us_in_front() {
        let place = Place::new(QUEUE);
        place.write(&place.project.join("powercrew.toml"), "[kinds.bake]\ncommands = [\"tools/bake\", \"bake\"]\n");
        for (command, expected) in [
            (RENDER, "BIN/powercrew run -- /apps/Blender -b hut.blend -a"),
            ("A=1 tools/bake hut; ls", "A=1 BIN/powercrew run -- tools/bake hut; ls"),
            ("cargo b && tools/bake a && tools/bake b", "cargo b && X tools/bake a && X tools/bake b"),
        ] {
            assert_eq!(place.unasked(command), Some(expected.replace('X', "BIN/powercrew run --")), "{command}");
        }
        assert_eq!(place.unasked("bake hut"), None, "it is an alias, or nothing at all");
        let program = place.around.managed.join("../programs/bake");
        place.write(&program, "");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(place.unasked("bake hut").as_deref(), Some("BIN/powercrew run -- bake hut"));
        fs::create_dir_all(place.project.join("../two")).unwrap();
        assert_eq!(place.unasked("cd ../two && tools/bake hut"), None, "that project did not declare it");
    }

    #[test]
    fn a_home_with_spaces_is_quoted() {
        let mut place = Place::new(QUEUE);
        let spaced = place.project.join("my home");
        fs::rename(place.home.folder(), &spaced).unwrap();
        place.home = Home::at(&spaced);
        assert_eq!(place.unasked("./Blender -b; ls").as_deref(), Some("'BIN/powercrew' run -- ./Blender -b; ls"));
    }

    #[test]
    fn nothing_goes_in_front_where_somebody_may_be_asked() {
        let place = Place::new(QUEUE);
        let changes = |mode: &str| {
            let mut call = place.call(json!({ "command": RENDER }));
            call["permission_mode"] = mode.into();
            place.answer(&call).is_some()
        };
        assert!(changes("auto") && changes("bypassPermissions"));
        assert!(!changes("default") && !changes("acceptEdits") && !changes("dontAsk") && !changes("new"));
        let settings = place.project.join(".claude/settings.json");
        place.write(&settings, &json!({ "permissions": { "allow": ["Bash"] } }).to_string());
        assert!(changes("default") && changes("dontAsk"));
        place.write(&settings, &json!({ "permissions": { "allow": ["Bash"], "ask": ["Bash"] } }).to_string());
        assert!(!changes("default") && !changes("bypassPermissions"));
    }

    #[test]
    fn a_program_that_a_rule_speaks_of_is_left_to_that_rule() {
        let place = Place::new(QUEUE);
        for rule in ["Bash(/apps/Blender:*)", "Bash(/apps/Blender *)", "Bash(/ap*)", "Bash(* -a)"] {
            for list in ["allow", "ask", "deny"] {
                let settings = json!({ "permissions": { list: [rule] } }).to_string();
                for file in [
                    place.around.user.clone().unwrap().join("settings.json"),
                    place.around.user.clone().unwrap().join("remote-settings.json"),
                    place.project.join(".claude/settings.json"),
                    place.project.join("../.claude/settings.local.json"),
                    place.around.managed.join("managed-settings.json"),
                    place.around.managed.join("managed-settings.d/10-team.json"),
                ] {
                    place.write(&file, &settings);
                    assert_eq!(place.unasked(RENDER), None, "{list} {rule} in {}", file.display());
                    assert!(place.moves("dotnet test"), "its text does not change");
                    fs::remove_file(&file).unwrap();
                    assert!(place.unasked(RENDER).is_some());
                }
            }
        }
    }

    #[test]
    fn rules_about_everything_or_about_something_else_do_not_matter() {
        let place = Place::new(QUEUE);
        let settings = place.project.join(".claude/settings.json");
        for permissions in [
            json!({ "allow": ["Bash(*)", "Bash(dotnet:*)"] }),
            json!({ "allow": ["Bash(git *)", "Read(./Blender/**)"], "deny": ["Bash(rm *)", "WebFetch"], "ask": [7] }),
        ] {
            place.write(&settings, &json!({ "permissions": permissions }).to_string());
            assert!(place.unasked(RENDER).is_some(), "{permissions}");
        }
        place.write(&settings, &json!({ "sandbox": { "excludedCommands": ["/apps/Blender *"] } }).to_string());
        assert_eq!(place.unasked(RENDER), None, "it would go into the sandbox");
        place.write(&settings, "{ // not JSON");
        assert_eq!(place.unasked(RENDER), None, "what cannot be read may hold a rule");
        assert!(place.moves("dotnet test"));
        fs::remove_file(&settings).unwrap();
        place.write(&place.around.preferences[0], "only macOS can read this");
        assert_eq!(place.unasked(RENDER), None);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn the_rules_of_a_managed_mac_are_read() {
        let place = Place::new(QUEUE);
        for (rule, expected) in [("git push:*", true), ("/apps/Blender:*", false)] {
            let text = format!(
                "<plist version=\"1.0\"><dict><key>permissions</key><dict><key>deny</key><array><string>Bash({rule})\
                 </string></array></dict></dict></plist>"
            );
            place.write(&place.around.preferences[0], &text);
            assert_eq!(place.unasked(RENDER).is_some(), expected, "{rule}");
        }
    }

    #[test]
    fn a_rule_about_how_commands_run_is_respected() {
        let place = Place::new(QUEUE);
        for rule in ["Bash(run_in_background:true)", "Bash(timeout:7200000)"] {
            let settings = json!({ "permissions": { "deny": [rule] } }).to_string();
            place.write(&place.project.join(".claude/settings.json"), &settings);
            assert!(!place.moves("dotnet test"), "{rule}");
        }
    }

    #[test]
    fn the_words_that_started_the_session_have_rules_too() {
        let mut place = Place::new(QUEUE);
        let file = json!({ "permissions": { "deny": ["Bash(/apps/Blender:*)"] } }).to_string();
        place.write(&place.project.join("mine.json"), &file);
        place.write(&place.project.join("harmless.json"), "{}");
        let silent: &[&[&str]] = &[
            &["--disallowedTools", "Bash(/apps/Blender:*)"],
            &["--disallowed-tools", "Edit", "Bash(rm *),Bash(/apps/Blender -b:*)"],
            &["--disallowedTools=Edit Bash(/apps/Blender:*)"],
            &["--allowed-tools", "Bash(/apps/Blender hut.blend, -b)"],
            &["--allowedTools", "Bash(/apps/Blen"],
            &["--disallowedTools", "Bash"],
            &["--settings", &file],
            &["--settings", "mine.json"],
            &["--settings=mine.json"],
            &["--managed-settings", &file],
            &["--settings", "nowhere.json"],
            &["--settings", "{"],
            &["--settings"],
            &["--bg-spare", "x.sock"],
        ];
        let usual: &[&[&str]] = &[
            &["-p", "render /apps/Blender for me"],
            &["--disallowedTools", "Edit", "Bash(rm *)", "--model", "/apps/Blender"],
            &["--settings", "harmless.json"],
            &["--allowedTools", "Edit", "--", "Bash(/apps/Blender:*)"],
        ];
        for (words, expected) in
            silent.iter().map(|words| (words, false)).chain(usual.iter().map(|words| (words, true)))
        {
            let words = [&["claude"], *words].concat();
            place.around.started_with = Some(words.iter().map(|word| (*word).to_owned()).collect());
            assert_eq!(place.unasked(RENDER).is_some(), expected, "{words:?}");
        }
        place.around.started_with = None;
        assert_eq!(place.unasked(RENDER), None, "nobody knows what it was told");
        assert!(place.moves("dotnet test"));
    }

    #[test]
    fn a_worktree_follows_the_rules_of_the_main_copy() {
        let place = Place::new(QUEUE);
        let main = place.project.join("../main");
        place.write(&place.project.join(".git"), &format!("gitdir: {}/.git/worktrees/one\n", main.display()));
        assert!(place.unasked(RENDER).is_some());
        let settings = json!({ "permissions": { "allow": ["Bash(/apps/Blender:*)"] } }).to_string();
        place.write(&main.join(".claude/settings.local.json"), &settings);
        assert_eq!(place.unasked(RENDER), None);
    }
}
