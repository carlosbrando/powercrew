//! Answers the hook that Claude Code calls before each shell command.
//!
//! At most it puts `powercrew run --` in front of heavy work. It never grants permission and never refuses anything.
//! When something is unclear it says nothing, and the command runs as it was written.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::{env, fs, io, panic};

use anyhow::Result;
use powercrew_core::classify::{self, Class};
use powercrew_core::governor::Mode;
use powercrew_core::shell::{self, Line, Next, Simple};
use powercrew_core::{COMMAND, MINUTE};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::paths::Home;
use crate::settings::Settings;

/// The tool whose commands are looked at, which is also what the hook is registered for.
pub const TOOL: &str = "Bash";

/// In a session without a person, Claude Code ends a background command after half an hour, the wait in line
/// included, unless it was given longer. This is the most it accepts.
const LONGEST: u64 = 120 * MINUTE;

const MOVED: &str = "Powercrew moved this command to the background, because heavy commands wait for their turn on \
    this computer. You will be told when it ends. Do not start it again.";

pub fn main(home: &Home, agent: &str) -> i32 {
    panic::set_hook(Box::new(|_| {}));
    let answer = panic::catch_unwind(|| {
        let mut input = String::new();
        io::stdin().read_to_string(&mut input).ok()?;
        if agent == "claude" { answer(home, &Surroundings::find(), &input) } else { None }
    });
    if let Ok(Some(answer)) = answer {
        // Without anybody listening there is nobody to complain to.
        let _ = writeln!(io::stdout(), "{answer}");
    }
    0
}

/// What the hook knows about the session besides the call itself.
struct Surroundings {
    /// The settings folder of Claude Code.
    user: Option<PathBuf>,
    /// The folder the session started in.
    project: Option<PathBuf>,
    /// The settings that a company puts on its computers.
    managed: PathBuf,
    /// Whether somebody can answer a request for permission.
    attended: bool,
    /// Whether commands may run in the background.
    background: bool,
}

impl Surroundings {
    fn find() -> Surroundings {
        let folder = |name: &str| env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let managed =
            if cfg!(target_os = "macos") { "/Library/Application Support/ClaudeCode" } else { "/etc/claude-code" };
        Surroundings {
            user: folder("CLAUDE_CONFIG_DIR").or_else(|| Some(folder("HOME")?.join(".claude"))),
            project: folder("CLAUDE_PROJECT_DIR"),
            managed: managed.into(),
            // Not documented, so its absence means nothing.
            attended: env::var_os("CLAUDE_CODE_SESSION_ATTENDED").is_none_or(|value| value != "0"),
            background: env::var_os("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS")
                .is_none_or(|value| value.is_empty() || value == "0" || value == "false"),
        }
    }
}

/// What Claude Code sends.
#[derive(Deserialize)]
struct Call {
    tool_name: String,
    tool_input: Map<String, Value>,
    cwd: PathBuf,
    #[serde(default)]
    permission_mode: String,
    /// Present inside a subagent.
    agent_id: Option<String>,
}

