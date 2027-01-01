//! The logins of the owner, one folder for each. The official programs sign in and keep them; nothing here reads one.

use std::env;
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use powercrew_core::crew::account::Window;
use powercrew_core::crew::{Brand, Moment};
use serde_json::{Value, json};

use crate::paths::{Home, user_home, write_atomically};
use crate::{run, settings};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    pub brand: Brand,
    /// `None`: the one that the program uses by itself. It is always written the same way, because macOS ties the login to
    /// the text of the path.
    pub folder: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    Windows(Vec<Window>),
    SignedOut,
    /// It could not be read. The reason can hold private text and stays here.
    Unknown,
}

/// Without network, Claude takes 18 seconds to say so.
const LONGEST_READING: Duration = Duration::from_secs(30);
/// How long a program has to leave by itself after it answered.
const GOODBYE: Duration = Duration::from_secs(3);

/// Makes the folder of one more account, with the settings that its rounds need. For a name that is there already, it
/// writes the settings again and leaves the login.
pub fn prepare(home: &Home, brand: Brand, name: &str) -> Result<Login> {
    // The name becomes part of a path.
    if !matches!(name.len(), 1..=30) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!(settings::language(home).pick(
            "the name of an account has up to 30 letters without accents, digits and `-`",
            "o nome de uma conta tem até 30 letras sem acento, números e `-`",
        ));
    }
    let folder = home.accounts().join(format!("{}-{name}", word(brand)));
    home.create()?;
    DirBuilder::new().recursive(true).mode(0o700).create(&folder)?;
    // All else that a round needs is in its command, because the login of the program itself has no folder of ours.
    let (file, text) = match brand {
        // With a folder of its own, Claude does not read the rules of the owner by itself.
        Brand::Claude => ("CLAUDE.md", "@~/.claude/CLAUDE.md\n"),
        // The Keychain would ask for a password where nobody sees it.
        Brand::Codex => ("config.toml", "cli_auth_credentials_store = \"file\"\n"),
    };
    write_atomically(&folder.join(file), text)?;
    Ok(Login { brand, folder: Some(folder) })
}

/// The official program, ready to sign in at this terminal.
pub fn sign_in(login: &Login) -> Command {
    let mut command = Command::new(word(login.brand));
    command.args(match login.brand {
        Brand::Claude => ["auth", "login"].as_slice(),
        Brand::Codex => &["login"],
    });
    command.env_clear().envs(environment(login)).envs(env::var_os("TERM").map(|term| ("TERM", term)));
    command
}

/// Asks how full the plan is, without using a model. One at a time for each login, and never while a round of it starts.
pub fn read(home: &Home, login: &Login) -> Reading {
    let ask = || {
        let file = lock(home, login)?;
        let start = Instant::now();
        while file.try_lock().is_err() {
            ensure!(start.elapsed() < LONGEST_READING, "a round of it starts");
            thread::sleep(Duration::from_millis(50));
        }
        match login.brand {
            Brand::Claude => read_claude(home, login),
            Brand::Codex => read_codex(home, login),
        }
    };
    ask().unwrap_or(Reading::Unknown)
}

/// Whoever reads the plan of this login holds it alone, and the rounds that start with it hold it together. Two programs
/// that renew the same login at once can lose it.
pub fn lock(home: &Home, login: &Login) -> Result<File> {
    fs::create_dir_all(home.accounts())?;
    let name = login.folder.as_ref().and_then(|folder| folder.file_name()).map(|name| name.to_string_lossy());
    let name = name.unwrap_or_else(|| format!("{}-", word(login.brand)).into());
    Ok(File::options().create(true).append(true).open(home.accounts().join(format!("{name}.lock")))?)
}

/// All that the program gets to know. A key in the environment of the service would win over the plan and be billed, so
/// this is made from nothing.
pub fn environment(login: &Login) -> Vec<(String, OsString)> {
    let usual = ["HOME", "PATH", "TMPDIR", "LANG", "USER", "SHELL"];
    let mut all: Vec<(String, OsString)> =
        usual.iter().filter_map(|name| Some(((*name).to_owned(), env::var_os(name)?))).collect();
    let (folder, rest) = match login.brand {
        Brand::Claude => (
            "CLAUDE_CONFIG_DIR",
            [
                ("DISABLE_UPDATES", "1"),
                // They would be lost at the end of the round.
                ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
                // It belongs to the account, and a request moves between accounts.
                ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
                ("CLAUDE_CODE_STARTUP_FAILURE_RESULTS", "1"),
                // Longer, and the round would look silent.
                ("BASH_MAX_TIMEOUT_MS", "600000"),
            ]
            .as_slice(),
        ),
        Brand::Codex => ("CODEX_HOME", [].as_slice()),
    };
    all.extend(rest.iter().map(|(name, value)| ((*name).to_owned(), value.into())));
    all.extend(login.folder.as_ref().map(|path| (folder.to_owned(), path.into())));
    all
}

