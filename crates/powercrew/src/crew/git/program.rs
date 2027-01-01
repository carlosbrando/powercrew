//! Starts git and `gh`, with a limit of time for everything.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

/// For one command. For large files it is longer: git-lfs gives up by itself when nothing moves any more.
pub const LIMIT: Duration = Duration::from_secs(10 * 60);
pub const LIMIT_OF_LARGE: Duration = Duration::from_secs(2 * 60 * 60);

/// A program that asks nobody anything and hears nothing of the git that may have started us.
pub fn program(name: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(name);
    for (name, _) in std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("GIT_")) {
        command.env_remove(name);
    }
    if cfg!(test) {
        command.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
    }
    for who in ["AUTHOR", "COMMITTER"] {
        command.env(format!("GIT_{who}_NAME"), "Powercrew").env(format!("GIT_{who}_EMAIL"), "powercrew@localhost");
    }
    command.env("LC_ALL", "C").env("GIT_TERMINAL_PROMPT", "0").env("GIT_LFS_SKIP_SMUDGE", "1");
    command
}

pub struct Said {
    pub code: i32,
    pub text: String,
}

/// What a command says when all is well.
pub fn ask(command: &mut Command) -> Result<String> {
    ask_with(command, "", LIMIT)
}

pub fn ask_with(command: &mut Command, input: &str, limit: Duration) -> Result<String> {
    let said = run(command, input, limit)?;
    ensure!(said.code == 0, "{} did not work ({})", name_of(command), said.code);
    Ok(said.text)
}

/// For a command that answers with 0 for yes and 1 for no.
pub fn says_yes(command: &mut Command) -> Result<bool> {
    let said = run(command, "", LIMIT)?;
    ensure!(said.code == 0 || said.code == 1, "{} did not work ({})", name_of(command), said.code);
    Ok(said.code == 0)
}

/// What it says about errors has paths and addresses in it, and is not read.
pub fn run(command: &mut Command, input: &str, limit: Duration) -> Result<Said> {
    let end = Instant::now() + limit;
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().with_context(|| format!("{} did not start", name_of(command)))?;
    let (mut stdin, input) = (child.stdin.take().expect("it is a pipe"), input.to_owned());
    thread::spawn(move || stdin.write_all(input.as_bytes()));
    let (mut stdout, (send, receive)) = (child.stdout.take().expect("it is a pipe"), mpsc::channel());
    thread::spawn(move || {
        let mut said = Vec::new();
        send.send(stdout.read_to_end(&mut said).map(|_| said))
    });
    let said = receive.recv_timeout(limit);
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if Instant::now() < end => thread::sleep(Duration::from_millis(1)),
            None => {
                stop(&mut child)?;
                bail!("{} took too long", name_of(command));
            }
        }
    };
    let said = said.with_context(|| format!("{} left something behind", name_of(command)))??;
    Ok(Said { code: status.code().unwrap_or(-1), text: String::from_utf8_lossy(&said).into_owned() })
}

/// Asked kindly first, because then git takes its locks away and ends the programs that it started.
fn stop(child: &mut Child) -> io::Result<()> {
    // SAFETY: a plain call. Nobody has waited for the child yet, so its number is not that of another process.
    unsafe { libc::kill(child.id().cast_signed(), libc::SIGTERM) };
    thread::sleep(Duration::from_secs(1));
    child.kill()?;
    child.wait().map(drop)
}

/// For an error: the program and its command, without the arguments.
fn name_of(command: &Command) -> String {
    let name = Path::new(command.get_program()).file_name().unwrap_or_default().to_string_lossy();
    let first = command.get_args().next().unwrap_or_default().to_string_lossy();
    format!("`{name} {first}`")
}
