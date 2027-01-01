//! The whole examination, on a computer that exists only in a temporary folder.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::Stdio;

use powercrew_core::governor::Mode;
use powercrew_core::kinds::AGENT;
use powercrew_core::pressure::{Color, Reading};
use powercrew_core::proto::{OutsideView, ToClient};
use powercrew_core::units::GB;
use powercrew_host::{Disk, Memory};

use super::computer::Seen;
use super::*;

const LONG: Duration = Duration::from_secs(120);
/// What must never be shown.
const SECRETS: [&str; 5] = ["zyx42", "example.com", "sk-secret", "Secret Game", "/private-place"];

struct Lab {
    place: tempfile::TempDir,
    home: Home,
    settings: Settings,
    places: Places,
}

impl Lab {
    /// A Mac with nothing installed, with a shell that looks for programs in `tools`.
    fn new() -> Lab {
        let place = tempfile::tempdir().unwrap();
        let at = |name: &str| place.path().join(name);
        let user = at("Users/zyx42");
        for folder in ["Users/zyx42/.powercrew", "system", "tools", "base", "usual", "Applications"] {
            std::fs::create_dir_all(at(folder)).unwrap();
        }
        let printenv = outside::find("printenv", &["/usr/bin".into(), "/bin".into()]).unwrap();
        symlink(printenv, at("base/printenv")).unwrap();
        let path = std::env::join_paths([at("tools"), at("base")]).unwrap();
        let greeting = "echo Hello zyx42@example.com";
        std::fs::write(user.join(".bash_profile"), format!("{greeting}\nexport PATH='{}'\n", path.to_str().unwrap()))
            .unwrap();
        let lab = Lab {
            home: Home::at(&user.join(".powercrew")),
            settings: Settings::default(),
            places: Places {
                launch_agent: at("powercrew.plist"),
                applications: at("Applications"),
                system: vec![at("system")],
                usual: vec![at("usual")],
                shell: at("system/zsh"),
                bash: "/bin/bash".into(),
                orchestrator: user.join(".ao/data"),
                claude: user.join(".claude.json"),
                codex: user.join(".codex"),
                user,
            },
            place,
        };
        // Like the real one, it reads `.zshrc` only when it is interactive.
        lab.program(
            "system/zsh",
            "[ $1 = -ilc ] && set -- -ilc \"[ ! -f ~/.zshrc ] || . ~/.zshrc; $2\"; exec /bin/bash \"$@\"",
        );
        lab
    }

    /// A Mac with everything in its place.
    fn complete() -> Lab {
        let lab = Lab::new();
        lab.file("powercrew.plist", "");
        lab.program("system/sysctl", "echo Mac99,1; echo Apple M9 Pro");
        lab.program("system/sw_vers", "echo 26.2");
        lab.program("system/xcode-select", "echo /Applications/Xcode.app/Contents/Developer");
        lab.program(
            "system/xcodebuild",
            "case $1 in -version) echo Xcode 26.2; echo Build version 17C52;; -license) exit 0;; esac",
        );
        lab.program("system/fdesetup", "echo FileVault is Off.");
        lab.program("system/defaults", "echo 0");
        lab.program("tools/unity", "echo 1.4.0");
        lab.program("tools/dotnet", "echo '10.0.100 [/Users/zyx42/.dotnet/sdk]'");
        lab.program("tools/cargo", "echo 'cargo 1.100.0 (abcdef 2026-01-01)'");
        lab.program("tools/git", "echo git version 2.50.1");
        lab.program("tools/git-lfs", "echo 'git-lfs/3.7.0 (GitHub)'");
        lab.program("tools/ffmpeg", "echo ffmpeg version 8.0 Copyright");
        lab.program(
            "tools/claude",
            "case $1 in --version) echo '2.1.358 (Claude Code)';; auth) echo zyx42@example.com;; esac",
        );
        lab.program("tools/codex", "case $1 in --version) echo codex-cli 0.90.0;; login) echo sk-secret;; esac");
        lab.program("Applications/Blender.app/Contents/MacOS/Blender", "echo Blender 5.1.0; echo build date: today");
        for version in ["6000.1.2f1", "6000.3.0f1"] {
            std::fs::create_dir_all(lab.at(&format!("Applications/Unity/Hub/Editor/{version}/Unity.app"))).unwrap();
        }
        lab.file("Users/zyx42/.claude.json", "{}");
        std::fs::create_dir_all(lab.at("Users/zyx42/.codex")).unwrap();
        lab
    }

    fn at(&self, path: &str) -> PathBuf {
        self.place.path().join(path)
    }

    fn file(&self, path: &str, content: &str) {
        std::fs::create_dir_all(self.at(path).parent().unwrap()).unwrap();
        std::fs::write(self.at(path), content).unwrap();
    }