/// Where the program keeps the conversations of this login.
pub fn conversations(login: &Login) -> Result<PathBuf> {
    let (usual, inside) = match login.brand {
        Brand::Claude => (".claude", "projects"),
        Brand::Codex => (".codex", "sessions"),
    };
    let folder = login.folder.clone().map_or_else(|| user_home().map(|user| user.join(usual)), Ok)?;
    Ok(folder.join(inside))
}

#[cfg(not(test))]
pub fn program(home: &Home, brand: Brand) -> Result<PathBuf> {
    let name = word(brand);
    crate::shim::real_program(home, name).with_context(|| {
        let lang = settings::language(home);
        format!("{name}: {}", lang.pick("this program is not installed", "este programa não está instalado"))
    })
}

/// A test never starts the real one, which may be installed.
#[cfg(test)]
pub fn program(home: &Home, brand: Brand) -> Result<PathBuf> {
    Some(home.folder().join("bin").join(word(brand))).filter(|path| path.exists()).context("no stand-in")
}

fn word(brand: Brand) -> &'static str {
    match brand {
        Brand::Claude => "claude",
        Brand::Codex => "codex",
    }
}

fn read_claude(home: &Home, login: &Login) -> Result<Reading> {
    let mut command = quiet(home, login)?;
    command.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"]);
    command.args(["--tools", "", "--strict-mcp-config", "--no-session-persistence", "--setting-sources", ""]);
    command.args(["--settings", r#"{"disableAllHooks":true}"#]);
    let request = json!({ "subtype": "get_usage", "skip_behaviors": true });
    let question = json!({ "type": "control_request", "request_id": "usage", "request": request });
    let answer = ask(command, &[question], |line| line["type"] == "control_response");
    let windows = answer.map(|answer| claude_windows(&answer["response"]["response"]["rate_limits"]));
    if let Some(windows) = windows.filter(|windows| !windows.is_empty()) {
        return Ok(Reading::Windows(windows));
    }
    let mut command = quiet(home, login)?;
    let mut status = command.args(["auth", "status"]).stdin(Stdio::null()).stdout(Stdio::null()).spawn()?;
    let code = end(&mut status, LONGEST_READING);
    Ok(if code == Some(1) { Reading::SignedOut } else { Reading::Unknown })
}

/// The windows of single models are left out: a full one does not keep the others from working.
fn claude_windows(limits: &Value) -> Vec<Window> {
    let window = |name: &str| {
        let used = limits[name]["utilization"].as_f64()?.round() as u8;
        let until = moment(limits[name]["resets_at"].as_str()?)?;
        Some(Window { name: name.to_owned(), short: name == "five_hour", used, until, full: used >= 100 })
    };
    ["five_hour", "seven_day"].into_iter().filter_map(window).collect()
}

/// Seconds since 1970 of a text such as `2027-01-15T10:40:00.921Z`.
fn moment(text: &str) -> Option<Moment> {
    let (time, zone) = text.split_at_checked(19)?;
    if !zone.ends_with('Z') && !zone.ends_with("+00:00") {
        return None;
    }
    let parts: Vec<Moment> = time.split(['-', 'T', ':']).filter_map(|part| part.parse().ok()).collect();
    let [year, month, day, hour, minute, second] = parts[..] else { return None };
    // The year begins in March, so that the day that is not always there comes last.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 719_469;
    Some(((days * 24 + hour) * 60 + minute) * 60 + second)
}

fn read_codex(home: &Home, login: &Login) -> Result<Reading> {
    let mut command = quiet(home, login)?;
    command.arg("app-server");
    let who = json!({ "name": "powercrew", "version": env!("CARGO_PKG_VERSION") });
    let hello = json!({ "clientInfo": who, "capabilities": { "experimentalApi": true } });
    let lines = [
        json!({ "id": 1, "method": "initialize", "params": hello }),
        json!({ "method": "initialized" }),
        json!({ "id": 2, "method": "account/rateLimits/read", "params": { "excludeResetCreditDetails": true } }),
    ];
    Ok(ask(command, &lines, |line| line["id"] == 2).map_or(Reading::Unknown, |answer| codex_reading(&answer)))
}

fn codex_reading(answer: &Value) -> Reading {
    /// JSON-RPC: the request makes no sense now. Without network it has another number.
    const NO_LOGIN: i64 = -32600;
    if answer["error"]["code"] == NO_LOGIN {
        return Reading::SignedOut;
    }
    let limits = &answer["result"]["rateLimits"];
    let mut windows: Vec<Window> = ["primary", "secondary"]
        .into_iter()
        .filter_map(|name| {
            let window = &limits[name];
            let used = window["usedPercent"].as_f64()?.round() as u8;
            let short = window["windowDurationMins"].as_i64()? <= 24 * 60;
            Some(Window { name: name.to_owned(), short, used, until: window["resetsAt"].as_i64()?, full: used >= 100 })
        })
        .collect();
    // It does not say which one the limit belongs to.
    if limits["rateLimitReachedType"].is_string()
        && let Some(most) = windows.iter_mut().max_by_key(|window| window.used)
    {
        most.full = true;
    }
    if windows.is_empty() { Reading::Unknown } else { Reading::Windows(windows) }
}

fn quiet(home: &Home, login: &Login) -> Result<Command> {
    let mut command = Command::new(program(home, login.brand)?);
    command.env_clear().envs(environment(login)).current_dir(home.folder()).stderr(Stdio::null()).process_group(0);
    Ok(command)
}

/// Says the lines to the program and gives the first answer that is `wanted`. Afterwards the program is gone.
fn ask(mut command: Command, lines: &[Value], wanted: impl Fn(&Value) -> bool) -> Option<Value> {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
    let (mut input, output) = (child.stdin.take()?, child.stdout.take()?);
    let (said, heard) = mpsc::channel();
    thread::spawn(move || {
        let lines = BufReader::new(output).lines().map_while(Result::ok);
        lines.filter_map(|line| serde_json::from_str::<Value>(&line).ok()).try_for_each(|line| said.send(line))
    });
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    let _ = input.write_all(text.as_bytes());
    let start = Instant::now();
    let answer = loop {
        match heard.recv_timeout(LONGEST_READING.saturating_sub(start.elapsed())) {
            Ok(line) if wanted(&line) => break Some(line),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break None,
        }
    };
    drop(input);
    end(&mut child, GOODBYE);
    answer
}

/// Waits for the program to leave, and then ends it and what it started. `None`: it did not leave by itself.
fn end(child: &mut Child, patience: Duration) -> Option<i32> {
    let start = Instant::now();
    while start.elapsed() < patience {
        if let Ok(Some(status)) = child.try_wait() {
            return status.code();
        }
        thread::sleep(Duration::from_millis(20));
    }
    let pid = child.id() as i32;
    if let Some(id) = run::proc_id(pid) {
        powercrew_host::signal_family((pid, id.start), Some(pid), &[], libc::SIGKILL);
    }
    let _ = child.wait();
    None
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    /// Puts a program in the place where `program` looks. Another process writes it, because while this one has the file
    /// open, a test next to this one can be starting a program, and then nobody can run it.
    pub fn put(home: &Home, brand: Brand, script: &str) {
        let path = home.folder().join("bin").join(word(brand));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut write = Command::new("/bin/sh");
        write.args(["-c", "(echo '#!/bin/sh'; cat) > \"$0\" && chmod +x \"$0\""]).arg(path).stdin(Stdio::piped());
        let mut write = write.spawn().unwrap();
        write.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
        assert!(write.wait().unwrap().success());
    }

    pub fn stand_in(brand: Brand) -> &'static str {
        match brand {
            Brand::Claude => include_str!("../../tests/support/claude.sh"),
            Brand::Codex => include_str!("../../tests/support/codex.sh"),
        }
    }

    /// An account with the stand-in of its brand.
    pub fn account(place: &Path, brand: Brand) -> (Home, Login) {
        let home = Home::at(&place.join("h"));
        put(&home, brand, stand_in(brand));
        let login = prepare(&home, brand, "one").unwrap();
        (home, login)
    }

    #[test]
    fn a_new_account_gets_a_closed_folder_and_keeps_its_login() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(&place.path().join("h"));
        for (brand, settings) in [(Brand::Claude, "CLAUDE.md"), (Brand::Codex, "config.toml")] {
            let login = prepare(&home, brand, "work-2").unwrap();
            let folder = login.folder.clone().unwrap();
            assert_eq!(folder, home.accounts().join(format!("{}-work-2", word(brand))));
            assert_eq!(fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
            fs::write(folder.join("login"), "kept").unwrap();
            fs::write(folder.join(settings), "old").unwrap();
            assert_eq!(prepare(&home, brand, "work-2").unwrap(), login);
            assert_eq!(fs::read_to_string(folder.join("login")).unwrap(), "kept");
            assert_ne!(fs::read_to_string(folder.join(settings)).unwrap(), "old");
        }
    }

    #[test]
    fn a_name_that_is_not_a_name_makes_no_account() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(&place.path().join("h"));
        for name in ["", "../one", "a b", "é", &"a".repeat(31)] {
            assert!(prepare(&home, Brand::Claude, name).is_err(), "{name}");
        }
        assert!(!home.folder().exists());
    }

    #[test]
    fn signing_in_is_left_to_the_official_program() {
        let login = Login { brand: Brand::Codex, folder: Some("/accounts/codex-one".into()) };
        let command = sign_in(&login);
        assert_eq!((command.get_program(), command.get_args().count()), ("codex".as_ref(), 1));
        assert!(
            command.get_envs().any(|(name, value)| {
                (name, value) == ("CODEX_HOME".as_ref(), Some("/accounts/codex-one".as_ref()))
            })
        );
    }

    #[test]
    fn both_brands_say_how_full_the_plan_is() {
        let used = |short: u8, long: u8, names: [&str; 2]| {
            let window = |name: &str, short, used, until| Window { name: name.into(), short, used, until, full: false };
            Reading::Windows(vec![
                window(names[0], true, short, 1_800_010_800),
                window(names[1], false, long, 1_800_432_000),
            ])
        };
        for (brand, usage, windows) in [
            (
                Brand::Claude,
                r#"{"five_hour":{"utilization":41.4,"resets_at":"2027-01-15T11:00:00.921Z"},
                    "seven_day":{"utilization":22,"resets_at":"2027-01-20T08:00:00+00:00"},"seven_day_apps":null,
                    "extra_usage":{"is_enabled":false,"utilization":null}}"#,
                used(41, 22, ["five_hour", "seven_day"]),
            ),
            (
                Brand::Codex,
                r#"{"primary":{"usedPercent":42,"windowDurationMins":300,"resetsAt":1800010800},
                    "secondary":{"usedPercent":18,"windowDurationMins":10080,"resetsAt":1800432000},
                    "rateLimitReachedType":null}"#,
                used(42, 18, ["primary", "secondary"]),
            ),
        ] {
            let place = tempfile::tempdir().unwrap();
            let (home, login) = account(place.path(), brand);
            assert_eq!(read(&home, &login), Reading::SignedOut);
            fs::write(home.folder().join("bin").join(format!("{}.usage", word(brand))), usage.replace('\n', " "))
                .unwrap();
            assert_eq!(read(&home, &login), windows);
            put(&home, brand, "echo 'something private' >&2; exit 2");
            assert_eq!(read(&home, &login), Reading::Unknown);
        }
    }

    #[test]
    fn nobody_reads_the_plan_while_a_round_starts() {
        let place = tempfile::tempdir().unwrap();
        let (home, login) = account(place.path(), Brand::Codex);
        let starting = lock(&home, &login).unwrap();
        starting.lock_shared().unwrap();
        let (copy, one) = (home.clone(), login.clone());
        let reading = thread::spawn(move || read(&copy, &one));
        thread::sleep(Duration::from_millis(300));
        assert!(!reading.is_finished());
        lock(&home, &login).unwrap().try_lock_shared().expect("another round can start");
        drop(starting);
        assert_eq!(reading.join().unwrap(), Reading::SignedOut);
    }

    #[test]
    fn a_limit_of_codex_belongs_to_the_window_that_is_the_most_full() {
        let window =
            |used: u8, minutes: u32| json!({ "usedPercent": used, "windowDurationMins": minutes, "resetsAt": 9 });
        let limits =
            json!({ "primary": window(30, 300), "secondary": window(99, 10080), "rateLimitReachedType": "other" });
        let Reading::Windows(windows) = codex_reading(&json!({ "result": { "rateLimits": limits } })) else { panic!() };
        assert_eq!(windows.iter().map(|window| window.full).collect::<Vec<_>>(), [false, true]);
        assert_eq!(codex_reading(&json!({ "error": { "code": -32603, "message": "private" } })), Reading::Unknown);
    }

    #[test]
    fn a_time_is_read_to_the_second() {
        assert_eq!(moment("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(moment("2000-02-29T12:00:01.5Z"), Some(951_825_601));
        assert_eq!(moment("2027-01-15T11:00:00.921+00:00"), Some(1_800_010_800));
        for text in ["", "tomorrow", "2027-01-15T11:00:00-03:00", "2027-01-15 11:00:00"] {
            assert_eq!(moment(text), None, "{text}");
        }
    }
}
