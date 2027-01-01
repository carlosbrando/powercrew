//! Checks this computer and answers three questions for somebody who does not program: is Powercrew working, what
//! fits here, and what is missing. It only looks: nothing is installed, changed or repaired.
//!
//! One function per check, all of them at the same time. A new one goes in `CHECKS`.

mod accounts;
mod agents;
mod computer;
mod fits;
mod outside;
mod restarts;
mod service;
mod shims;
#[cfg(test)]
mod tests;
mod tools;

use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use anyhow::Result;
use powercrew_core::governor::{Limits, Mode};
use powercrew_core::proto::Picture;
use serde::Serialize;

use crate::client::{self, Trouble};
use crate::paths::Home;
use crate::settings::Settings;
use crate::text::Lang;

use computer::Machine;
use fits::Fits;
use outside::{Answer, Places};
use shims::Login;

/// How long one program may take to answer.
const PATIENCE: Duration = Duration::from_secs(5);
/// When the whole examination has to be over. Questions asked late get less time.
const AT_MOST: Duration = Duration::from_secs(13);
/// The pauses between one look at the service and the next. The first one is usually enough.
const LOOKS: &[Duration] = &[Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(3)];

const CHECKS: &[fn(&Exam) -> Option<Check>] = &[
    service::command,
    service::installed,
    service::running,
    service::same_version,
    service::mode,
    service::readings,
    service::settings_file,
    computer::model,
    computer::system,
    computer::memory,
    computer::color,
    computer::swap,
    computer::disk,
    computer::heat,
    computer::power,
    fits::room,
    fits::consequence,
    tools::shell,
    tools::unity,
    tools::editors,
    tools::blender,
    tools::xcode,
    tools::dotnet,
    tools::cargo,
    tools::git,
    tools::git_lfs,
    tools::ffmpeg,
    tools::claude,
    tools::codex,
    agents::open,
    agents::orchestrator,
    accounts::claude,
    accounts::codex,
    shims::connected,
    shims::programs,
    shims::shell,
    shims::bash,
    shims::claude,
    restarts::awake,
    restarts::lid,
    restarts::filevault,
    restarts::updates,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ok,
    Attention,
    Problem,
    NotChecked,
}

impl State {
    fn name(self, lang: Lang) -> &'static str {
        match self {
            State::Ok => "ok",
            State::Attention => lang.pick("attention", "atenção"),
            State::Problem => lang.pick("problem", "problema"),
            State::NotChecked => lang.pick("not checked", "não verificado"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Service,
    Computer,
    Fits,
    Tools,
    Agents,
    Accounts,
    Shims,
    StayingUp,
}

impl Group {
    fn title(self, lang: Lang) -> &'static str {
        match self {
            Group::Service => lang.pick("Is Powercrew working?", "O Powercrew está funcionando?"),
            Group::Computer => lang.pick("This computer", "Este computador"),
            Group::Fits => lang.pick("What fits here", "O que cabe aqui"),
            Group::Tools => lang.pick("Tools", "Ferramentas"),
            Group::Agents => lang.pick("Agents", "Agentes"),
            Group::Accounts => lang.pick("Accounts", "Contas"),
            Group::Shims => lang.pick("Commands that go through Powercrew", "Comandos que passam pelo Powercrew"),
            Group::StayingUp => lang.pick("Staying up when you are away", "Continuar no ar quando você sai"),
        }
    }
}

/// One line of the answer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Check {
    /// The same in every version and language, for programs that read this.
    pub id: &'static str,
    pub group: Group,
    pub state: State,
    pub said: String,
    /// What to do next.
    pub fix: Option<String>,
}

impl Check {
    fn ok(group: Group, id: &'static str, said: impl Into<String>) -> Check {
        Check { id, group, state: State::Ok, said: said.into(), fix: None }
    }

    fn attention(group: Group, id: &'static str, said: impl Into<String>, fix: impl Into<String>) -> Check {
        Check { id, group, state: State::Attention, said: said.into(), fix: Some(fix.into()) }
    }

    fn problem(group: Group, id: &'static str, said: impl Into<String>, fix: impl Into<String>) -> Check {
        Check { id, group, state: State::Problem, said: said.into(), fix: Some(fix.into()) }
    }

    fn not_checked(group: Group, id: &'static str, said: impl Into<String>) -> Check {
        Check { id, group, state: State::NotChecked, said: said.into(), fix: None }
    }
}

/// What the checks look at. What several of them need is read once.
pub struct Exam<'a> {
    home: &'a Home,
    settings: &'a Settings,
    lang: Lang,
    places: Places,
    /// When to look at the service again, to see whether its readings move.
    looks: &'static [Duration],
    patience: Duration,
    /// When everything has to be over.
    end: Instant,
    machine: OnceLock<Machine>,
    picture: OnceLock<Result<Picture, Trouble>>,
    login: OnceLock<Option<Login>>,
}

