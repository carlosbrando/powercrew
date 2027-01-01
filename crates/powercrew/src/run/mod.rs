//! `powercrew run`: asks for a turn, runs the command as its own child and stays with it until the end.
//!
//! The service only counts turns. It never owns the command, so replacing or losing the service does not touch the
//! work, and the command keeps the folder, the environment and the permissions of whoever typed it.

pub mod detached;
mod link;
mod signals;
pub mod solo;
mod streams;
mod supervisor;

use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs, io};

use anyhow::{Context, Result, bail};
use powercrew_core::Millis;
use powercrew_core::classify::{self, Class, SHIMS};
use powercrew_core::governor::{JobId, Mode};
use powercrew_core::kinds::{AGENT, Kind, OTHER, Priority};
pub use powercrew_core::proto::JOB_VARIABLE;
use powercrew_core::proto::{Enter, ProcId, ToService};
use powercrew_core::units::GB;
use sha2::{Digest, Sha256};

use crate::paths::Home;
use crate::settings::Settings;
use crate::text::{Lang, plain};
use crate::{RunArgs, client, gate, patience, shim};
use streams::{Output, has_input};

/// "Did not run; try again later", as in `sysexits.h`.
pub const NOT_NOW: i32 = 75;
/// "Will never run here", as in `sysexits.h`.
pub const NEVER: i32 = 69;
/// The owner ended it with `powercrew stop`: the same as Ctrl-C.
pub const STOPPED: i32 = 130;
/// What to set aside for work whose settings could not be read.
const CAREFUL: u64 = 4 * GB;

/// What was asked for, before looking at it.
pub struct Ask {
    program: OsString,
    args: Vec<OsString>,
    kind: Option<String>,
    priority: Priority,
    memory: Option<u64>,
    wait: Option<Millis>,
    quiet: bool,
    /// The name of a detached job.
    record: Option<String>,
    joins: bool,
}

impl Ask {
    pub fn from_shim(program: OsString, args: Vec<OsString>) -> Ask {
        let priority = Priority::default();
        Ask { program, args, kind: None, priority, memory: None, wait: None, quiet: false, record: None, joins: false }
    }
}

/// A command that is ready to start.
struct Work {
    program: PathBuf,
    args: Vec<OsString>,
    enter: Enter,
    /// Whether it asks for a turn at all.
    asks: bool,
    /// How long to stay in line. `None` is for ever.
    wait: Option<Millis>,
    /// How long to wait for a service that is away.
    service_wait: Millis,
    /// Nothing holds it, with or without the service: an agent, or any work while observing.
    never_waits: bool,
    quiet: bool,
    /// Somebody has to stay until the end to write the result down.
    recorded: bool,
}

pub fn command(home: &Home, settings: &Settings, lang: Lang, args: RunArgs) -> Result<i32> {
    if args.detach {
        return detached::start(home, lang, &args);
    }
    let mut command = args.command.into_iter();
    let ask = Ask {
        program: command.next().context("no command")?,
        args: command.collect(),
        kind: args.kind,
        priority: args.priority,
        memory: args.memory,
        wait: args.wait,
        quiet: args.quiet,
        record: args.record.clone(),
        joins: args.joins,
    };
    match args.record {
        Some(name) => detached::record(home, &name, || start(home, settings, lang, ask)),
        None => start(home, settings, lang, ask),
    }
}