    /// Written by another process: a program cannot start while any process has it open for writing, and a test
    /// that runs at the same time can inherit this one's open files.
    fn program(&self, path: &str, script: &str) {
        std::fs::create_dir_all(self.at(path).parent().unwrap()).unwrap();
        let mut writer = Command::new("/bin/sh")
            .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
            .arg(self.at(path))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        writer.stdin.take().unwrap().write_all(format!("#!/bin/sh\n{script}\n").as_bytes()).unwrap();
        assert!(writer.wait().unwrap().success());
    }

    /// Links in front of these programs, each with the real one noted down.
    fn connect(&self, names: &[&str]) {
        let shims = self.home.shims();
        std::fs::create_dir_all(&shims).unwrap();
        self.program("powercrew", "exit 1");
        symlink(self.at("powercrew"), shims.join("powercrew")).unwrap();
        let mut programs = String::new();
        for name in names {
            symlink(self.at("powercrew"), shims.join(name)).unwrap();
            programs += &format!("{name} = \"{}\"\n", self.at(&format!("tools/{name}")).display());
        }
        std::fs::write(self.home.programs(), programs).unwrap();
        let profile = self.places.user.join(".bash_profile");
        let text = std::fs::read_to_string(&profile).unwrap();
        std::fs::write(profile, format!("{text}export PATH=\"{}:$PATH\"\n", shims.display())).unwrap();
    }

    /// A service that answers with these pictures, over and over.
    fn serve(&self, pictures: Vec<Picture>) {
        let listener = UnixListener::bind(self.home.socket().unwrap()).unwrap();
        std::thread::spawn(move || {
            for (index, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { return };
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let _ = (lines.next(), lines.next());
                let picture = pictures[index % pictures.len()].clone();
                let answer = serde_json::to_string(&ToClient::Picture(Box::new(picture))).unwrap();
                let _ = writeln!(stream, "{answer}");
            }
        });
    }

    fn exam(&self, lang: Lang) -> Exam<'_> {
        let mut exam = Exam::new(&self.home, &self.settings, lang, self.places.clone());
        exam.looks = &[Duration::ZERO, Duration::ZERO];
        exam.patience = LONG;
        exam.end = Instant::now() + LONG;
        let machine = Machine {
            memory: Some(Memory { ram: 48 * GB, demand: 20 * GB, level: 80, swap: 0 }),
            disk: Some(Disk { free: 300 * GB, total: 1000 * GB }),
            hot: Some(false),
            on_power: Some(true),
            seen: vec![],
        };
        assert!(exam.machine.set(machine).is_ok());
        exam
    }
}

fn picture(demand: u64) -> Picture {
    Picture {
        version: env!("CARGO_PKG_VERSION").into(),
        mode: Mode::Observe,
        up: 7_500_000,
        reading: Reading {
            ram: 48 * GB,
            demand,
            level: 80,
            disk_free: 300 * GB,
            disk_total: 1000 * GB,
            ..Reading::default()
        },
        color: Color::Green,
        swap_growing: false,
        limits: Limits::for_machine(48 * GB, 1000 * GB),
        background: demand,
        committed: 0,
        free: (48 * GB - 48 * GB / 5).saturating_sub(demand),
        on_power: Some(true),
        jobs: vec![],
        outside: vec![],
    }
}

fn healthy() -> Vec<Picture> {
    vec![picture(20 * GB), picture(20 * GB + 1)]
}

fn states(report: &Report) -> BTreeMap<&'static str, State> {
    report.checks.iter().map(|check| (check.id, check.state)).collect()
}

/// Examines in both languages and looks for what must not be there.
fn examine(lab: &Lab) -> Report {
    let english = lab.exam(Lang::En).examine();
    let portuguese = lab.exam(Lang::Pt).examine();
    assert_eq!(states(&english), states(&portuguese), "the language changes only the words");
    assert_eq!(states(&english).len(), english.checks.len(), "each line has an id of its own");
    for (english, portuguese) in english.checks.iter().zip(&portuguese.checks) {
        assert!(!english.said.contains("  ") && !portuguese.said.contains("  "), "{english:?} {portuguese:?}");
        let needs_a_step = matches!(english.state, State::Attention | State::Problem);
        assert_eq!((english.fix.is_some(), portuguese.fix.is_some()), (needs_a_step, needs_a_step), "{english:?}");
    }
    for (report, lang) in [(&english, Lang::En), (&portuguese, Lang::Pt)] {
        let all = report.text(lang) + &serde_json::to_string(report).unwrap();
        for secret in SECRETS.iter().copied().chain([lab.place.path().to_str().unwrap()]) {
            assert!(!all.contains(secret), "{secret} is shown:\n{all}");
        }
    }
    english
}

