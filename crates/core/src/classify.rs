//! Tells heavy work from light work, by the command that starts it or by the process that is already running.

use std::path::Path;

use crate::kinds::{AGENT, Kinds};

/// What a command line amounts to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Class {
    /// Light, or not ours to judge: it runs right away. The kind is there when the settings say that it is light.
    Light { kind: Option<String> },
    /// It talks to an Editor that is already open. It runs right away, and it shows that Editor is in use.
    Uses { project: Option<String> },
    /// It waits for its turn. With `joins`, it goes through the Editor that has the project open, when there is one.
    Heavy { kind: String, project: Option<String>, joins: bool },
    /// It opens a coding agent.
    Agent,
}

impl Class {
    const LIGHT: Class = Class::Light { kind: None };

    fn heavy(kind: &str) -> Class {
        Class::Heavy { kind: kind.to_owned(), project: None, joins: false }
    }
}

fn file_name(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// The value of `--flag value` or `--flag=value`, whatever the case of the flag.
fn option<'a>(args: &[&'a str], flag: &str) -> Option<&'a str> {
    args.iter().enumerate().find_map(|(index, arg)| {
        if arg.eq_ignore_ascii_case(flag) {
            return args.get(index + 1).copied();
        }
        let (name, value) = arg.split_once('=')?;
        name.eq_ignore_ascii_case(flag).then_some(value)
    })
}

fn has(args: &[&str], flags: &[&str]) -> bool {
    args.iter().any(|arg| flags.iter().any(|flag| arg.eq_ignore_ascii_case(flag)))
}

/// What is for the program itself. What follows `--` is for another one.
fn own<'a, 'b>(args: &'b [&'a str]) -> &'b [&'a str] {
    args.split(|arg| *arg == "--").next().unwrap_or_default()
}

/// Judges a command by its program and arguments, as typed.
pub fn command(kinds: &Kinds, program: &str, args: &[&str]) -> Class {
    let class = match declared(kinds, program, args) {
        Some(kind) => Class::heavy(&kind),
        None => known(spelled(program, args), args),
    };
    match class {
        Class::Heavy { kind, .. } if !kinds.get(&kind).heavy => Class::Light { kind: Some(kind) },
        class => class,
    }
}

/// Judges the programs that everybody has, without looking at the settings.
fn known(program: &str, args: &[&str]) -> Class {
    if asks_about_itself(program, args) {
        return Class::LIGHT;
    }
    match program {
        "unity" => unity(args),
        "Unity" => editor(args),
        "blender" if !has_window(args) => Class::heavy("blender"),
        "xcodebuild" => xcodebuild(args),
        "dotnet" => dotnet(args),
        "cargo" => cargo(args),
        "swift" if matches!(args.first(), Some(&("build" | "test" | "run"))) && !has(args, &["--show-bin-path"]) => {
            Class::heavy("swift")
        }
        "claude" => claude(args),
        "codex" => codex(args),
        _ => Class::LIGHT,
    }
}

/// The name of a program as our lists have it. The Editor is called `Unity` and the tool `unity`, and on a Mac either
/// name may lead to the other. Only the tool begins with a verb.
pub fn spelled<'a>(program: &'a str, args: &[&str]) -> &'a str {
    let name = file_name(program);
    let is_editor = name == "Unity" && args.first().is_none_or(|arg| arg.starts_with('-'));
    listed(name).filter(|_| !is_editor).unwrap_or(name)
}

/// Whether the program only shows its help or its version. What follows the name of what `swift run` starts is for
/// another program, and so is what follows `--`: `blender -b hut.blend -P render.py -- -h 1080` is a render.
fn asks_about_itself(program: &str, args: &[&str]) -> bool {
    let questions: &[&str] = match program {
        // The Editor leaves every word to the method that it runs, and agents take a text.
        "Unity" | "claude" | "codex" => return false,
        // There `--version` says which one to install.
        "cargo" if cargo_words(args).0 == Some("install") => &["--help", "-h"],
        "dotnet" => &["--help", "-h", "-?", "/?", "--version", "-version", "/version"],
        _ => &["--help", "-h", "--version"],
    };
    let names_a_tool =
        |index: usize| program == "swift" && args[0] == "run" && index > 0 && !args[index].starts_with('-');
    let asked = own(args).iter().enumerate().take_while(|(index, _)| !names_a_tool(*index));
    asked.into_iter().any(|(_, arg)| questions.contains(arg))
}