pub fn start(home: &Home, settings: &Settings, lang: Lang, ask: Ask) -> Result<i32> {
    let folder = env::current_dir().unwrap_or_default();
    let typed = ask.program.to_string_lossy().into_owned();
    // A name that has a shim leads back to us, so the program behind it is found here.
    let program = Path::new(&typed)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| classify::listed(name).is_some())
        .filter(|name| *name == typed || shim::is_us(Path::new(&typed)))
        .and_then(|name| shim::real_program(home, name))
        .unwrap_or_else(|| ask.program.clone().into());
    if settings.mode == Mode::Off {
        return run_directly(home, lang, program, ask);
    }

    let kinds = settings.kinds_in(&folder);
    let words: Vec<String> = ask.args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let class = classify::command(&kinds, &typed, &words);
    let tool = classify::spelled(&typed, &words);
    if ask.kind.as_deref().map_or(class == Class::Agent, |kind| kind == AGENT) {
        if ask.record.is_none() {
            return gate::open(home, lang, tool, &program, &ask.args);
        }
        let enter = Enter { name: ask.record.clone(), ..gate::enter(tool) };
        return supervisor::run(home, lang, &Work { asks: true, ..unheld(program, ask, enter) });
    }
    let (found, given_project, joins) = match class {
        Class::Heavy { kind, project, joins } => (Some(kind), project, joins),
        Class::Light { kind } => (kind, None, false),
        Class::Uses { project } if ask.kind.is_none() => {
            tell_open_editor(home, &folder, project);
            return run_directly(home, lang, program, ask);
        }
        _ => (None, None, false),
    };
    let joins = joins || ask.joins;
    let unknown = ask.kind.as_deref().filter(|kind| !kinds.contains(kind));
    if let Some(kind) = unknown
        && settings.were_read(&folder)
    {
        let names: Vec<&str> = kinds.iter().map(|(name, _)| name).collect();
        bail!("{} `{kind}`: {}", lang.pick("there is no kind", "não existe o tipo"), names.join(", "));
    }
    // The file with the mistake may be the one that explains it, and a mistake there must not keep anybody from working.
    let careful = Kind { heavy: true, memory: CAREFUL, ..Kind::default() };
    let is_unknown = unknown.is_some();
    let name = ask.kind.or(found).unwrap_or_else(|| OTHER.to_owned());
    let kind = if is_unknown { &careful } else { kinds.get(&name) };
    let given_project = given_project.or_else(|| unity_project().filter(|_| tool == "unity"));
    let project = project_folder(&folder, given_project.as_deref());
    let light = !kind.heavy;
    // Unless it has a kind of its own, whose settings say whether it can be repeated.
    let is_theirs = tool == name && classify::runs_their_program(tool, &words);
    let enter = Enter {
        label: label(tool, &words),
        priority: ask.priority,
        around: around(),
        memory: if light { Some(0) } else { ask.memory },
        starting_memory: Some(kind.memory),
        disk: Some(if light { 0 } else { kind.disk }),
        needs: Some(if light { Vec::new() } else { kind.needs.clone() }),
        repeatable: Some(kind.repeatable && !is_theirs && !has_input() && Output::look().can_be_repeated()),
        ticket: Some(ticket(&name, &folder, &ask.program, &ask.args)),
        project: Some(project.to_string_lossy().into_owned()),
        kind: name,
        name: ask.record.clone(),
        joins,
        ..Enter::default()
    };
    let wait = match ask.wait {
        Some(Millis::MAX) => None,
        Some(wait) => Some(wait),
        None => (is_agent_shell() && !patience::is_patient(home, tool, &words)).then(|| settings.waits.agent()),
    };
    let work = Work {
        program,
        args: ask.args,
        enter,
        asks: true,
        wait,
        service_wait: settings.waits.service(),
        never_waits: settings.mode == Mode::Observe,
        quiet: ask.quiet,
        recorded: ask.record.is_some(),
    };
    supervisor::run(home, lang, &work)
}

/// Runs a command that does not ask for a turn. Somebody stays with a detached one, to write its result down.
fn run_directly(home: &Home, lang: Lang, program: PathBuf, ask: Ask) -> Result<i32> {
    if ask.record.is_none() {
        return Ok(shim::become_program(&program, &ask.args));
    }
    supervisor::run(home, lang, &unheld(program, ask, Enter { around: around(), ..Enter::default() }))
}

/// A detached command that is not held by anything.
fn unheld(program: PathBuf, ask: Ask, enter: Enter) -> Work {
    Work {
        program,
        args: ask.args,
        enter,
        asks: false,
        wait: None,
        service_wait: 0,
        never_waits: true,
        quiet: ask.quiet,
        recorded: true,
    }
}

/// A command that works inside an Editor that is already open needs no turn, and while it runs that Editor is in use.
pub fn tell_open_editor(home: &Home, folder: &Path, project: Option<String>) {
    let project = project_folder(folder, project.or_else(unity_project).as_deref());
    let used = ToService::Uses { project: project.to_string_lossy().into_owned() };
    // The service recognises this process afterwards, because it becomes the program or stays with it. The answer does
    // not matter, so the wait is short.
    let _ = client::ask(home, &used, Duration::from_millis(200));
}

/// The project that the Unity tool takes when none is named.
fn unity_project() -> Option<String> {
    env::var("UNITY_PROJECT_PATH").ok().filter(|path| !path.is_empty())
}

/// Agents run commands with a time limit, and take a long silence for a failure.
fn is_agent_shell() -> bool {
    ["CLAUDECODE", "CODEX_SANDBOX", "CODEX_THREAD_ID", "AI_AGENT"].iter().any(|name| env::var_os(name).is_some())
        && !io::stdin().is_terminal()
}

/// The program and its verb. The rest of the arguments can be private, and so is everything about a program that we
/// do not know.
fn label(tool: &str, words: &[&str]) -> String {
    let program = &plain(tool);
    let verb = words.iter().find(|word| !word.starts_with(['-', '+']));
    match verb {
        Some(verb)
            if SHIMS.contains(&program.as_str())
                && verb.len() <= 20
                && verb.chars().all(|c| c.is_ascii_lowercase() || c == '-') =>
        {
            format!("{program} {verb}")
        }
        _ => program.to_owned(),
    }
}

