//! `powercrew`: one program that is the command, the service, the shims and the hook.

mod client;
mod connect;
#[cfg(feature = "crew")]
mod crew;
mod doctor;
mod gate;
mod hook;
mod launchd;
mod paths;
mod patience;
mod run;
mod selftest;
mod service;
mod settings;
mod shim;
mod store;
mod text;
mod uninstall;
mod update;
mod views;

use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{env, fs};

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use powercrew_core::classify;
use powercrew_core::governor::{JobId, Mode};
use powercrew_core::kinds::Priority;
use powercrew_core::units::{self, Unreadable};
use powercrew_core::{COMMAND, Millis};

use crate::paths::{Home, user_home};
use crate::service::PRETEND;
use crate::settings::Settings;
use crate::text::Lang;

/// Runs several coding agents and heavy game tools on one computer without running out of memory.
#[derive(Parser)]
#[command(name = COMMAND, version, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run a command when there is room for it. The exit code is the command's own; 75 means "not now, try again"
    Run(RunArgs),
    /// Show what is running, what waits and how the computer is doing
    Ps {
        #[arg(long)]
        json: bool,
    },
    /// Say why a job waits and what would change that
    Why {
        /// The job number. Without it, every waiting job
        job: Option<JobId>,
    },
    /// Follow the computer live, or sum up the last hours
    Watch {
        /// Sum up instead of following
        #[arg(long)]
        summary: bool,
        /// How many hours to sum up
        #[arg(long, default_value_t = 24, requires = "summary")]
        hours: u32,
        #[arg(long, requires = "summary")]
        json: bool,
    },
    /// End a job started through powercrew
    Stop {
        /// Its number, or the name of a detached one
        job: String,
    },
    /// Wait for a detached job, print the end of its output and exit with its code
    Wait {
        /// The name that `run --detach` printed, or the number while it is there
        name: String,
        /// Give up after this long, with code 75 (`90s`, `10m`)
        #[arg(long = "for", value_parser = duration)]
        patience: Option<Millis>,
    },
    /// Check this computer and say what is missing
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Try the whole thing with tiny processes that pretend to be large. It touches nothing else
    Selftest,
    /// Say or change how much powercrew may do: off, observe, queue or full
    Mode { mode: Option<ModeArg> },
    /// Stop holding anything, at once. The same as `mode off`
    Off,
    /// Put powercrew in front of the commands of the shell, of the agents or of Claude Code
    Connect(ConnectArgs),
    /// Take it out again
    Disconnect(ConnectArgs),
    /// Get the latest version. It goes back by itself if the new one does not start
    Update {
        /// Only say whether there is one
        #[arg(long)]
        check: bool,
        /// Go back to the version before
        #[arg(long, conflicts_with = "check")]
        back: bool,
    },
    /// Remove everything and leave the computer as it was
    Uninstall {
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
    /// The background service
    #[command(subcommand)]
    Service(ServiceCommand),
    /// Answers the hook of an agent
    #[command(hide = true)]
    Hook { agent: String },
    #[cfg(feature = "crew")]
    #[command(flatten)]
    Crew(crew::commands::Command),
}

#[derive(clap::Args)]
struct RunArgs {
    /// What kind of work it is. Without it, the command tells
    #[arg(long, short)]
    kind: Option<String>,
    /// Who is waiting for it: owner, preview, delivery, request, night or idle
    #[arg(long, short, default_value = "request", value_parser = priority)]
    priority: Priority,
    /// The memory it may reach (`8GB`), instead of what was learned
    #[arg(long, short, value_parser = size)]
    memory: Option<u64>,
    /// How long to wait in line before giving up with code 75 (`90s`, `10m`, `forever`)
    #[arg(long, short, value_parser = patience)]
    wait: Option<Millis>,
    /// Come back at once and leave it running. Prints a name for `powercrew wait`
    #[arg(long, short)]
    detach: bool,
    /// Say nothing about waiting
    #[arg(long, short)]
    quiet: bool,
    /// The name under which a detached job writes its result
    #[arg(long, hide = true)]
    record: Option<String>,
    /// It works in the Editor that has the project open, when there is one
    #[arg(long, hide = true)]
    joins: bool,
    #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
    command: Vec<OsString>,
}

#[derive(clap::Args)]
struct ConnectArgs {
    what: What,
    /// A Claude Code settings folder, for `claude`. Can be repeated. Without it, the usual one
    #[arg(long = "folder")]
    folders: Vec<PathBuf>,
}

/// What to connect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum What {
    /// Unity, Blender, Xcode, .NET, Cargo and Swift, when typed in a shell or by an agent
    Shell,
    /// `claude` and `codex`: refused at once when the computer is short of memory
    Agents,
    /// The Claude Code hook that lets heavy commands wait in the background. Turns on `shell` too
    Claude,
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
    Off,
    Observe,
    Queue,
    Full,
}

#[derive(Subcommand)]
enum ServiceCommand {
    /// Run it here, in the foreground
    Run,
    /// Have the computer start it now and at every login
    Install,
    Start,
    Stop,
    /// Say whether it is running
    Status,
}

/// The language for what is wrong with the command line, which is read before the settings.
fn language() -> Lang {
    Home::find().map_or_else(|_| Lang::choose(None), |home| settings::language(&home))
}

fn size(text: &str) -> Result<u64, &'static str> {
    units::size(text).ok_or_else(|| text::unreadable(language(), Unreadable::Size))
}