/// Whether a person sees this Blender.
fn has_window(args: &[&str]) -> bool {
    !has(own(args), &["-b", "--background"])
}

/// The kind whose settings name this command. An entry such as `tools/bake.py` matches by the end of the path, and
/// `python3 tools/bake.py` also by the first arguments.
fn declared(kinds: &Kinds, program: &str, args: &[&str]) -> Option<String> {
    let ends = |typed: &str, entry: &str| Path::new(typed).ends_with(entry.trim_start_matches("./"));
    kinds.iter().find_map(|(name, kind)| {
        kind.commands.iter().find_map(|entry| {
            let mut words = entry.split_whitespace();
            let matches = ends(program, words.next()?)
                && words.clone().count() <= args.len()
                && words.zip(args).all(|(word, arg)| word == *arg || ends(arg, word));
            matches.then(|| name.to_owned())
        })
    })
}

/// The Unity command line tool.
fn unity(args: &[&str]) -> Class {
    let ours = own(args);
    let words = positional(ours);
    let flag = option(ours, "--project-path").map(str::to_owned);
    let (verb, rest) = match words.as_slice() {
        ["projects", "audit", ..] => return Class::Uses { project: flag },
        ["projects", verb @ ("open" | "upgrade"), rest @ ..]
        | ["watch", verb @ "test", rest @ ..]
        | [verb, rest @ ..] => (*verb, rest),
        [] => return Class::LIGHT,
    };
    let project = flag.clone().or_else(|| rest.first().map(|word| (*word).to_owned()));
    let plays = option(ours, "--mode").is_some_and(|mode| mode.eq_ignore_ascii_case("playmode"));
    let heavy =
        |kind: &str, project: Option<String>, joins: bool| Class::Heavy { kind: kind.to_owned(), project, joins };
    match verb {
        "test" => heavy(if plays { "playmode" } else { "unity" }, project, false),
        "run" => heavy("unity", project, option(ours, "--command").is_some()),
        "upgrade" => heavy("unity", project, false),
        "build" if has(ours, &["--list-targets", "--list-profiles"]) || rest.first() == Some(&"run") => Class::LIGHT,
        "build" => heavy("unity", project, option(ours, "--target").is_some()),
        "assets" if matches!(rest.first(), Some(&("import" | "export"))) => heavy("unity", flag, false),
        // Without `--batchmode` this is a person opening their own window: never in line, never closed by us.
        "open" if has(ours, &["--batchmode"]) => heavy("unity", project, false),
        // These work inside an Editor that is already open, and fail without one.
        "recompile" => Class::Uses { project },
        "command" | "cmd" | "request" | "list" | "status" | "job" => Class::Uses { project: flag },
        _ => Class::LIGHT,
    }
}

/// The options of the Unity tool that take a value, so that the value is not mistaken for the project.
const UNITY_VALUES: &[&str] = &[
    "--mode",
    "--filter",
    "--output",
    "-o",
    "--editor-version",
    "--timeout",
    "--format",
    "--project-path",
    "--build-target",
    "--build-target-group",
    "--target",
    "--profile",
    "--create-profile",
    "--execute-method",
    "--log-file",
    "--report-format",
    "--junit-output",
    "--coverage-output",
    "--coverage-options",
    "--args",
    "--since",
    "--shard",
    "--shard-inventory",
    "--retries",
    "--accelerator",
    "--proxy",
    "--command",
    "--editor-path",
    "-e",
    "--architecture",
    "-a",
    "--to",
    "--ignore",
    "--build-version",
    "--versioning-strategy",
    "--provenance-path",
    "--cloud-org",
    "--color",
    "--parallel",
    "--android-version-code",
    "--android-target-sdk-version",
    "--android-symbol-type",
    "--android-export-type",
    "--android-keystore-password",
    "--android-key-alias",
    "--android-key-alias-password",
];