/// Recognises the same command in the same folder. A one-way summary, because arguments can be private.
fn ticket(kind: &str, folder: &Path, program: &OsString, args: &[OsString]) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut hash = Sha256::new();
    let parts = [kind.as_bytes(), folder.as_os_str().as_bytes(), program.as_bytes()];
    for part in parts.into_iter().chain(args.iter().map(|arg| arg.as_bytes())) {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize()[..8].iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The folder that stands for the project: the one given, or the nearest one above that is a Unity project or a
/// repository.
pub fn project_folder(folder: &Path, given: Option<&str>) -> PathBuf {
    let start = given.map_or_else(|| folder.to_owned(), |given| folder.join(given));
    let start = fs::canonicalize(&start).unwrap_or(start);
    let above = |marker: &str| start.ancestors().find(|folder| folder.join(marker).exists()).map(Path::to_owned);
    above("ProjectSettings/ProjectVersion.txt").or_else(|| above(".git")).unwrap_or(start)
}

pub fn proc_id(pid: i32) -> Option<ProcId> {
    powercrew_host::process(pid).map(|process| ProcId { pid, start: process.start })
}

/// The processes that watch the jobs around this one, the nearest first. A variable can outlive a job, and then another
/// process can have the same number, so only those count that are still there.
pub fn around() -> Vec<ProcId> {
    watchers(&env::var(JOB_VARIABLE).unwrap_or_default())
}

fn watchers(text: &str) -> Vec<ProcId> {
    let read = |text: &str| {
        let (pid, start) = text.split_once('.')?;
        Some(ProcId { pid: pid.parse().ok()?, start: start.parse().ok()? })
    };
    let (_, watchers) = text.split_once('.').unwrap_or_default();
    watchers.split(',').filter_map(read).filter(|watcher| proc_id(watcher.pid) == Some(*watcher)).collect()
}

/// What the variable says to a command that runs in this job.
fn in_job(job: JobId, around: &[ProcId]) -> String {
    let me = proc_id(std::process::id() as i32);
    let watchers = me.iter().chain(around).map(|watcher| format!("{}.{}", watcher.pid, watcher.start));
    format!("{job}.{}", watchers.collect::<Vec<_>>().join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_never_show_arguments() {
        assert_eq!(label("dotnet", &["test", "--filter", "Secret"]), "dotnet test");
        assert_eq!(label("cargo", &["+nightly", "--quiet", "build"]), "cargo build");
        assert_eq!(label("unity", &["/games/one"]), "unity");
        assert_eq!(label("bake", &["secret"]), "bake");
        assert_eq!(label("xcodebuild", &["-scheme", "Secret"]), "xcodebuild");
        assert_eq!(label("ba\u{1b}[31mke", &[]), "ba?[31mke");
    }

    #[test]
    fn the_variable_says_who_is_around_and_only_the_living_count() {
        let me = proc_id(std::process::id() as i32).unwrap();
        let other = proc_id(std::os::unix::process::parent_id() as i32).unwrap();
        let text = in_job(3, &[other]);
        assert_eq!(text, format!("3.{}.{},{}.{}", me.pid, me.start, other.pid, other.start));
        assert_eq!(watchers(&text), [me, other]);
        let reused = format!("3.{}.{},x,{}.{}", me.pid, me.start + 1, other.pid, other.start);
        assert_eq!(watchers(&reused), [other]);
        for text in ["", "3", "3.", "3.5", "x.y.z"] {
            assert_eq!(watchers(text), []);
        }
    }

    #[test]
    fn the_same_command_gets_the_same_ticket() {
        let folder = Path::new("/games/one");
        let args = |args: &[&str]| args.iter().map(OsString::from).collect::<Vec<_>>();
        let one = ticket("unity", folder, &"unity".into(), &args(&["test", "a"]));
        assert_eq!(one, ticket("unity", folder, &"unity".into(), &args(&["test", "a"])));
        assert_ne!(one, ticket("unity", folder, &"unity".into(), &args(&["testa"])));
        assert_ne!(one, ticket("unity", Path::new("/games/two"), &"unity".into(), &args(&["test", "a"])));
    }

    #[test]
    fn the_project_is_found_from_inside_it() {
        let place = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(place.path()).unwrap();
        let game = root.join("repo/game");
        fs::create_dir_all(game.join("Assets/Art")).unwrap();
        fs::create_dir_all(game.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("repo/tools")).unwrap();
        fs::create_dir_all(root.join("repo/.git")).unwrap();
        fs::write(game.join("ProjectSettings/ProjectVersion.txt"), "").unwrap();
        assert_eq!(project_folder(&game.join("Assets/Art"), None), game);
        assert_eq!(project_folder(&root, Some("repo/game/")), game);
        assert_eq!(project_folder(&root.join("repo/tools"), None), root.join("repo"));
        assert_eq!(
            project_folder(&root, None).as_path(),
            root.ancestors().find(|f| f.join(".git").exists()).unwrap_or(&root)
        );
    }
}