fn answer(home: &Home, around: &Surroundings, input: &str) -> Option<String> {
    let call: Call = serde_json::from_str(input).ok()?;
    let settings = Settings::load(home).ok()?;
    if call.tool_name != TOOL || matches!(settings.mode, Mode::Off | Mode::Observe) {
        return None;
    }
    let powercrew = home.bin().join(COMMAND);
    if !powercrew.is_file() {
        return None;
    }
    let command = call.tool_input.get("command")?.as_str()?;
    let line = shell::read(command).ok()?;
    let kinds = settings.kinds_in(&folder(&call.cwd, &line));
    let is_heavy = |command: &Simple| {
        let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
        let class = command.program.as_deref().map(|program| classify::command(&kinds, program, &args));
        matches!(class, Some(Class::Heavy { .. }))
    };
    let heavy: Vec<&Simple> = line.commands.iter().filter(|command| is_heavy(command)).collect();
    if heavy.is_empty() || line.inner.iter().any(is_heavy) {
        return None;
    }
    // With another home folder, `powercrew` would look for its service in the wrong place.
    if heavy.iter().any(|command| command.sets.iter().any(|name| name == "HOME" || name == "POWERCREW_HOME")) {
        return None;
    }
    let asked = call.tool_input.get("run_in_background").and_then(Value::as_bool).unwrap_or(false);
    // Whoever writes `&` goes on without looking, and would not notice that it gave up waiting.
    if !asked && heavy.iter().any(|command| command.next == Next::Background) {
        return None;
    }
    let programs: Vec<&str> = heavy.iter().filter_map(|command| command.program.as_deref()).collect();
    if !Rules::read(around, &call.cwd).ok()?.still_apply(around, &call.permission_mode, &programs) {
        return None;
    }

    // What a subagent leaves in the background ends with the subagent.
    let moves = !asked && around.background && call.agent_id.is_none() && heavy.len() == 1 && one_piece(&line);
    let wait = if asked || moves { "--wait forever " } else { "" };
    let before = format!("{} run {wait}-- ", shell::quote(powercrew.to_str()?));
    let places: Vec<usize> = heavy.iter().map(|command| command.start).collect();
    let mut tool_input = call.tool_input.clone();
    tool_input.insert("command".into(), shell::insert(command, &places, &before).into());
    // Without a `permissionDecision`, the person's own rules decide, as they would have.
    let mut output = json!({ "hookEventName": "PreToolUse" });
    if moves {
        tool_input.insert("run_in_background".into(), true.into());
        tool_input.insert("timeout".into(), LONGEST.into());
        output["additionalContext"] = MOVED.into();
    }
    output["updatedInput"] = tool_input.into();
    Some(json!({ "hookSpecificOutput": output }).to_string())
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
/// what follows. So a rule about `dotnet` stops applying once we are in front: what was forbidden would run, and what
/// was allowed would ask. Commands that some rule speaks of are therefore left alone.
#[derive(Default)]
struct Rules {
    allowed: Vec<String>,
    allows_everything: bool,
    /// What is forbidden, what must be asked, and what runs outside the sandbox.
    binding: Vec<String>,
}

impl Rules {
    fn read(around: &Surroundings, cwd: &Path) -> Result<Rules> {
        let mut rules = Rules::default();
        for path in around.settings_files(cwd) {
            let text = match fs::read_to_string(&path) {
                Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
                    continue;
                }
                other => other?,
            };
            rules.add(&serde_json::from_str(&text)?);
        }
        Ok(rules)
    }

    fn add(&mut self, settings: &Value) {
        let texts = |pointer: &str| {
            let list = settings.pointer(pointer).and_then(Value::as_array).into_iter().flatten();
            list.filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>()
        };
        for rule in texts("/permissions/allow") {
            self.allows_everything |= matches!(rule.as_str(), "Bash" | "Bash(*)" | "Bash(:*)");
            self.allowed.extend(about_shell(&rule));
        }
        for rule in ["/permissions/deny", "/permissions/ask"].into_iter().flat_map(texts) {
            self.binding.extend(about_shell(&rule));
        }
        self.binding.extend(texts("/sandbox/excludedCommands"));
    }

    /// Whether the rules decide the same with `powercrew run --` in front of these programs.
    fn still_apply(&self, around: &Surroundings, permission_mode: &str, programs: &[&str]) -> bool {
        let speak = |rules: &[String]| rules.iter().any(|rule| programs.iter().any(|program| speaks_of(rule, program)));
        if speak(&self.binding) {
            return false;
        }
        // Without anybody to ask, whatever runs was allowed beforehand, perhaps by a rule that we cannot see.
        let can_ask = around.attended && permission_mode != "dontAsk";
        self.allows_everything
            || match permission_mode {
                "bypassPermissions" => true,
                "auto" => !speak(&self.allowed),
                _ => can_ask && !speak(&self.allowed),
            }
    }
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
    // These two are about how the command runs, and we change that.
    let about_running = rule.starts_with("run_in_background:") || rule.starts_with("timeout:");
    about_running || rule.contains(name) || (rule.contains('*') && program.starts_with(start.trim_end_matches(':')))
}

impl Surroundings {
    /// Everywhere Claude Code may keep rules: its own folder, the project's, and the company's.
    fn settings_files(&self, cwd: &Path) -> BTreeSet<PathBuf> {
        let mut files = BTreeSet::new();
        files.extend(self.user.as_ref().map(|folder| folder.join("settings.json")));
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
    use super::*;

    /// A home where Powercrew is installed and holds commands, and a project.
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
            fs::create_dir_all(home.bin()).unwrap();
            fs::write(home.bin().join(COMMAND), "").unwrap();
            fs::write(home.settings(), settings).unwrap();
            let project = root.join("games/one");
            fs::create_dir_all(&project).unwrap();
            let around = Surroundings {
                user: Some(root.join("user")),
                project: Some(project.clone()),
                managed: root.join("managed"),
                attended: true,
                background: true,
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
            let answer: Value = serde_json::from_str(&answer(&self.home, &self.around, &call.to_string())?).unwrap();
            Some(answer["hookSpecificOutput"].clone())
        }

        /// The command that comes back, with the path of `powercrew` shortened.
        fn rewritten(&self, command: &str) -> Option<String> {
            let answer = self.answer(&self.call(json!({ "command": command })))?;
            let text = answer["updatedInput"]["command"].as_str().unwrap();
            Some(text.replace(self.home.bin().to_str().unwrap(), "BIN"))
        }
    }