fn positional<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut words = Vec::new();
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
        } else if arg.starts_with('-') {
            skip = UNITY_VALUES.contains(arg);
        } else {
            words.push(*arg);
        }
    }
    words
}

/// The Editor itself, started by its own path.
fn editor(args: &[&str]) -> Class {
    if !has(args, &["-batchmode"]) {
        return Class::LIGHT;
    }
    let play = option(args, "-testPlatform").is_some_and(|mode| mode.eq_ignore_ascii_case("playmode"));
    let kind = if play { "playmode" } else { "unity" };
    Class::Heavy { kind: kind.to_owned(), project: option(args, "-projectPath").map(str::to_owned), joins: false }
}

fn xcodebuild(args: &[&str]) -> Class {
    const ASKS: &[&str] = &[
        "-version",
        "-list",
        "-showsdks",
        "-showBuildSettings",
        "-showdestinations",
        "-showTestPlans",
        "-license",
        "-checkFirstLaunchStatus",
        "-checkForNewerComponents",
        "-showComponent",
        "-downloadPlatform",
        "-downloadAllPlatforms",
        "-downloadComponent",
        "-runFirstLaunch",
        "-resolvePackageDependencies",
        "-help",
        "-usage",
    ];
    if has(args, ASKS) { Class::LIGHT } else { Class::heavy("xcode") }
}

fn dotnet(args: &[&str]) -> Class {
    match args.first() {
        Some(&("build" | "test" | "run" | "publish" | "pack" | "msbuild" | "vstest" | "watch")) => {
            Class::heavy("dotnet")
        }
        _ => Class::LIGHT,
    }
}

/// The subcommand of cargo and the word after it.
fn cargo_words<'a>(args: &[&'a str]) -> (Option<&'a str>, Option<&'a str>) {
    let mut words = args.iter().copied().skip_while(|arg| arg.starts_with('+'));
    let verb = loop {
        match words.next() {
            Some("--manifest-path" | "--config" | "--color" | "-C" | "-Z") => {
                words.next();
            }
            Some(arg) if arg.starts_with('-') => {}
            other => break other,
        }
    };
    (verb, words.next())
}

/// Whether the tool starts a program that somebody wrote, such as the one of the project. What that one does is not
/// known, and it can do harm when it happens twice.
pub fn runs_their_program(tool: &str, args: &[&str]) -> bool {
    match file_name(tool) {
        "cargo" => matches!(cargo_words(args).0, Some("run" | "r")),
        "dotnet" => matches!(args.first(), Some(&("run" | "watch"))),
        "swift" => args.first() == Some(&"run"),
        _ => false,
    }
}

fn cargo(args: &[&str]) -> Class {
    const HEAVY: &[&str] = &[
        "build", "b", "test", "t", "run", "r", "check", "c", "clippy", "bench", "doc", "d", "install", "nextest",
        "rustc", "rustdoc", "fix", "package", "publish", "miri", "llvm-cov",
    ];
    let (verb, next) = cargo_words(args);
    let only_tells = match verb {
        Some("install" | "package") => has(args, &["--list", "-l"]),
        Some("llvm-cov") => matches!(next, Some("show-env" | "clean")),
        _ => false,
    };
    if verb.is_some_and(|verb| HEAVY.contains(&verb)) && !only_tells { Class::heavy("cargo") } else { Class::LIGHT }
}