impl<'a> Exam<'a> {
    fn new(home: &'a Home, settings: &'a Settings, lang: Lang, places: Places) -> Exam<'a> {
        Exam {
            home,
            settings,
            lang,
            places,
            looks: LOOKS,
            patience: PATIENCE,
            end: Instant::now() + AT_MOST,
            machine: OnceLock::new(),
            picture: OnceLock::new(),
            login: OnceLock::new(),
        }
    }

    fn machine(&self) -> &Machine {
        self.machine.get_or_init(|| Machine::read(&self.places.user))
    }

    fn picture(&self) -> &Result<Picture, Trouble> {
        self.picture.get_or_init(|| client::look(self.home))
    }

    /// The mode of the service, when it answers.
    fn mode(&self) -> Option<Mode> {
        self.picture().as_ref().ok().map(|picture| picture.mode)
    }

    /// Whether heavy work waits for the computer. Without the service nobody looks at the disk or at the heat.
    fn holds(&self) -> bool {
        self.mode() >= Some(Mode::Queue)
    }

    /// Whether `connect` knows how to put our links in front of what this person types.
    fn covers_shell(&self) -> bool {
        ["zsh", "bash", "fish"].iter().any(|name| self.places.shell.ends_with(name))
    }

    /// What a new terminal finds. A shell that we cannot talk to gives its place to the one of the scripts.
    fn login(&self) -> Option<&Login> {
        let shell = if self.covers_shell() { &self.places.shell } else { &self.places.bash };
        self.login.get_or_init(|| Login::open(self, shell)).as_ref()
    }

    /// The limits in use: those of the service, or those that suit this computer.
    fn limits(&self) -> Option<Limits> {
        if let Ok(picture) = self.picture() {
            return Some(picture.limits.clone());
        }
        let machine = self.machine();
        Some(self.settings.limits(machine.memory?.ram, machine.disk?.total))
    }

    fn left(&self) -> Duration {
        self.end.saturating_duration_since(Instant::now())
    }

    fn ask(&self, command: &mut Command) -> Answer {
        outside::ask(command.env("HOME", &self.places.user), self.patience.min(self.left()))
    }

    /// Asks one of the programs of the system. `None` when it is not there, as on a computer that is not a Mac.
    fn ask_system(&self, name: &str, args: &[&str]) -> Option<Answer> {
        let program = outside::find(name, &self.places.system)?;
        Some(self.ask(Command::new(program).args(args)))
    }

    /// A path as it can be shown: without the name of the person.
    fn show(&self, path: &Path) -> String {
        match (path.strip_prefix(&self.places.user), path.strip_prefix(self.home.folder())) {
            (Ok(rest), _) => format!("~/{}", rest.display()),
            (_, Ok(rest)) => format!("$POWERCREW_HOME/{}", rest.display()),
            _ if ["/opt", "/usr"].iter().any(|shared| path.starts_with(shared)) => path.display().to_string(),
            _ => path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        }
    }

    fn examine(&self) -> Report {
        let checks = std::thread::scope(|scope| {
            let running: Vec<_> = CHECKS.iter().map(|check| scope.spawn(|| check(self))).collect();
            running.into_iter().filter_map(|check| check.join().expect("a check does not panic")).collect()
        });
        Report { version: env!("CARGO_PKG_VERSION"), checks, fits: Fits::of(self) }
    }
}

#[derive(Debug, Serialize)]
struct Report {
    version: &'static str,
    checks: Vec<Check>,
    /// `None` when the memory of this computer could not be read.
    fits: Option<Fits>,
}

impl Report {
    fn count(&self, state: State) -> usize {
        self.checks.iter().filter(|check| check.state == state).count()
    }

    fn text(&self, lang: Lang) -> String {
        const WIDTH: usize = 16;
        let mut text = String::new();
        let mut group = None;
        for (index, check) in self.checks.iter().enumerate() {
            if group != Some(check.group) {
                group = Some(check.group);
                text += &format!("{}{}\n", if index == 0 { "" } else { "\n" }, check.group.title(lang));
            }
            text += &format!("  {:WIDTH$}{}\n", check.state.name(lang), check.said);
            if let Some(fix) = &check.fix {
                text += &format!("  {:WIDTH$}→ {fix}\n", "");
            }
            let last_of_group = self.checks.get(index + 1).is_none_or(|next| next.group != check.group);
            if check.group == Group::Fits
                && last_of_group
                && let Some(fits) = &self.fits
            {
                text += &fits.table(lang);
            }
        }
        text + "\n" + &self.verdict(lang) + "\n"
    }

    fn verdict(&self, lang: Lang) -> String {
        match (self.count(State::Problem), self.count(State::Attention)) {
            (0, 0) => lang.pick("Everything is fine.", "Está tudo certo.").into(),
            (0, 1) => lang
                .pick("No problems. One point deserves attention.", "Nenhum problema. Um ponto merece atenção.")
                .into(),
            (0, some) => match lang {
                Lang::En => format!("No problems. {some} points deserve attention."),
                Lang::Pt => format!("Nenhum problema. {some} pontos merecem atenção."),
            },
            (problems, some) => match lang {
                Lang::En => format!("Problems: {problems}. Points that deserve attention: {some}."),
                Lang::Pt => format!("Problemas: {problems}. Pontos que merecem atenção: {some}."),
            },
        }
    }
}

pub fn doctor(home: &Home, settings: &Settings, lang: Lang, json: bool) -> Result<i32> {
    let report = Exam::new(home, settings, lang, Places::of_this_computer()?).examine();
    let text = if json { serde_json::to_string_pretty(&report)? + "\n" } else { report.text(lang) };
    // Whoever reads this may have read enough and left.
    let _ = std::io::stdout().write_all(text.as_bytes());
    Ok(i32::from(report.count(State::Problem) > 0))
}

fn names(lang: Lang, names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => format!("`{one}`"),
        [first @ .., last] => {
            let first: Vec<String> = first.iter().map(|name| format!("`{name}`")).collect();
            format!("{}{}`{last}`", first.join(", "), lang.pick(" and ", " e "))
        }
    }
}