fn find<'a>(report: &'a Report, id: &str) -> &'a Check {
    report.checks.iter().find(|check| check.id == id).unwrap_or_else(|| panic!("no {id} in {:?}", states(report)))
}

#[test]
fn a_mac_in_order_has_nothing_to_fix() {
    let lab = Lab::complete();
    lab.connect(&["dotnet", "cargo", "claude"]);
    lab.serve(healthy());
    let report = examine(&lab);
    let not_ok: Vec<&Check> = report.checks.iter().filter(|check| check.state != State::Ok).collect();
    assert_eq!(not_ok.iter().map(|check| check.id).collect::<Vec<_>>(), ["agents.orchestrator"], "{not_ok:?}");
    let text = report.text(Lang::En);
    for words in [
        "The service has been running for 2h 05m.",
        "Mac99,1, Apple M9 Pro.",
        "macOS 26.2.",
        "Unity Editor: 6000.1.2f1, 6000.3.0f1.",
        "Blender 5.1.0.",
        "Xcode 26.2.",
        ".NET 10.0.100.",
        "Claude Code: signed in.",
        "Codex: signed in.",
        "A new `zsh` finds them first.",
        "A new `bash` finds them first.",
        "Unity test or build (8.0 GB)",
        "Everything is fine.",
    ] {
        assert!(text.contains(words), "{words} is not in:\n{text}");
    }
}

#[test]
fn an_empty_computer_has_missing_tools_and_one_thing_to_do() {
    let lab = Lab::new();
    let report = examine(&lab);
    let states = states(&report);
    assert_eq!(states["service.installed"], State::Problem);
    assert_eq!(states["service.running"], State::NotChecked, "one cause is one problem");
    assert!(find(&report, "service.installed").fix.as_ref().unwrap().contains("powercrew service install"));
    for id in ["unity", "unity_editors", "blender", "xcode", "dotnet", "cargo", "git", "git_lfs", "ffmpeg", "claude"] {
        assert_eq!(states[format!("tools.{id}").as_str()], State::NotChecked, "{id}");
    }
    assert!(!states.contains_key("accounts.claude"), "there is nothing to say about what is not there");
    assert_eq!(report.count(State::Problem), 1);
    assert!(report.text(Lang::Pt).contains("Problemas: 1."));
}

#[test]
fn the_json_has_the_same_lines() {
    let lab = Lab::complete();
    lab.serve(healthy());
    let report = lab.exam(Lang::Pt).examine();
    let json: serde_json::Value = serde_json::from_str(&serde_json::to_string_pretty(&report).unwrap()).unwrap();
    assert_eq!(json["checks"].as_array().unwrap().len(), report.checks.len());
    assert_eq!(json["checks"][0]["id"], "service.installed");
    assert_eq!(json["checks"][0]["group"], "service");
    assert_eq!(json["checks"][0]["state"], "ok");
    assert!(json["checks"][0]["fix"].is_null());
    assert_eq!(json["fits"]["rows"][0]["kind"], "agent");
}

#[test]
fn tools_that_hang_talk_nonsense_or_fail_do_not_get_in_the_way() {
    let lab = Lab::complete();
    lab.program("tools/ffmpeg", "exec /bin/sleep 600");
    lab.program("tools/cargo", "echo zyx42@example.com in /private-place");
    lab.program("tools/dotnet", "echo sk-secret; exit 7");
    let mut exam = lab.exam(Lang::En);
    assert!(exam.login().is_some());
    let cargo = tools::cargo(&exam).unwrap();
    assert_eq!(
        (cargo.state, cargo.said.as_str()),
        (State::Ok, "Cargo (Rust): found. It does not say which version it is.")
    );
    let dotnet = tools::dotnet(&exam).unwrap();
    assert_eq!((dotnet.state, dotnet.said.as_str()), (State::Attention, ".NET: found, but it does not start."));
    exam.patience = Duration::from_millis(300);
    let start = Instant::now();
    let ffmpeg = tools::ffmpeg(&exam).unwrap();
    assert!(start.elapsed() < Duration::from_secs(60));
    assert_eq!(ffmpeg.state, State::Attention);
    assert!(ffmpeg.said.contains("did not answer") && ffmpeg.fix.unwrap().contains("`ffmpeg -version`"));
}

#[test]
fn late_questions_get_less_time() {
    let lab = Lab::complete();
    lab.program("tools/ffmpeg", "exec /bin/sleep 600");
    let mut exam = lab.exam(Lang::En);
    assert!(exam.login().is_some());
    exam.end = Instant::now() + Duration::from_millis(300);
    let start = Instant::now();
    assert_eq!(tools::ffmpeg(&exam).unwrap().state, State::Attention);
    assert!(start.elapsed() < Duration::from_secs(60));
}