fn claude(args: &[&str]) -> Class {
    const ASKS: &[&str] = &[
        "auth",
        "mcp",
        "config",
        "doctor",
        "update",
        "upgrade",
        "install",
        "plugin",
        "plugins",
        "setup-token",
        "agents",
        "stop",
        "kill",
        "rm",
        "logs",
        "auto-mode",
        "purge",
        "accept-program",
        "import",
        "gateway",
        "ultrareview",
        "daemon",
        "--version",
        "-v",
        "--help",
        "-h",
    ];
    if args.first().is_some_and(|arg| ASKS.contains(arg)) { Class::LIGHT } else { Class::Agent }
}

fn codex(args: &[&str]) -> Class {
    const ASKS: &[&str] = &[
        "login",
        "logout",
        "mcp",
        "completion",
        "features",
        "doctor",
        "update",
        "apply",
        "a",
        "sandbox",
        "debug",
        "execpolicy",
        "--version",
        "-V",
        "--help",
        "-h",
    ];
    if args.first().is_some_and(|arg| ASKS.contains(arg)) { Class::LIGHT } else { Class::Agent }
}

/// The programs worth putting a shim in front of.
pub const SHIMS: &[&str] = &["unity", "blender", "xcodebuild", "dotnet", "cargo", "swift"];
/// The agents worth putting a gatekeeper in front of.
pub const AGENTS: &[&str] = &["claude", "codex"];

/// The name in our lists that this one leads to. The disk of a Mac finds `blender` also when asked for `Blender`.
pub fn listed(name: &str) -> Option<&'static str> {
    SHIMS.iter().chain(AGENTS).copied().find(|known| known.eq_ignore_ascii_case(name))
}

/// A process worth watching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sighting {
    pub kind: String,
    /// The project it has open, when its arguments say so.
    pub project: Option<String>,
    /// A person's own window rather than unattended work.
    pub window: bool,
}

/// Whether the arguments of a process with this executable are worth reading. Reading them costs a system call.
pub fn worth_reading(exe: &str) -> bool {
    matches!(
        file_name(exe),
        "Unity"
            | "Blender"
            | "blender"
            | "xcodebuild"
            | "dotnet"
            | "cargo"
            | "claude"
            | "claude.exe"
            | "codex"
            | "node"
            | "bun"
            | "swift-package"
    ) || exe.contains("/claude/versions/")
}