    const QUEUE: &str = "mode = \"queue\"";

    #[test]
    fn heavy_work_goes_to_the_background_and_waits_as_long_as_it_takes() {
        let place = Place::new(QUEUE);
        let input = json!({ "command": "dotnet test", "description": "Run the tests", "timeout": 1000, "new": [1] });
        let answer = place.answer(&place.call(input)).unwrap();
        let command = format!("{}/powercrew run --wait forever -- dotnet test", place.home.bin().display());
        let expected = json!({
            "command": command, "description": "Run the tests", "timeout": 7_200_000, "new": [1],
            "run_in_background": true
        });
        assert_eq!(answer["updatedInput"], expected);
        assert_eq!(answer["hookEventName"], "PreToolUse");
        assert!(answer.get("permissionDecision").is_none(), "it must never grant permission");
    }

    #[test]
    fn what_has_more_to_it_stays_and_gives_up_waiting_in_time() {
        let place = Place::new(QUEUE);
        for (command, expected) in [
            ("dotnet build && dotnet test", "BIN/powercrew run -- dotnet build && BIN/powercrew run -- dotnet test"),
            ("cargo b; echo $?", "BIN/powercrew run -- cargo b; echo $?"),
            ("(cd x && cargo b)", "(cd x && BIN/powercrew run -- cargo b)"),
            ("cd x && cargo b", "cd x && BIN/powercrew run --wait forever -- cargo b"),
            ("A=1 cargo t 2>&1 | tail -5", "A=1 BIN/powercrew run --wait forever -- cargo t 2>&1 | tail -5"),
        ] {
            assert_eq!(place.rewritten(command).as_deref(), Some(expected), "{command}");
        }
        let answer = place.answer(&place.call(json!({ "command": "cargo b; echo", "timeout": 5 }))).unwrap();
        assert_eq!(answer["updatedInput"]["timeout"], 5);
        assert!(answer["updatedInput"].get("run_in_background").is_none() && answer.get("additionalContext").is_none());
    }

    #[test]
    fn what_was_sent_to_the_background_already_waits_as_long_as_it_takes() {
        let place = Place::new(QUEUE);
        let input = json!({ "command": "cargo b & cargo t", "run_in_background": true, "timeout": 5 });
        let answer = place.answer(&place.call(input)).unwrap();
        assert_eq!(answer["updatedInput"]["command"].as_str().unwrap().matches("run --wait forever -- ").count(), 2);
        assert_eq!(answer["updatedInput"]["timeout"], 5);
    }