#[test]
fn a_shell_that_does_not_open_is_said_once() {
    let lab = Lab::complete();
    lab.connect(&["dotnet"]);
    lab.program("system/zsh", "echo zyx42; exit 1");
    let report = examine(&lab);
    let states = states(&report);
    assert_eq!(states["tools.shell"], State::Attention);
    assert_eq!(states["shims.shell"], State::NotChecked);
    assert_eq!(states["shims.bash"], State::Ok);
    assert!(!states.contains_key("tools.cargo") && !states.contains_key("accounts.claude"));
    assert_eq!(states["tools.blender"], State::Ok, "it has a place of its own");
}

#[test]
fn what_only_an_interactive_shell_reads_counts() {
    let lab = Lab::complete();
    lab.program("usual/unity", "echo 1.4.0");
    std::fs::remove_file(lab.at("tools/unity")).unwrap();
    let zshrc =
        |folder: &str| lab.file("Users/zyx42/.zshrc", &format!("export PATH=\"{}:$PATH\"\n", lab.at(folder).display()));
    zshrc("usual");
    assert_eq!(tools::unity(&lab.exam(Lang::En)).unwrap().state, State::Ok, "every new window finds it");

    lab.connect(&["cargo"]);
    assert_eq!(shims::shell(&lab.exam(Lang::En)).unwrap().state, State::Ok);
    // An installer writes its line after ours.
    zshrc("tools");
    let check = shims::shell(&lab.exam(Lang::En)).unwrap();
    assert!(check.state == State::Attention && check.said.contains("finds another `cargo` first"), "{check:?}");
    lab.file("Users/zyx42/.zshrc", "exit 3\n");
    assert_eq!(shims::shell(&lab.exam(Lang::En)).unwrap().state, State::Ok, "the rest of the shell still answers");
}

#[test]
fn an_alias_counts_for_where_it_leads() {
    let lab = Lab::complete();
    lab.connect(&["claude"]);
    let with = |alias: &str| {
        lab.file("Users/zyx42/.zshrc", &format!("alias claude='{alias}'\n"));
        shims::shell(&lab.exam(Lang::En)).unwrap()
    };
    assert_eq!(with("claude --continue").state, State::Ok);
    let elsewhere = with("~/.claude/local/claude");
    assert_eq!(elsewhere.state, State::Attention);
    // Connecting again would change nothing.
    assert_eq!(
        elsewhere.fix.unwrap(),
        "Take the line that starts with `alias claude=` out of `~/.zshrc`, and open a new Terminal window."
    );
}

/// Claude Code may send its commands through us without any link, and has a line of its own.
#[test]
fn without_links_only_the_terminal_is_said_to_be_left_out() {
    let lab = Lab::new();
    let said = |lang| shims::connected(&lab.exam(lang)).unwrap().said;
    assert!(said(Lang::En).starts_with("In the Terminal, none yet"));
    assert!(said(Lang::Pt).starts_with("No Terminal, nenhum ainda"));
}

#[test]
fn a_bash_that_finds_nothing_is_not_said_to_find_another() {
    let lab = Lab::complete();
    lab.connect(&["unity", "cargo"]);
    lab.file("Users/zyx42/.zshrc", &std::fs::read_to_string(lab.places.user.join(".bash_profile")).unwrap());
    std::fs::write(lab.places.user.join(".bash_profile"), format!("PATH={}\n", lab.at("base").display())).unwrap();
    let exam = lab.exam(Lang::Pt);
    assert_eq!(shims::shell(&exam).unwrap().state, State::Ok);
    let bash = shims::bash(&exam).unwrap();
    assert_eq!(bash.said, "Um `bash` novo não encontra `unity` e `cargo`.");
    assert!(bash.fix.unwrap().contains("`powercrew connect shell`"));
}

#[test]
fn a_shell_that_is_not_covered_is_said_once_and_without_an_advice() {
    let mut lab = Lab::complete();
    lab.places.shell = lab.at("system/nu");
    lab.program("system/nu", "exit 1");
    for connected in [false, true] {
        if connected {
            lab.connect(&["cargo"]);
        }
        let report = examine(&lab);
        let about: Vec<&Check> = report.checks.iter().filter(|check| check.said.contains("`nu`")).collect();
        assert_eq!(about.iter().map(|check| check.id).collect::<Vec<_>>(), ["shims.shell"], "{about:?}");
        assert_eq!((about[0].state, &about[0].fix), (State::NotChecked, &None));
        assert_eq!(find(&report, "tools.cargo").state, State::Ok, "the tools are asked to the shell of the scripts");
    }
}

#[test]
fn a_terminal_that_does_not_know_our_name_gets_the_full_path() {
    let lab = Lab::complete();
    lab.program("Users/zyx42/.powercrew/bin/powercrew", "exit 1");
    let check = service::command(&lab.exam(Lang::Pt)).unwrap();
    assert_eq!(check.state, State::Attention);
    assert!(check.fix.unwrap().contains("`~/.powercrew/bin/powercrew`"));
    lab.connect(&["cargo"]);
    assert_eq!(service::command(&lab.exam(Lang::Pt)), None);
}