/// Recognises heavy work and agents that are already running, by the executable and the whole line that started it. The
/// first word is the name it was called by, which can be another one than the file has.
pub fn process(exe: &str, line: &[&str]) -> Option<Sighting> {
    let (called, args) = line.split_first()?;
    let found = |kind: &str| Some(Sighting { kind: kind.to_owned(), project: None, window: false });
    match file_name(exe) {
        "Unity" if exe.contains(".app/") || exe.contains("/Editor/") => {
            let kind = match editor(args) {
                Class::Heavy { kind, .. } => kind,
                _ => "unity".to_owned(),
            };
            let project = option(args, "-projectPath").map(str::to_owned);
            Some(Sighting { kind, project, window: !has(args, &["-batchmode"]) })
        }
        "Blender" | "blender" => Some(Sighting { kind: "blender".to_owned(), project: None, window: has_window(args) }),
        "xcodebuild" if xcodebuild(args) != Class::LIGHT => found("xcode"),
        "dotnet" if dotnet(args) != Class::LIGHT => found("dotnet"),
        "cargo" if cargo(args) != Class::LIGHT => found("cargo"),
        // One file with a name for each tool.
        "swift-package" if matches!(file_name(called), "swift-build" | "swift-test" | "swift-run") => found("swift"),
        // The npm package gives it this name on every system.
        "claude" | "claude.exe" if claude(args) == Class::Agent => found(AGENT),
        "codex" if codex(args) == Class::Agent => found(AGENT),
        "node" | "bun" => {
            let script = args.iter().find(|arg| !arg.starts_with('-'))?;
            let agent =
                script.contains("/claude-code/") || script.ends_with("/bin/claude") || script.ends_with("/codex.js");
            if agent { found(AGENT) } else { None }
        }
        _ if exe.contains("/claude/versions/") && claude(args) == Class::Agent => found(AGENT),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kinds::KindSettings;

    fn judge(line: &str) -> Class {
        let words: Vec<&str> = line.split_whitespace().collect();
        command(&Kinds::default(), words[0], &words[1..])
    }

    fn kind(line: &str) -> Option<String> {
        match judge(line) {
            Class::Heavy { kind, .. } => Some(kind),
            _ => None,
        }
    }

    #[test]
    fn what_a_project_runs_is_told_from_its_builds_and_tests() {
        let theirs =
            ["cargo run", "cargo +nightly --color always r --release", "dotnet run", "dotnet watch", "swift run x"];
        let ours = ["cargo test run", "cargo build", "dotnet test", "swift build", "unity run", "make run"];
        let is_theirs = |line: &str| {
            let words: Vec<&str> = line.split(' ').collect();
            runs_their_program(words[0], &words[1..])
        };
        for line in theirs {
            assert!(is_theirs(line), "{line}");
        }
        for line in ours {
            assert!(!is_theirs(line), "{line}");
        }
    }

    #[test]
    fn heavy_commands_are_recognised() {
        for (line, expected) in [
            ("unity test . --mode PlayMode", "playmode"),
            ("unity test . --mode=playmode", "playmode"),
            ("unity test /games/one --mode EditMode", "unity"),
            ("unity build . --target iOS", "unity"),
            ("unity open . --batchmode --until-ready", "unity"),
            ("unity projects open . --batchmode", "unity"),
            ("unity run . -- -executeMethod Build.All", "unity"),
            ("/Apps/Unity.app/Contents/MacOS/Unity -batchmode -projectPath /games/one", "unity"),
            ("/Applications/Blender.app/Contents/MacOS/Blender -b hut.blend -a", "blender"),
            ("xcodebuild build -scheme Game", "xcode"),
            ("dotnet test", "dotnet"),
            ("~/.cargo/bin/cargo test --workspace", "cargo"),
            ("cargo +nightly --quiet clippy", "cargo"),
            ("cargo --config net.offline=true b", "cargo"),
            ("swift build", "swift"),
            ("unity watch test /games/one", "unity"),
            ("unity assets import art.unitypackage --project-path /games/one", "unity"),
            ("unity projects upgrade /games/one --to 6000.1.2f1", "unity"),
            // The help of another program, or of nobody.
            ("blender -b hut.blend -P render.py -- -h 1080 -w 1920", "blender"),
            ("blender -b hut.blend -P render.py -H 1", "blender"),
            ("cargo run -- --help", "cargo"),
            ("cargo test -- --version", "cargo"),
            ("dotnet run -- -h", "dotnet"),
            ("swift run tool --help", "swift"),
            // Here it is the version to install, or a word for the method that builds.
            ("cargo install cargo-nextest --version 0.9.100", "cargo"),
            ("cargo +nightly install --version 0.9.100 cargo-nextest --locked", "cargo"),
            ("Unity -batchmode -quit -projectPath . -executeMethod Build.All --version 1.2.3", "unity"),
            ("cargo package", "cargo"),
            ("cargo llvm-cov --html", "cargo"),
        ] {
            assert_eq!(kind(line).as_deref(), Some(expected), "{line}");
        }
    }

    #[test]
    fn light_commands_never_wait() {
        for line in [
            "unity --version",
            "unity close /games/one",
            "unity open /games/one",
            "unity build . --list-targets",
            "unity build run .",
            "unity",
            "Unity -projectPath /games/one",
            "blender hut.blend",
            "xcodebuild -version",
            "dotnet --info",
            "cargo fmt",
            "cargo --version",
            "cargo",
            "ls -la",
            "claude --version",
            "claude auth status",
            "codex login",
            "cargo run --help",
            "cargo install --list",
            "dotnet test -h",
            "swift run --help",
            "swift build --show-bin-path",
            "xcodebuild -checkForNewerComponents",
            "unity test . -h",
            "unity assets inspect art.unitypackage",
            "unity projects list",
            "cargo install --help",
            "cargo nextest --version",
            "cargo package --list",
            "cargo package -l",
            "cargo llvm-cov show-env --sh",
            "cargo llvm-cov clean --workspace",
            "dotnet msbuild -version",
            "dotnet msbuild /version",
            "dotnet build --version",
            "dotnet build -?",
            "dotnet build /?",
            "swift build --version",
            "blender -b --version",
            "blender hut.blend -- -b",
            "claude stop 1a2b",
            "claude kill 1a2b",
            "claude rm 1a2b",
            "claude logs 1a2b",
            "claude auto-mode defaults",
            "claude purge",
            "claude accept-program",
            "claude import",
        ] {
            assert_eq!(judge(line), Class::LIGHT, "{line}");
        }
    }

    #[test]
    fn talking_to_an_open_editor_is_light_but_noted() {
        for (line, project) in [
            ("unity command script run --project-path /games/one", Some("/games/one")),
            ("unity cmd script run --project-path /games/one", Some("/games/one")),
            ("unity recompile /games/one", Some("/games/one")),
            ("unity recompile --strict --project-path /games/one", Some("/games/one")),
            ("unity projects audit --project-path /games/one", Some("/games/one")),
            ("unity job wait 12", None),
            ("unity status", None),
        ] {
            assert_eq!(judge(line), Class::Uses { project: project.map(str::to_owned) }, "{line}");
        }
    }

    #[test]
    fn some_work_goes_through_the_editor_that_is_open() {
        for (line, expected) in [
            ("unity build /games/one --target iOS", true),
            ("unity build /games/one --profile Phone", false),
            ("unity run /games/one --command greet -- --name Ada", true),
            ("unity run /games/one -- -executeMethod Build.All", false),
            ("unity test /games/one", false),
        ] {
            assert!(matches!(judge(line), Class::Heavy { joins, .. } if joins == expected), "{line}");
        }
    }

    #[test]
    fn capital_letters_make_no_difference() {
        for (line, expected) in [
            ("Blender -b hut.blend -a", "blender"),
            ("CARGO test", "cargo"),
            ("/usr/bin/Swift build", "swift"),
            ("Unity test /games/one", "unity"),
            ("Unity -batchmode -projectPath /games/one -testPlatform PlayMode", "playmode"),
        ] {
            assert_eq!(kind(line).as_deref(), Some(expected), "{line}");
        }
        assert_eq!(judge("Unity -projectPath build"), Class::LIGHT, "a window of the Editor");
        assert_eq!(judge("Claude"), Class::Agent);
        assert_eq!((listed("XcodeBuild"), listed("blender2"), listed("/a/cargo")), (Some("xcodebuild"), None, None));
        assert_eq!((spelled("/a/Blender", &[]), spelled("tools/Bake", &[])), ("blender", "Bake"));
    }

    #[test]
    fn opening_an_agent_is_seen() {
        for line in
            ["claude", "claude -p hello", "claude attach 1a2b", "codex", "codex app-server", "/opt/bin/codex exec fix"]
        {
            assert_eq!(judge(line), Class::Agent, "{line}");
        }
    }

    #[test]
    fn the_project_is_the_folder_and_not_the_value_of_an_option() {
        let project = |line: &str| match judge(line) {
            Class::Heavy { project, .. } => project,
            other => panic!("{line}: {other:?}"),
        };
        assert_eq!(project("unity test --mode PlayMode --timeout 600 /games/one").as_deref(), Some("/games/one"));
        assert_eq!(project("unity test --mode PlayMode").as_deref(), None);
        assert_eq!(project("unity test -o out.xml /games/one").as_deref(), Some("/games/one"));
        assert_eq!(project("unity watch test /games/one").as_deref(), Some("/games/one"));
        assert_eq!(project("unity assets export Assets/Art -o art.unitypackage").as_deref(), None);
        assert_eq!(project("unity run --project-path /games/two -- -x /not/this").as_deref(), Some("/games/two"));
    }

    #[test]
    fn a_project_can_declare_its_own_commands() {
        let mut kinds = Kinds::default();
        let commands = vec!["./phone".to_owned(), "python3 tools/bake.py".to_owned()];
        kinds.apply("iphone", &KindSettings { commands: Some(commands), ..Default::default() });
        let heavy = Class::heavy("iphone");
        assert_eq!(command(&kinds, "./phone", &["--build"]), heavy);
        assert_eq!(command(&kinds, "/games/one/phone", &[]), heavy);
        assert_eq!(command(&kinds, "python3", &["/games/one/tools/bake.py", "hut"]), heavy);
        assert_eq!(command(&kinds, "python3", &["tools/other.py"]), Class::LIGHT);
        assert_eq!(command(&kinds, "python3", &[]), Class::LIGHT);
        assert_eq!(command(&kinds, "./headphone", &[]), Class::LIGHT);
    }

    #[test]
    fn the_settings_say_which_kinds_are_light() {
        let mut kinds = Kinds::default();
        let light = KindSettings { heavy: Some(false), ..Default::default() };
        kinds.apply("dotnet", &light);
        kinds.apply("bake", &KindSettings { commands: Some(vec!["tools/bake".to_owned()]), ..light });
        let of = |kind: &str| Class::Light { kind: Some(kind.to_owned()) };
        assert_eq!(command(&kinds, "dotnet", &["test"]), of("dotnet"));
        assert_eq!(command(&kinds, "tools/bake", &["hut"]), of("bake"));
        assert_eq!(command(&kinds, "dotnet", &["--info"]), Class::LIGHT);
        assert_eq!(command(&kinds, "cargo", &["test"]), Class::heavy("cargo"));
    }

    #[test]
    fn running_processes_are_recognised() {
        let editor = "/Applications/Unity/Hub/Editor/6000.1.2f1/Unity.app/Contents/MacOS/Unity";
        let see = |exe: &str, line: &str| {
            assert!(worth_reading(exe), "{exe}");
            process(exe, &line.split(' ').collect::<Vec<_>>())
        };
        let kind = |exe: &str, line: &str| see(exe, line).map(|seen| seen.kind);
        let seen = see(editor, "Unity -projectpath /games/one").unwrap();
        assert_eq!((seen.kind.as_str(), seen.project.as_deref(), seen.window), ("unity", Some("/games/one"), true));
        let batch = see(editor, "Unity -batchmode -testPlatform PlayMode -projectPath /games/one").unwrap();
        assert_eq!((batch.kind.as_str(), batch.window), ("playmode", false));
        let modules = "/lib/node_modules/@anthropic-ai/claude-code";
        for (exe, line) in [
            ("/home/me/.local/share/claude/versions/2.1.9", "claude -p"),
            (&format!("{modules}/bin/claude.exe"), "claude"),
            ("/usr/bin/node", &format!("node {modules}/cli.js")),
        ] {
            assert_eq!(kind(exe, line).as_deref(), Some(AGENT), "{exe}");
        }
        assert_eq!(kind("/usr/bin/node", "node server.js"), None);
        assert_eq!(kind("/usr/bin/node", "node"), None);
        assert_eq!(kind("/usr/bin/dotnet", "dotnet test").as_deref(), Some("dotnet"));
        assert_eq!(kind("/x/usr/bin/swift-package", "/x/usr/bin/swift-build -c release").as_deref(), Some("swift"));
        assert_eq!(kind("/x/usr/bin/swift-package", "swift-package resolve"), None);
        assert_eq!(process("/usr/bin/dotnet", &[]), None);
        for exe in ["/Applications/Unity Hub.app/Contents/MacOS/Unity Hub", "/bin/zsh"] {
            assert!(!worth_reading(exe) && process(exe, &["x"]).is_none(), "{exe}");
        }
    }
}
