//! The programs of others: where they are, and what they answer when asked something small.

use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::paths::{launch_agent, user_home};

/// The most output that is kept. No question here has a long answer.
const LONGEST_ANSWER: usize = 1 << 16;
/// How long to wait for the rest of the output of a program that is over. A shell can leave something running in the
/// background that never closes it.
const LAST_WORDS: Duration = Duration::from_millis(300);

/// Where things are on this computer. Tests describe one of their own.
#[derive(Clone, Debug)]
pub struct Places {
    /// The folder of the person who uses it.
    pub user: PathBuf,
    pub launch_agent: PathBuf,
    pub applications: PathBuf,
    /// The programs of the system.
    pub system: Vec<PathBuf>,
    /// Where installers put programs, whether or not the shell looks there.
    pub usual: Vec<PathBuf>,
    pub shell: PathBuf,
    pub bash: PathBuf,
    /// The data folder of the Orchestrator app.
    pub orchestrator: PathBuf,
    /// Exists once Claude Code was opened.
    pub claude: PathBuf,
    /// Exists once Codex was opened.
    pub codex: PathBuf,
}

impl Places {
    pub fn of_this_computer() -> Result<Places> {
        let user = user_home()?;
        let named = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        Ok(Places {
            launch_agent: launch_agent()?,
            applications: "/Applications".into(),
            system: ["/usr/bin", "/usr/sbin", "/bin", "/sbin"].map(PathBuf::from).into(),
            usual: vec![
                user.join(".unity/bin"),
                user.join(".cargo/bin"),
                user.join(".local/bin"),
                user.join(".dotnet"),
                "/opt/homebrew/bin".into(),
                "/usr/local/bin".into(),
                "/usr/local/share/dotnet".into(),
            ],
            shell: named("SHELL").unwrap_or_else(|| "/bin/zsh".into()),
            bash: "/bin/bash".into(),
            orchestrator: named("AO_DATA_DIR").unwrap_or_else(|| user.join(".ao/data")),
            claude: named("CLAUDE_CONFIG_DIR").unwrap_or_else(|| user.clone()).join(".claude.json"),
            codex: named("CODEX_HOME").unwrap_or_else(|| user.join(".codex")),
            user,
        })
    }
}

/// What came of asking a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Said {
        code: Option<i32>,
        text: String,
    },
    /// It did not finish in time and was ended.
    Silent,
    /// It could not be started.
    Broken,
}

impl Answer {
    /// The output of a program that ended well.
    pub fn text(&self) -> Option<&str> {
        match self {
            Answer::Said { code: Some(0), text } => Some(text),
            _ => None,
        }
    }

    /// The first line of a program that ended well, when it is short and made of plain characters. Anything else
    /// could hold something private, or nothing useful.
    pub fn plain_line(&self) -> Option<&str> {
        plain(self.text()?.lines().next()?)
    }
}

pub fn plain(line: &str) -> Option<&str> {
    let line = line.trim();
    let known = |c: char| c.is_ascii_alphanumeric() || " .,()-_".contains(c);
    (!line.is_empty() && line.len() <= 60 && line.chars().all(known)).then_some(line)
}

/// Runs a program with no input and gives it `patience` to finish. Its errors are thrown away: they are where paths
/// and names tend to be.
pub fn ask(command: &mut Command, patience: Duration) -> Answer {
    let deadline = Instant::now() + patience;
    // A group of its own, so that whatever it starts can be ended with it. Not in a project, because some tools look
    // for settings in the current folder.
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).current_dir("/").process_group(0);
    let Ok(mut child) = command.spawn() else { return Answer::Broken };
    let mut output = child.stdout.take().expect("the output is piped");
    let kept = Arc::new(Mutex::new(Vec::new()));
    let (done, over) = mpsc::channel();
    let writer = Arc::clone(&kept);
    std::thread::spawn(move || {
        let mut part = [0; 4096];
        while let Ok(size @ 1..) = output.read(&mut part) {
            let mut kept = writer.lock().expect("nobody panics while holding it");
            let room = LONGEST_ANSWER - kept.len();
            kept.extend_from_slice(&part[..size.min(room)]);
        }
        let _ = done.send(());
    });
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let pid = child.id() as i32;
                if let Some(process) = powercrew_host::process(pid) {
                    powercrew_host::signal_family((pid, process.start), Some(pid), &[], libc::SIGKILL);
                }
                let _ = child.kill();
                let _ = child.wait();
                return Answer::Silent;
            }
        }
    };
    let _ = over.recv_timeout(LAST_WORDS);
    let kept = kept.lock().expect("nobody panics while holding it");
    Answer::Said { code, text: String::from_utf8_lossy(&kept).into_owned() }
}