#[test]
fn a_tool_outside_the_path_is_not_there_for_agents() {
    let lab = Lab::new();
    lab.program("usual/unity", "echo 1.4.0");
    let check = tools::unity(&lab.exam(Lang::Pt)).unwrap();
    assert_eq!(check.state, State::Attention);
    assert!(check.said.contains("instalado") && check.fix.unwrap().contains("PATH"));
}

#[test]
fn xcode_is_looked_at_without_waking_the_installer() {
    let look = |lab: &Lab| tools::xcode(&lab.exam(Lang::En)).unwrap();
    let lab = Lab::complete();
    lab.program("system/xcode-select", "exit 2");
    lab.program("system/xcodebuild", "echo woken > \"${0%/*}/woken\"");
    assert_eq!(look(&lab).state, State::NotChecked);
    lab.program("system/xcode-select", "echo /Library/Developer/CommandLineTools");
    assert!(look(&lab).said.contains("only its small command line part"));
    std::fs::create_dir_all(lab.at("Applications/Xcode.app")).unwrap();
    let check = look(&lab);
    assert_eq!(check.state, State::Attention);
    assert!(check.fix.unwrap().contains("xcode-select -s"));
    assert!(!lab.at("system/woken").exists());

    let lab = Lab::complete();
    lab.program("system/xcodebuild", "case $1 in -version) echo Xcode 26.2;; -license) exit 69;; esac");
    let check = look(&lab);
    assert_eq!(check.state, State::Attention);
    assert!(check.fix.unwrap().contains("-license accept"));
}

#[test]
fn the_empty_git_of_macos_is_left_alone() {
    let lab = Lab::new();
    lab.program("system/git", "echo woken > \"${0%/*}/woken\"; echo git version 2.50.1");
    lab.program("system/xcode-select", "exit 2");
    let profile = lab.places.user.join(".bash_profile");
    let text = std::fs::read_to_string(&profile).unwrap();
    std::fs::write(&profile, format!("{text}export PATH=\"$PATH:{}\"\n", lab.at("system").display())).unwrap();
    assert_eq!(tools::git(&lab.exam(Lang::En)).unwrap().state, State::NotChecked);
    assert!(!lab.at("system/woken").exists());
    lab.program("system/xcode-select", "echo /Library/Developer/CommandLineTools");
    assert_eq!(tools::git(&lab.exam(Lang::En)).unwrap().said, "Git 2.50.1.");
}

#[test]
fn a_service_that_does_not_answer_is_a_problem_with_a_next_step() {
    let lab = Lab::new();
    lab.file("powercrew.plist", "");
    let exam = lab.exam(Lang::En);
    let check = service::running(&exam).unwrap();
    assert_eq!(check.state, State::Problem);
    let fix = check.fix.unwrap();
    assert!(fix.contains("powercrew service start") && fix.contains("~/.powercrew/service.log"), "{fix}");
    assert_eq!(service::installed(&exam).unwrap().state, State::Ok);
}

#[test]
fn inside_a_sandbox_the_service_is_not_called_stopped() {
    let lab = Lab::new();
    let exam = lab.exam(Lang::Pt);
    assert!(exam.picture.set(Err(Trouble::Fenced)).is_ok());
    let check = service::running(&exam).unwrap();
    assert_eq!(check.state, State::Attention);
    assert!(check.said.contains("sandbox") && !check.said.contains("não está rodando"));
    assert!(check.fix.unwrap().contains("~/.powercrew/service.sock"));
}

#[test]
fn an_answer_that_makes_no_sense_is_not_repeated() {
    let lab = Lab::new();
    let exam = lab.exam(Lang::En);
    assert!(exam.picture.set(Err(Trouble::Failed("job of Secret Game".into()))).is_ok());
    let check = service::running(&exam).unwrap();
    assert_eq!(check.state, State::Problem);
    assert!(!check.said.contains("Secret Game"));
}

#[test]
fn another_version_and_another_mode_are_noticed() {
    let mut lab = Lab::complete();
    lab.settings.mode = Mode::Queue;
    let mut old = picture(20 * GB);
    old.version = "0.0.9".into();
    lab.serve(vec![old]);
    let exam = lab.exam(Lang::En);
    let version = service::same_version(&exam).unwrap();
    assert_eq!(version.state, State::Attention);
    assert!(version.said.contains("0.0.9") && version.fix.unwrap().contains("service stop"));
    let mode = service::mode(&exam).unwrap();
    assert_eq!(mode.state, State::Attention);
    assert_eq!(mode.fix.unwrap(), "Choose the one you want: `powercrew mode observe` or `powercrew mode queue`.");
}

