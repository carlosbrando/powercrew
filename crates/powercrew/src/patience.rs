//! Which commands of an agent may wait for as long as it takes, because nobody is looking at them.
//!
//! The hook knows it, and the command that waits is another process, so the hook leaves a mark: an empty file named after
//! the session and a one-way digest of the command. The question that Claude Code asks comes in between, and may be
//! answered hours later. The command takes its mark away, so the next one like it is judged by itself.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use std::{env, fs};

use powercrew_core::classify;
use sha2::{Digest, Sha256};

use crate::paths::Home;

/// The session that started the work, when that work may wait. Its steps may wait too, unless it opens another agent.
const VARIABLE: &str = "POWERCREW_PATIENT";

/// How long a mark waits for its command.
const LONGEST_QUESTION: Duration = Duration::from_secs(24 * 60 * 60);
/// How long the mark of a whole session counts: enough for a script to start.
const MOMENT: Duration = Duration::from_secs(60);

/// Leaves a mark for each of these commands, which are a program and its arguments as they were typed.
pub fn leave<'a>(home: &Home, session: &str, commands: impl IntoIterator<Item = (&'a str, &'a [String])>) {
    for (number, (program, args)) in commands.into_iter().enumerate() {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        // What the shell still has to expand will be something else by then, and only the program is sure.
        let sure =
            if args.iter().any(|arg| arg.contains(['$', '`', '*', '?', '[', '{', '~'])) { &[] } else { &args[..] };
        let digest = digests(session, program, sure).pop().unwrap_or_default();
        put(home, session, &format!("{session}-{digest}-{}-{number}", std::process::id()));
    }
}

/// Leaves a mark for whatever this session starts in the next moment, for when its commands cannot be seen.
pub fn leave_for_session(home: &Home, session: &str) {
    put(home, session, session);
}

fn put(home: &Home, session: &str, name: &str) {
    if !is_plain(session) {
        return;
    }
    let _ = fs::create_dir_all(home.sessions());
    for old in fs::read_dir(home.sessions()).into_iter().flatten().flatten() {
        if !is_younger(&old.path(), LONGEST_QUESTION) {
            let _ = fs::remove_file(old.path());
        }
    }
    // Writing nothing into a file that is already empty does not change its time everywhere.
    let _ = fs::File::create(home.sessions().join(name)).and_then(|mark| mark.set_modified(SystemTime::now()));
}

/// Whether this command of an agent may wait for as long as it takes.
pub fn is_patient(home: &Home, program: &str, args: &[&str]) -> bool {
    let Some(session) = session().filter(|session| is_plain(session)) else { return false };
    env::var(VARIABLE).is_ok_and(|patient| patient == session)
        || take(home, &session, program, args)
        || is_younger(&home.sessions().join(session), MOMENT)
}

/// What the steps of a command that may wait find in their environment.
pub fn for_what_it_starts() -> Option<(&'static str, String)> {
    session().map(|session| (VARIABLE, session))
}

fn session() -> Option<String> {
    env::var("CLAUDE_CODE_SESSION_ID").ok()
}

/// Takes the mark of this command away. Whether there was one.
fn take(home: &Home, session: &str, program: &str, args: &[&str]) -> bool {
    let files = fs::read_dir(home.sessions()).into_iter().flatten().flatten().map(|file| file.path());
    let marks: Vec<PathBuf> = files.filter(|path| is_younger(path, LONGEST_QUESTION)).collect();
    if marks.is_empty() {
        return false;
    }
    digests(session, program, args).iter().rev().any(|digest| {
        let start = format!("{session}-{digest}-");
        let is_ours = |mark: &&PathBuf| mark.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&start));
        marks.iter().filter(is_ours).any(|mark| match fs::remove_file(mark) {
            // Another command was faster. In a sandbox nothing can be removed, and the mark counts all the same.
            Err(error) => error.kind() != ErrorKind::NotFound,
            Ok(()) => true,
        })
    })
}