/// Waits for an answer from this very program, for at most `patience`.
pub fn within<T: Send + 'static>(patience: Duration, question: fn() -> T) -> Option<T> {
    let (answer, answered) = mpsc::channel();
    std::thread::spawn(move || answer.send(question()));
    answered.recv_timeout(patience).ok()
}

pub fn is_program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

pub fn find(name: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    folders.iter().map(|folder| folder.join(name)).find(|path| is_program(path))
}

/// The first thing in a text that looks like a version, such as `26.2`, `3.7.0-rc.1` or `6000.1.2f1`.
pub fn version(text: &str) -> Option<&str> {
    let words = text.split(|c: char| c.is_whitespace() || "/(),\"'[]".contains(c));
    words.map(|word| word.trim_start_matches('v')).find(|word| {
        let mut parts = word.split('.');
        let is_number = |part: Option<&str>| part.is_some_and(|part| part.starts_with(|c: char| c.is_ascii_digit()));
        let known = |c: char| c.is_ascii_alphanumeric() || ".-+_".contains(c);
        word.len() <= 24 && word.chars().all(known) && is_number(parts.next()) && is_number(parts.next())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str, patience: u64) -> Answer {
        ask(Command::new("/bin/sh").args(["-c", script]), Duration::from_millis(patience))
    }

    #[test]
    fn a_program_answers_with_its_output_and_its_code() {
        let said = |code, text: &str| Answer::Said { code: Some(code), text: text.to_owned() };
        assert_eq!(shell("echo hello; echo private >&2", 10_000), said(0, "hello\n"));
        assert_eq!(shell("cat; exit 3", 10_000), said(3, ""), "there is no input to wait for");
        assert_eq!(shell("exit 3", 10_000).text(), None);
        assert_eq!(ask(&mut Command::new("/no/such/program"), Duration::from_secs(1)), Answer::Broken);
    }

    #[test]
    fn a_program_that_hangs_is_ended_with_everything_it_started() {
        let place = tempfile::tempdir().unwrap();
        let note = place.path().join("child");
        let start = Instant::now();
        let script = format!("sleep 60 & echo $! > {}; wait", note.display());
        assert_eq!(shell(&script, 1_000), Answer::Silent);
        assert!(start.elapsed() < Duration::from_secs(20));
        let child: i32 = fs::read_to_string(note).unwrap().trim().parse().unwrap();
        while powercrew_host::process(child).is_some_and(|process| !process.zombie) {
            assert!(start.elapsed() < Duration::from_secs(20), "it is still there");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn something_left_in_the_background_does_not_hold_the_answer() {
        let start = Instant::now();
        assert_eq!(shell("sleep 20 & echo done", 15_000).text(), Some("done\n"));
        assert!(start.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn endless_output_is_cut() {
        let Answer::Said { text, .. } = shell("head -c 300000 /dev/zero | tr '\\0' x", 30_000) else { panic!() };
        assert_eq!(text.len(), LONGEST_ANSWER);
        assert_eq!(shell("yes", 200), Answer::Silent);
    }

    #[test]
    fn versions_are_found_among_other_words() {
        for (text, expected) in [
            ("git version 2.50.1 (Apple Git-155)", Some("2.50.1")),
            ("git-lfs/3.7.0 (GitHub; darwin arm64; go 1.24.4)", Some("3.7.0")),
            ("ffmpeg version 8.0 Copyright (c) 2000-2025", Some("8.0")),
            ("codex-cli 0.90.0", Some("0.90.0")),
            ("Xcode 26.2\nBuild version 17C52", Some("26.2")),
            ("v1.4.0-beta.2", Some("1.4.0-beta.2")),
            ("6000.1.2f1", Some("6000.1.2f1")),
            ("somebody@example.com /Users/somebody/2025", None),
            ("Build 17", None),
            ("", None),
        ] {
            assert_eq!(version(text), expected, "{text}");
        }
    }

    #[test]
    fn only_plain_lines_are_repeated() {
        assert_eq!(plain(" Apple M4 Pro "), Some("Apple M4 Pro"));
        for wrong in ["", "/Users/somebody", "somebody@example.com", "\u{1b}[31mred"] {
            assert_eq!(plain(wrong), None, "{wrong}");
        }
    }
}