/// What a Mac says with the service in this mode.
fn in_mode(lab: &Lab, mode: Mode) -> Exam<'_> {
    let exam = lab.exam(Lang::En);
    assert!(exam.picture.set(Ok(Picture { mode, ..picture(20 * GB) })).is_ok());
    exam
}

#[test]
fn the_figures_of_the_room_add_up_even_when_there_is_none() {
    let lab = Lab::new();
    let said = |demand, free| {
        let exam = lab.exam(Lang::En);
        assert!(exam.picture.set(Ok(Picture { free, ..picture(demand) })).is_ok());
        fits::room(&exam).unwrap().said
    };
    assert!(said(28 * GB, 10 * GB + 2 * GB / 5).ends_with("9.6 GB always stay free. 10.4 GB are left for heavy work."));
    assert!(said(28 * GB, 2 * GB).ends_with("With the work that is running, 2.0 GB are free now."));
    assert!(said(44 * GB, 0).ends_with("9.6 GB should stay free. Nothing is left for heavy work."));
}

#[test]
fn a_mistake_in_the_settings_is_no_reason_to_turn_the_protection_off() {
    let mut lab = Lab::new();
    std::fs::write(lab.home.settings(), "mode = \"full\"\ndisk_flor = 1\n").unwrap();
    lab.settings = Settings::starting(&lab.home);
    let exam = in_mode(&lab, Mode::Full);
    let mode = service::mode(&exam).unwrap();
    assert_eq!(mode.state, State::Ok);
    assert!(mode.said.starts_with("Mode `full`: "));
    let file = service::settings_file(&exam).unwrap();
    assert_eq!(file.state, State::Problem);
    assert!(file.said.contains("A service that is running keeps what it had"), "{}", file.said);
    // Without the file, or after a restart, the service would only observe.
    assert!(!file.fix.unwrap().contains("rename"));
    // Each of these starts the service again.
    assert!(service::installed(&exam).unwrap().fix.unwrap().starts_with("First correct the settings file"));
    std::fs::create_dir_all(lab.places.launch_agent.parent().unwrap()).unwrap();
    std::fs::write(&lab.places.launch_agent, "").unwrap();
    for trouble in [Trouble::Slow, Trouble::Away] {
        let exam = lab.exam(Lang::En);
        assert!(exam.picture.set(Err(trouble)).is_ok());
        assert!(service::running(&exam).unwrap().fix.unwrap().starts_with("First correct the settings file"));
    }
}

#[test]
fn every_line_follows_the_mode_of_the_service() {
    let lab = Lab::new();
    let full_disk = Disk { free: 10 * GB, total: 1000 * GB };
    let all = |mode| {
        let mut exam = in_mode(&lab, mode);
        exam.picture.get_mut().unwrap().as_mut().unwrap().color = Color::Yellow;
        exam.machine = OnceLock::from(Machine { disk: Some(full_disk), hot: Some(true), ..exam.machine().clone() });
        [computer::disk(&exam), computer::color(&exam), computer::heat(&exam), restarts::awake(&exam)]
            .map(Option::unwrap)
    };
    for mode in [Mode::Queue, Mode::Full] {
        let [disk, color, heat, awake] = all(mode);
        assert_eq!((disk.state, awake.state), (State::Problem, State::Ok));
        assert!(disk.said.contains("does not start") && color.said.contains("waits") && heat.said.contains("waits"));
    }
    for mode in [Mode::Off, Mode::Observe] {
        let [disk, color, heat, awake] = all(mode);
        assert_eq!(disk.state, State::Attention);
        assert!(disk.said.contains("In the modes `queue` and `full`, heavy work would not start"), "{}", disk.said);
        assert!(!color.said.contains("waits") && !heat.said.contains("waits"), "{} {}", color.said, heat.said);
        assert_eq!(awake.state, if mode == Mode::Off { State::Attention } else { State::Ok });
    }
}

#[test]
fn readings_have_to_move_and_to_match() {
    let judge = |pictures: Vec<Picture>| {
        let lab = Lab::new();
        lab.serve(pictures);
        service::readings(&lab.exam(Lang::En)).unwrap()
    };
    assert_eq!(judge(healthy()).state, State::Ok);
    let stuck = judge(vec![picture(20 * GB)]);
    assert_eq!(stuck.state, State::Problem);
    assert!(stuck.said.contains("have stopped"));
    let far = judge(vec![picture(40 * GB), picture(41 * GB)]);
    assert_eq!(far.state, State::Attention);
    assert!(far.said.contains("40.0 GB") && far.said.contains("20.0 GB"));
    let mut blind = picture(20 * GB);
    blind.reading = Reading::default();
    assert!(judge(vec![blind]).said.contains("cannot read"));
}