/// The digests of a command without its arguments, with the last one, with the last two, and so on up to all of them.
/// An alias puts its own options before those that were typed.
fn digests(session: &str, program: &str, args: &[&str]) -> Vec<String> {
    let mut hash = Sha256::new();
    let mut add = |word: &str| {
        hash.update((word.len() as u64).to_le_bytes());
        hash.update(word);
        hash.clone().finalize()[..8].iter().map(|byte| format!("{byte:02x}")).collect()
    };
    let _: String = add(session);
    [classify::spelled(program, args)].into_iter().chain(args.iter().rev().copied()).map(add).collect()
}

fn is_plain(session: &str) -> bool {
    !session.is_empty() && session.chars().all(|letter| letter.is_ascii_alphanumeric() || letter == '-')
}

fn is_younger(mark: &Path, limit: Duration) -> bool {
    let changed = fs::metadata(mark).and_then(|mark| mark.modified());
    changed.is_ok_and(|changed| changed.elapsed().is_ok_and(|age| age < limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    fn leave_line(home: &Home, line: &str) {
        let words = words(line);
        leave(home, "abc", [(words[0].as_str(), &words[1..])]);
    }

    fn takes(home: &Home, session: &str, line: &str) -> bool {
        let words = words(line);
        let args: Vec<&str> = words[1..].iter().map(String::as_str).collect();
        take(home, session, &words[0], &args)
    }

    #[test]
    fn a_mark_is_for_one_command_of_one_session_and_is_used_once() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(place.path());
        leave_line(&home, "cargo build");
        for (session, line) in
            [("other", "cargo build"), ("abc", "cargo test"), ("abc", "cargo build -q"), ("abc", "swift build")]
        {
            assert!(!takes(&home, session, line), "{session} {line}");
        }
        assert!(takes(&home, "abc", "cargo build") && !takes(&home, "abc", "cargo build"));
        assert_eq!(fs::read_dir(home.sessions()).unwrap().count(), 0);
    }

    #[test]
    fn a_command_is_known_after_the_shell_changed_it() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(place.path());
        for (typed, real) in [
            ("cargo build", "cargo --config x=y build"),
            ("~/bin/cargo test", "/home/me/bin/cargo test"),
            ("Blender -b hut.blend", "blender -b hut.blend"),
            ("blender -b ~/hut.blend", "blender -b /home/me/hut.blend"),
            ("cargo test -p $NAME", "cargo test -p hut"),
            ("xcodebuild", "xcodebuild"),
        ] {
            leave_line(&home, typed);
            assert!(takes(&home, "abc", real), "{typed}");
        }
    }

    #[test]
    fn the_same_command_twice_leaves_two_marks() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(place.path());
        let args = words("test");
        leave(&home, "abc", [("cargo", &args[..]), ("cargo", &args[..])]);
        let taken = [(); 3].map(|()| takes(&home, "abc", "cargo test"));
        assert_eq!(taken, [true, true, false]);
    }

    #[test]
    fn what_nobody_used_goes_after_a_day() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(place.path());
        leave_line(&home, "cargo build");
        let mark = fs::read_dir(home.sessions()).unwrap().next().unwrap().unwrap().path();
        let age = |hours: u64| {
            let time = SystemTime::now() - Duration::from_secs(hours * 60 * 60);
            fs::File::open(&mark).unwrap().set_modified(time).unwrap();
        };
        age(25);
        assert!(!takes(&home, "abc", "cargo build"));
        for session in ["", "..", "a/b", "a b", "../shims/cargo"] {
            leave_for_session(&home, session);
            assert!(mark.exists(), "{session:?} is no name for a file");
        }
        age(23);
        leave_for_session(&home, "abc");
        assert!(mark.exists());
        age(25);
        leave_for_session(&home, "abc");
        assert!(!mark.exists());
        assert!(home.stranger().unwrap().is_none());
    }
}