fn duration(text: &str) -> Result<Millis, &'static str> {
    units::duration(text).ok_or_else(|| text::unreadable(language(), Unreadable::Duration))
}

fn patience(text: &str) -> Result<Millis, &'static str> {
    if text == "forever" { Ok(Millis::MAX) } else { duration(text) }
}

fn priority(text: &str) -> Result<Priority, String> {
    Priority::from_name(text).ok_or_else(|| {
        let names: Vec<&str> = Priority::ALL.into_iter().map(Priority::name).collect();
        format!("{} {}", language().pick("use one of:", "use um destes:"), names.join(", "))
    })
}

fn main() -> ExitCode {
    let mut args = env::args_os();
    let name = args.next().unwrap_or_default();
    let name = Path::new(&name).file_name().and_then(|name| name.to_str()).unwrap_or(COMMAND);
    let result =
        if classify::listed(name).is_some() { shim::main(name, args.collect()) } else { command(Cli::parse().command) };
    match result {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(error) => {
            text::say(format!("{error:#}"));
            ExitCode::FAILURE
        }
    }
}

fn command(command: Command) -> Result<i32> {
    let home = Home::find()?;
    // The hook and the service read the settings themselves, and say what is wrong with them where it can be seen.
    if let Command::Hook { agent } = &command {
        return Ok(hook::main(&home, agent));
    }
    let settings = Settings::load_or_default(&home);
    let lang = Lang::choose(settings.language);
    if is_for_the_owner(&command) {
        refuse_somebody_else(lang)?;
    }
    match command {
        Command::Run(args) => run::command(&home, &settings, lang, args),
        Command::Ps { json } => views::ps(&home, lang, json),
        Command::Why { job } => views::why(&home, lang, job),
        Command::Watch { summary: true, hours, json } => views::summary(&home, lang, hours, json),
        Command::Watch { .. } => views::follow(&home, lang),
        Command::Stop { job } => views::stop(&home, lang, &job),
        Command::Wait { name, patience } => {
            run::detached::wait(&home, lang, &views::name_of(&home, lang, &name)?, patience)
        }
        Command::Doctor { json } => doctor::doctor(&home, &settings, lang, json),
        Command::Selftest => selftest::selftest(lang),
        Command::Mode { mode: None } => views::show_mode(&home, &settings, lang),
        Command::Mode { mode: Some(mode) } => {
            let mode = match mode {
                ModeArg::Off => Mode::Off,
                ModeArg::Observe => Mode::Observe,
                ModeArg::Queue => Mode::Queue,
                ModeArg::Full => Mode::Full,
            };
            views::set_mode(&home, lang, mode)
        }
        Command::Off => views::set_mode(&home, lang, Mode::Off),
        Command::Connect(args) => {
            let mode = client::look(&home).map_or(settings.mode, |picture| picture.mode);
            connect::connect(&home, lang, mode, args.what, &args.folders)
        }
        Command::Disconnect(args) => connect::disconnect(&home, lang, args.what, &args.folders),
        Command::Update { back: true, .. } => update::back(&home, lang),
        Command::Update { check, .. } => update::update(&home, lang, check),
        Command::Uninstall { yes } => uninstall::uninstall(&home, lang, yes),
        Command::Service(ServiceCommand::Run) => service::run(&home),
        Command::Service(ServiceCommand::Install) => launchd::install(&home, lang),
        Command::Service(ServiceCommand::Start) => launchd::start(&home, lang),
        Command::Service(ServiceCommand::Stop) => launchd::stop(&home, lang),
        Command::Service(ServiceCommand::Status) => launchd::status(&home, lang),
        Command::Hook { .. } => unreachable!("answered above"),
        #[cfg(feature = "crew")]
        Command::Crew(command) => crew::commands::command(&home, lang, command),
    }
}

/// Whether it touches what the person keeps or the service of the person. The other commands work for anybody.
fn is_for_the_owner(command: &Command) -> bool {
    #[cfg(feature = "crew")]
    if let Command::Crew(command) = command {
        return command.is_for_the_owner();
    }
    matches!(
        command,
        Command::Mode { .. }
            | Command::Off
            | Command::Connect(_)
            | Command::Disconnect(_)
            | Command::Update { .. }
            | Command::Uninstall { .. }
            | Command::Service(_)
    )
}

/// Under `sudo` the files in the home of the person would become those of root, and the service would not be found.
fn refuse_somebody_else(lang: Lang) -> Result<()> {
    let user = powercrew_host::user();
    let owner = user_home().and_then(|home| Ok(fs::metadata(home)?.uid())).unwrap_or(user);
    // Tests pretend, and some of them run as root.
    let is_root = user == 0 && env::var_os(PRETEND).is_none();
    ensure!(
        user == owner && !is_root,
        lang.pick(
            "Run this as yourself, without sudo. Powercrew needs no special powers.",
            "Rode isto com o seu usuário, sem sudo. O Powercrew não precisa de poderes especiais.",
        )
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_only_the_summary_has_is_not_dropped_without_a_word() {
        let accepts = |args: &[&str]| Cli::try_parse_from([&[COMMAND, "watch"], args].concat()).is_ok();
        for args in [&[][..], &["--summary"], &["--summary", "--json"], &["--summary", "--hours", "3", "--json"]] {
            assert!(accepts(args), "{args:?}");
        }
        for args in [&["--json"][..], &["--hours", "3"], &["--json", "--hours", "3"]] {
            assert!(!accepts(args), "{args:?}");
        }
    }
}