#[test]
fn a_mistake_in_the_settings_is_named_without_quoting_the_file() {
    let lab = Lab::new();
    std::fs::write(lab.home.settings(), "Secret Game = [").unwrap();
    let check = service::settings_file(&lab.exam(Lang::En)).unwrap();
    assert_eq!(check.state, State::Problem);
    assert!(check.fix.unwrap().starts_with("Correct `~/.powercrew/config.toml`."));
}

#[test]
fn a_computer_in_trouble_says_what_to_do() {
    let lab = Lab::new();
    let mut exam = lab.exam(Lang::Pt);
    exam.machine = OnceLock::from(Machine {
        memory: Some(Memory { ram: 16 * GB, demand: 20 * GB, level: 20, swap: 6 * GB }),
        disk: Some(Disk { free: 10 * GB, total: 200 * GB }),
        hot: Some(true),
        on_power: Some(false),
        seen: vec![],
    });
    assert_eq!(computer::color(&exam).unwrap().state, State::Attention);
    assert!(computer::color(&exam).unwrap().said.contains("laranja"), "one look is not enough to call it red");
    let disk = computer::disk(&exam).unwrap();
    assert_eq!(disk.state, State::Attention, "nobody holds anything without the service");
    assert!(disk.fix.unwrap().contains("pelo menos 10,0 GB"));
    assert_eq!(computer::heat(&exam).unwrap().state, State::Attention);
    assert_eq!(computer::power(&exam).unwrap().state, State::Attention);
    assert_eq!(fits::consequence(&exam).unwrap().state, State::Attention);

    exam.machine =
        OnceLock::from(Machine { disk: Some(Disk { free: 30 * GB, total: 200 * GB }), ..exam.machine().clone() });
    let disk = computer::disk(&exam).unwrap();
    assert_eq!(disk.state, State::Attention);
    assert!(disk.said.contains("os trabalhos maiores não começariam"), "nobody holds them yet: {}", disk.said);
    assert!(disk.fix.unwrap().contains("pelo menos 5,0 GB"), "the largest kind writes 15 GB and 20 stay free");

    exam.machine = OnceLock::from(Machine::default());
    for check in [computer::memory, computer::disk, computer::heat, computer::power, fits::room] {
        assert_eq!(check(&exam).unwrap().state, State::NotChecked);
    }
    assert_eq!(computer::color(&exam), None);
}

#[test]
fn growing_swap_comes_from_the_service() {
    let lab = Lab::new();
    let mut busy = picture(20 * GB);
    busy.swap_growing = true;
    busy.reading.swap = 3 * GB;
    lab.serve(vec![busy]);
    let check = computer::swap(&lab.exam(Lang::En)).unwrap();
    assert_eq!(check.state, State::Attention);
    assert!(check.said.contains("3.0 GB"));
}

#[test]
fn the_owners_windows_count_the_same_with_and_without_the_service() {
    let open = |kind: &str, window, used| Seen { kind: kind.into(), window, codex: false, used: used * GB };
    let seen = vec![open("unity", true, 6), open("unity", false, 5), open(AGENT, false, 1)];
    let lab = Lab::new();
    let mut exam = lab.exam(Lang::En);
    exam.machine = OnceLock::from(Machine { seen: seen.clone(), ..exam.machine().clone() });
    let away = Fits::of(&exam).unwrap();
    assert_eq!(away.background, 15 * GB, "unattended work ends by itself");
    let mut picture = picture(20 * GB);
    let view = |seen: &Seen| OutsideView { kind: seen.kind.clone(), used: seen.used, window: seen.window };
    picture.outside = seen.iter().map(view).collect();
    let exam = lab.exam(Lang::En);
    assert!(exam.picture.set(Ok(picture)).is_ok());
    assert_eq!(Fits::of(&exam).unwrap(), away);
    assert!(fits::consequence(&exam).unwrap().said.starts_with("With your Unity open, "));
}

#[test]
fn open_agents_are_counted_by_name() {
    let lab = Lab::new();
    let mut exam = lab.exam(Lang::En);
    assert!(agents::open(&exam).unwrap().said.contains("No agent"));
    let agent = |codex| Seen { kind: AGENT.into(), window: false, codex, used: GB };
    let seen = vec![agent(false), agent(true), agent(false)];
    exam.machine = OnceLock::from(Machine { seen, ..exam.machine().clone() });
    let said = agents::open(&exam).unwrap().said;
    assert_eq!(said, "Open now: 2 `claude` and 1 `codex`, using 3.0 GB of memory in all.");
}

#[test]
fn the_copies_of_orchestrator_are_noticed() {
    let lab = Lab::new();
    let look = || agents::orchestrator(&lab.exam(Lang::En)).unwrap();
    assert_eq!(look().state, State::NotChecked);
    std::fs::create_dir_all(&lab.places.orchestrator).unwrap();
    assert_eq!(look().state, State::Ok);
    lab.program("Users/zyx42/.ao/data/harnesses/bin/codex", "exit 0");
    let check = look();
    assert_eq!(check.state, State::Attention);
    assert!(check.said.contains("`codex`") && !check.said.contains("claude"));
}

