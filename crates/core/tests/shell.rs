//! Runs lines as they were typed and as they were rewritten, and compares what happens.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use powercrew_core::shell;
use proptest::prelude::*;

/// A folder with a `dotnet` that tells how it was called, and a `powercrew` that only runs what it is given.
fn programs() -> &'static Path {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("shell {}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let tell = "#!/bin/sh\ntrap '' PIPE\nprintf '%s:' \"${PWD##*/}\" \"$A\" \"$B\"\nprintf '[%s]' \"$@\"\necho\n\
            case \"$*\" in *fail*) exit 3;; esac\n";
        let pass = "#!/bin/sh\n[ \"$1 $2\" = 'run --' ] || exit 99\nshift 2\nexec \"$@\"\n";
        for (name, text) in [("dotnet", tell), ("powercrew", pass)] {
            let path = folder.join(name);
            fs::write(&path, text).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        folder
    })
}

fn rewritten(line: &str) -> Option<String> {
    let read = shell::read(line).ok()?;
    let heavy = read.commands.iter().filter(|command| command.program.as_deref() == Some("dotnet"));
    let places: Vec<usize> = heavy.map(|command| command.start).collect();
    let text = format!("'{}/powercrew' run -- ", programs().display());
    (!places.is_empty()).then(|| shell::insert(line, &places, &text))
}

/// The output, the exit code and the files left behind.
fn happens(program: &str, line: &str, place: &Path) -> (String, Option<i32>, Vec<(String, String)>) {
    let folder = place.join("here");
    fs::create_dir_all(folder.join("sub")).unwrap();
    let path = format!("{}:/usr/bin:/bin", programs().display());
    let mut command = Command::new(program);
    if program == "zsh" {
        // It would send some output through another process, which may still be at it when the line ends.
        command.args(["-o", "no_multios"]);
    }
    let output = command
        .args(["-c", line])
        .current_dir(&folder)
        .env_clear()
        .envs([("PATH", path.as_str()), ("X", "x  y"), ("HOME", "/nowhere")])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let files = [folder.clone(), folder.join("sub")].into_iter().flat_map(|folder| fs::read_dir(folder).unwrap());
    let mut files: Vec<(String, String)> = files
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| {
            let name = path.strip_prefix(&folder).unwrap().display().to_string();
            (name, fs::read_to_string(path).unwrap())
        })
        .collect();
    files.sort();
    fs::remove_dir_all(place).unwrap();
    // What `time` measured, and `_`, where zsh tells every program which one came before it.
    let said = String::from_utf8_lossy(&output.stdout);
    let said = said
        .lines()
        .filter(|line| !line.starts_with("_=") && !line.contains("% cpu ") && !line.contains("\t0m0."))
        .collect::<Vec<_>>()
        .join("\n");
    (said, output.status.code(), files)
}

fn shells() -> &'static [&'static str] {
    static FOUND: OnceLock<Vec<&'static str>> = OnceLock::new();
    FOUND.get_or_init(|| {
        let runs = |shell: &&str| Command::new(shell).args(["-c", ":"]).status().is_ok_and(|status| status.success());
        ["sh", "bash", "zsh"].into_iter().filter(runs).collect()
    })
}

fn same_meaning(line: &str) {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let Some(changed) = rewritten(line) else { return };
    let place = programs().join(format!("run {}", COUNT.fetch_add(1, Ordering::Relaxed)));
    for shell in shells() {
        let (before, after) = (happens(shell, line, &place), happens(shell, &changed, &place));
        assert_eq!(before, after, "{shell}: {line:?} became {changed:?}");
    }
}

#[test]
fn usual_lines_keep_their_meaning() {
    for line in [
        "dotnet test",
        "cd sub && dotnet test",
        "cd nowhere && dotnet test",
        "dotnet fail; echo $?",
        "dotnet fail || dotnet other && dotnet more",
        "A=1 B=\"$X\" dotnet test \"$A\" $X '$X'",
        "env A=1 dotnet test",
        "export A=2; dotnet test",
        "time dotnet test",
        "nohup dotnet test",
        "command dotnet test",
        "exec dotnet fail; echo never",
        "! dotnet fail",
        "(cd sub; dotnet test) > log; dotnet test",
        "dotnet test > log 2>&1; cat log",
        "> log dotnet test",
        "dotnet a | cat; dotnet fail | cat",
        "dotnet a \\\n  b && \\\n  dotnet c",
        "dotnet a # dotnet b\ndotnet c",
        "dotnet 'a && dotnet b' \"; dotnet c\" \\; dotnet d",
        "'dotnet' a; \"dotnet\" b; \\dotnet c",
        "dotnet \"$(echo a b)\" $(echo a b) `echo c d` $((1 + 2)) ${X:-z} \"${X}\"",
        "dotnet * ~ {a,b} [x]",
        "echo a | dotnet b",
        "out=$(echo a); dotnet \"$out\"",
        "dotnet a & wait",
        "set -e; dotnet fail; echo never",
    ] {
        assert!(rewritten(line).is_some(), "{line} was left alone");
        same_meaning(line);
    }
}

/// Pieces that make sense in many orders, and nonsense in the others.
const PIECES: &[&str] = &[
    "dotnet",
    "dotnet a",
    "dotnet fail",
    "test",
    "'",
    "\"",
    "\\",
    "$X",
    "\"$X\"",
    "$(",
    ")",
    "(",
    "&&",
    "||",
    ";",
    "|",
    "\n",
    " ",
    " ",
    " ",
    " ",
    "#",
    "A=1",
    "B=$X",
    "env",
    "time",
    "command",
    "exec",
    "nohup",
    ">log",
    "2>&1",
    "<log",
    "{",
    "}",
    "!",
    "`",
    "cd sub",
    "echo",
    "${X}",
    "${",
    "$((",
    "))",
    "if",
    "then",
    "fi",
    "'a b'",
    "$'",
    "=",
    "~",
    "*",
    "-c",
];

/// Whether the line can be read, and nothing in it depends on which of two programs is faster.
fn has_an_order(line: &str) -> bool {
    let races =
        |next: shell::Next| next == shell::Next::Background || (next == shell::Next::Pipe && line.contains('>'));
    shell::read(line).is_ok_and(|read| !read.commands.iter().any(|command| races(command.next)))
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 300,
        max_global_rejects: 100_000,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn any_line_that_is_understood_keeps_its_meaning(
        pieces in prop::collection::vec(prop::sample::select(PIECES), 1..12),
    ) {
        let line = pieces.concat();
        prop_assume!(has_an_order(&line));
        same_meaning(&line);
    }

    #[test]
    fn spaced_pieces_keep_their_meaning_too(
        pieces in prop::collection::vec(prop::sample::select(PIECES), 1..10),
    ) {
        let line = pieces.join(" ");
        prop_assume!(has_an_order(&line));
        same_meaning(&line);
    }

    #[test]
    fn no_line_is_too_strange_to_read(line in "\\PC{0,60}") {
        if let Ok(read) = shell::read(&line) {
            let places: Vec<usize> = read.commands.iter().map(|command| command.start).collect();
            prop_assert_eq!(shell::insert(&line, &places, "").len(), line.len());
        }
    }
}