    #[test]
    fn a_subagent_and_a_session_without_background_keep_their_commands_in_front() {
        let mut place = Place::new(QUEUE);
        let mut call = place.call(json!({ "command": "cargo b" }));
        call["agent_id"] = "a1".into();
        assert!(place.answer(&call).unwrap()["updatedInput"].get("run_in_background").is_none());
        place.around.background = false;
        assert_eq!(place.rewritten("cargo b").as_deref(), Some("BIN/powercrew run -- cargo b"));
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
            "dotnet test --filter $(cargo run)",
            "dotnet run & sleep 5; curl localhost",
            "HOME=/tmp/x cargo b",
            "env POWERCREW_HOME=/tmp/x cargo b",
        ] {
            assert_eq!(place.rewritten(command), None, "{command}");
        }
        let mut other = place.call(json!({ "command": "dotnet test" }));
        other["tool_name"] = "Monitor".into();
        assert_eq!(place.answer(&other), None);
    }

    #[test]
    fn it_says_nothing_while_nothing_is_held_and_when_something_is_wrong() {
        for settings in ["", "mode = \"off\"", "mode = \"observe\"", "mode = ", "mdoe = \"full\""] {
            assert_eq!(Place::new(settings).rewritten("dotnet test"), None, "{settings}");
        }
        let place = Place::new(QUEUE);
        assert!(place.rewritten("dotnet test").is_some());
        for input in ["", "{", "[]", "null", "{\"tool_name\":\"Bash\"}"] {
            assert_eq!(answer(&place.home, &place.around, input), None, "{input}");
        }
        assert_eq!(place.answer(&place.call(json!({ "command": 5 }))), None);
        fs::remove_file(place.home.bin().join(COMMAND)).unwrap();
        assert_eq!(place.rewritten("dotnet test"), None, "there is nothing to send it to");
    }

    #[test]
    fn a_project_has_its_own_heavy_commands() {
        let place = Place::new(QUEUE);
        place.write(&place.project.join("powercrew.toml"), "[kinds.bake]\ncommands = [\"tools/bake\"]\n");
        let forever = "BIN/powercrew run --wait forever -- ";
        assert_eq!(place.rewritten("tools/bake hut"), Some(format!("{forever}tools/bake hut")));
        fs::create_dir_all(place.project.join("../two")).unwrap();
        assert_eq!(place.rewritten("cd ../two && tools/bake hut"), None);
    }

    #[test]
    fn a_home_with_spaces_is_quoted() {
        let mut place = Place::new(QUEUE);
        let spaced = place.project.join("my home");
        fs::rename(place.home.folder(), &spaced).unwrap();
        place.home = Home::at(&spaced);
        assert_eq!(place.rewritten("cargo b; ls").as_deref(), Some("'BIN/powercrew' run -- cargo b; ls"));
    }

    #[test]
    fn a_command_that_a_rule_speaks_of_is_left_to_that_rule() {
        let speaks = |place: &Place| place.rewritten("dotnet test; ls").is_none();
        for rule in
            ["Bash(dotnet test:*)", "Bash(dotnet *)", "Bash(do*)", "Bash(* test)", "Bash(run_in_background:true)"]
        {
            for list in ["allow", "ask", "deny"] {
                let place = Place::new(QUEUE);
                let settings = json!({ "permissions": { list: [rule] } }).to_string();
                let mut files = vec![
                    place.around.user.clone().unwrap().join("settings.json"),
                    place.project.join(".claude/settings.json"),
                    place.project.join("../.claude/settings.local.json"),
                ];
                files.push(place.around.managed.join("managed-settings.json"));
                files.push(place.around.managed.join("managed-settings.d/10-team.json"));
                for file in files {
                    place.write(&file, &settings);
                    assert!(speaks(&place), "{list} {rule} in {}", file.display());
                    fs::remove_file(&file).unwrap();
                    assert!(!speaks(&place));
                }
            }
        }
    }

    #[test]
    fn rules_about_everything_or_about_something_else_do_not_matter() {
        let place = Place::new(QUEUE);
        let settings = place.project.join(".claude/settings.json");
        for permissions in [
            json!({ "allow": ["Bash", "Bash(dotnet:*)"] }),
            json!({ "allow": ["Bash(*)"] }),
            json!({ "allow": ["Bash(git *)", "Read(./dotnet/**)"], "deny": ["Bash(rm *)", "WebFetch"], "ask": [7] }),
        ] {
            place.write(&settings, &json!({ "permissions": permissions }).to_string());
            assert!(place.rewritten("dotnet test").is_some(), "{permissions}");
        }
        place.write(&settings, "{ // not JSON");
        assert_eq!(place.rewritten("dotnet test"), None, "what cannot be read may hold a rule");
        place.write(&settings, &json!({ "sandbox": { "excludedCommands": ["dotnet *"] } }).to_string());
        assert_eq!(place.rewritten("dotnet test"), None, "it would go into the sandbox");
    }

    #[test]
    fn the_permission_mode_tells_which_rules_matter() {
        let mut place = Place::new(QUEUE);
        let settings = place.project.join(".claude/settings.json");
        let changes = |place: &Place, mode: &str| {
            let mut call = place.call(json!({ "command": "dotnet test" }));
            call["permission_mode"] = mode.into();
            place.answer(&call).is_some()
        };
        assert!(changes(&place, "auto") && changes(&place, "acceptEdits") && !changes(&place, "dontAsk"));
        place.around.attended = false;
        assert!(!changes(&place, "default"), "a rule given on the command line may have allowed it");
        assert!(changes(&place, "auto") && changes(&place, "bypassPermissions"));
        place.write(&settings, &json!({ "permissions": { "allow": ["Bash(dotnet *)"] } }).to_string());
        assert!(changes(&place, "bypassPermissions") && !changes(&place, "auto"));
        place.write(&settings, &json!({ "permissions": { "deny": ["Bash(dotnet *)"] } }).to_string());
        assert!(!changes(&place, "bypassPermissions"));
    }

    #[test]
    fn a_worktree_follows_the_rules_of_the_main_copy() {
        let place = Place::new(QUEUE);
        let main = place.project.join("../main");
        place.write(&place.project.join(".git"), &format!("gitdir: {}/.git/worktrees/one\n", main.display()));
        assert!(place.rewritten("dotnet test").is_some());
        let settings = json!({ "permissions": { "allow": ["Bash(dotnet test:*)"] } }).to_string();
        place.write(&main.join(".claude/settings.local.json"), &settings);
        assert_eq!(place.rewritten("dotnet test"), None);
    }
}