#[test]
fn accounts_are_asked_with_care() {
    let lab = Lab::complete();
    // It answers by its code, and notes down what it was given.
    let script =
        "echo \"$ANTHROPIC_API_KEY$CLAUDE_CODE_OAUTH_TOKEN|$*\" >> \"$HOME/asked\"; echo zyx42@example.com; exit 1";
    lab.program("tools/claude", script);
    let check = accounts::claude(&lab.exam(Lang::En)).unwrap();
    assert_eq!((check.state, check.said.as_str()), (State::Attention, "Claude Code: not signed in."));
    assert!(check.fix.unwrap().contains("`claude auth login`"));
    assert_eq!(std::fs::read_to_string(lab.places.user.join("asked")).unwrap(), "|auth status\n");

    let profile = lab.places.user.join(".bash_profile");
    let text = std::fs::read_to_string(&profile).unwrap();
    std::fs::write(&profile, text + "export ANTHROPIC_API_KEY=sk-secret\n").unwrap();
    let check = accounts::claude(&lab.exam(Lang::En)).unwrap();
    assert_eq!(
        (check.state, check.said.as_str()),
        (State::Ok, "Claude Code: it uses the key that your shell gives it.")
    );
    assert_eq!(std::fs::read_to_string(lab.places.user.join("asked")).unwrap(), "|auth status\n|auth status\n");

    lab.program("tools/codex", "exit 9");
    assert_eq!(accounts::codex(&lab.exam(Lang::En)).unwrap().state, State::NotChecked);
}

#[test]
fn an_agent_that_was_never_opened_is_not_asked() {
    let lab = Lab::complete();
    lab.program("tools/codex", "echo asked > \"$HOME/asked\"");
    std::fs::remove_dir(&lab.places.codex).unwrap();
    assert_eq!(accounts::codex(&lab.exam(Lang::Pt)).unwrap().state, State::Attention);
    assert!(!lab.places.user.join("asked").exists());
}

#[test]
fn links_that_are_passed_by_or_broken_are_named() {
    let lab = Lab::complete();
    lab.connect(&["dotnet", "cargo", "codex"]);
    // Something added to the shell later puts another folder first.
    let profile = lab.places.user.join(".bash_profile");
    let text = std::fs::read_to_string(&profile).unwrap();
    lab.program("first/cargo", "exit 0");
    std::fs::write(&profile, format!("{text}export PATH=\"{}:$PATH\"\n", lab.at("first").display())).unwrap();
    std::fs::remove_file(lab.at("tools/codex")).unwrap();
    let report = examine(&lab);
    let around = find(&report, "shims.shell");
    assert_eq!(around.state, State::Attention);
    assert!(around.said.contains("`cargo`") && !around.said.contains("`dotnet`"));
    assert!(around.fix.as_ref().unwrap().contains("`powercrew connect shell`"));
    let lost = find(&report, "shims.programs");
    assert_eq!(lost.state, State::Problem);
    assert!(lost.said.contains("`codex`") && lost.fix.as_ref().unwrap().contains("`powercrew connect agents`"));
    assert_eq!(find(&report, "shims.connected").state, State::Ok);

    std::fs::remove_file(lab.at("powercrew")).unwrap();
    let dead = shims::connected(&lab.exam(Lang::Pt)).unwrap();
    assert_eq!(dead.state, State::Problem);
    assert!(dead.said.contains("não levam a lugar nenhum"));
}

#[test]
fn restarts_that_need_a_person_are_pointed_out() {
    let lab = Lab::complete();
    lab.program("system/fdesetup", "echo FileVault is On.");
    lab.program("system/defaults", "echo 1");
    let exam = lab.exam(Lang::Pt);
    assert_eq!(restarts::filevault(&exam).unwrap().state, State::Attention);
    assert!(restarts::updates(&exam).unwrap().fix.unwrap().contains("Atualização de Software"));
    lab.program("system/defaults", "echo does not exist >&2; exit 1");
    assert_eq!(restarts::updates(&exam).unwrap().state, State::NotChecked);
    assert_eq!(restarts::awake(&exam).unwrap().state, State::NotChecked);
}

#[test]
fn a_mac_allowed_to_sleep_is_pointed_out() {
    let mut lab = Lab::new();
    lab.settings.keep_awake = false;
    let check = restarts::awake(&lab.exam(Lang::En)).unwrap();
    assert_eq!(check.state, State::Attention);
    assert_eq!(check.fix.unwrap(), "Write `keep_awake = true` in `~/.powercrew/config.toml`.");
}
