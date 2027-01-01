//! The links that put Powercrew in front of other commands: does a shell find them first, and does each one still
//! have a real program behind it?

use std::path::{Path, PathBuf};

use powercrew_core::classify::{AGENTS, SHIMS};

use super::outside::{self, Answer};
use super::tools::KEYS;
use super::{Check, Exam, Group, names};
use crate::connect;
use crate::launchd::ask_shell;
use crate::text::Lang;

const GROUP: Group = Group::Shims;

/// What macOS gives to what it starts. The shell adds the rest, and that is what is being looked at.
const BARE_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
/// They separate the answers from whatever the shell says when it opens.
const PATH_NEXT: &str = "powercrew: path";
const COMMANDS_NEXT: &str = "powercrew: commands";
const KEY: &str = "powercrew: key";

/// What a new terminal finds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Login {
    pub path: Vec<PathBuf>,
    /// What each command that can have a link is there: a path, an alias or a function, in the words of the shell.
    commands: Vec<String>,
    /// It gives a key to Claude Code. Which one is not read.
    pub has_key: bool,
}

impl Login {
    pub fn open(exam: &Exam, shell: &Path) -> Option<Login> {
        // Only words that every shell understands, fish included.
        let mut script = format!("echo; echo '{PATH_NEXT}'; printenv PATH; echo '{COMMANDS_NEXT}'");
        for name in SHIMS.iter().chain(AGENTS) {
            script += &format!("; command -v {name}");
        }
        script += &format!("; printenv ANTHROPIC_API_KEY > /dev/null && echo '{KEY}'");
        ask_shell(shell, &script, |command| {
            command.env("PATH", BARE_PATH);
            KEYS.iter().for_each(|key| {
                command.env_remove(key);
            });
            // The code is that of the last question, so it means nothing.
            match exam.ask(command) {
                Answer::Said { text, .. } => Login::read(&text),
                _ => None,
            }
        })
    }

    fn read(text: &str) -> Option<Login> {
        let mut lines = text.lines().map(str::trim).skip_while(|line| *line != PATH_NEXT).skip(1);
        let path = lines.next()?;
        let rest: Vec<&str> = lines.skip_while(|line| *line != COMMANDS_NEXT).skip(1).collect();
        Some(Login {
            path: std::env::split_paths(path).filter(|folder| folder.is_absolute()).collect(),
            commands: rest.iter().filter(|line| **line != KEY).map(|line| (*line).to_owned()).collect(),
            has_key: rest.contains(&KEY),
        })
    }

    /// What typing this name leads to.
    fn leads(&self, name: &str, shims: &Path) -> Leads {
        match outside::find(name, &self.path) {
            _ if self.commands.iter().any(|line| is_alias_elsewhere(line, name)) => Leads::ByAlias,
            Some(path) if path == shims.join(name) => Leads::ToUs,
            Some(_) => Leads::Elsewhere,
            None => Leads::Nowhere,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leads {
    ToUs,
    Elsewhere,
    ByAlias,
    Nowhere,
}

/// Whether a line says that this name is an alias of something else. One that only adds options still uses the name.
fn is_alias_elsewhere(line: &str, name: &str) -> bool {
    let alias = line.strip_prefix("alias ").and_then(|line| line.strip_prefix(name)?.strip_prefix('='));
    let is_gap = |c: char| c.is_whitespace() || "'\"".contains(c);
    alias.is_some_and(|alias| !alias.split(is_gap).any(|word| word == name))
}

/// The links that are in place.
fn links(exam: &Exam) -> Vec<&'static str> {
    let there = |name: &&str| exam.home.shims().join(name).symlink_metadata().is_ok();
    SHIMS.iter().chain(AGENTS).copied().filter(there).collect()
}

/// How to put these links in place again.
fn connect_again(lang: Lang, links: &[&str]) -> String {
    let (agents, tools): (Vec<&str>, Vec<&str>) = links.iter().partition(|name| AGENTS.contains(name));
    let commands: &[&str] = match (tools.is_empty(), agents.is_empty()) {
        (false, false) => &["powercrew connect shell", "powercrew connect agents"],
        (true, false) => &["powercrew connect agents"],
        _ => &["powercrew connect shell"],
    };
    let commands = names(lang, commands);
    match lang {
        Lang::En => format!("Run {commands} again, and open a new Terminal window."),
        Lang::Pt => format!("Rode {commands} de novo e abra uma janela nova do Terminal."),
    }
}

pub fn connected(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "shims.connected");
    let links = links(exam);
    if links.is_empty() {
        let said = lang.pick(
            "In the Terminal, none yet: only what is run with `powercrew run` goes through it. \
             `powercrew connect shell` does that for every heavy command.",
            "No Terminal, nenhum ainda: só passa por ele o que é rodado com `powercrew run`. \
             `powercrew connect shell` faz isso com todo comando pesado.",
        );
        return Some(Check::not_checked(GROUP, id, said));
    }
    let shims = exam.home.shims();
    let dead: Vec<&str> = links.iter().copied().filter(|name| !outside::is_program(&shims.join(name))).collect();
    let list = names(lang, if dead.is_empty() { &links } else { &dead });
    if dead.is_empty() {
        let said = match lang {
            Lang::En => format!("These go through Powercrew: {list}."),
            Lang::Pt => format!("Estes passam pelo Powercrew: {list}."),
        };
        return Some(Check::ok(GROUP, id, said));
    }
    let said = match lang {
        Lang::En => format!("The links of {list} lead nowhere, so these commands do not work."),
        Lang::Pt => format!("Os atalhos de {list} não levam a lugar nenhum, então esses comandos não funcionam."),
    };
    Some(Check::problem(GROUP, id, said, connect_again(lang, &dead)))
}

pub fn programs(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "shims.programs");
    let links = links(exam);
    if links.is_empty() {
        return None;
    }
    let programs = connect::state(exam.home).programs;
    let found = |name: &str| programs.iter().any(|program| program.name == name && program.found);
    let lost: Vec<&str> = links.into_iter().filter(|name| !found(name)).collect();
    if lost.is_empty() {
        let said = lang.pick(
            "Each of them still has the real program behind it.",
            "O programa de verdade por trás de cada um continua no lugar.",
        );
        return Some(Check::ok(GROUP, id, said));
    }
    let list = names(lang, &lost);
    let said = match lang {
        Lang::En => format!("The real program of {list} is not where it was."),
        Lang::Pt => format!("O programa de verdade de {list} não está mais onde estava."),
    };
    Some(Check::problem(GROUP, id, said, connect_again(lang, &lost)))
}

pub fn shell(exam: &Exam) -> Option<Check> {
    let id = "shims.shell";
    if exam.covers_shell() {
        return order(exam, id, &exam.places.shell, exam.login());
    }
    let shell = exam.places.shell.file_name()?.to_str().and_then(outside::plain)?;
    let said = match exam.lang {
        Lang::En => format!(
            "Your shell is `{shell}`, and `powercrew connect` only covers zsh, bash and fish. What you type in it only \
             goes through Powercrew with `powercrew run`."
        ),
        Lang::Pt => format!(
            "O seu terminal usa o `{shell}`, e o `powercrew connect` só cobre zsh, bash e fish. O que você digita nele \
             só passa pelo Powercrew com `powercrew run`."
        ),
    };
    Some(Check::not_checked(GROUP, id, said))
}

/// Many scripts and some agents use this one, whatever shell the person chose.
pub fn bash(exam: &Exam) -> Option<Check> {
    let bash = &exam.places.bash;
    if exam.places.shell.file_name() == bash.file_name() || links(exam).is_empty() {
        return None;
    }
    order(exam, "shims.bash", bash, Login::open(exam, bash).as_ref())
}

/// The hook that sends the heavy commands of Claude Code through us.
pub fn claude(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "shims.claude");
    let folders = connect::state(exam.home).claude;
    let lost: Vec<&str> = folders.iter().filter(|one| !one.hooked).map(|one| one.folder.as_str()).collect();
    if folders.is_empty() {
        return None;
    }
    if lost.is_empty() && !links(exam).iter().any(|link| SHIMS.contains(link)) {
        let said = lang.pick(
            "Claude Code is connected, but no command has a link, so its heavy work does not wait.",
            "O Claude Code está conectado, mas nenhum comando tem atalho, então o trabalho pesado dele não espera.",
        );
        let fix = lang.pick("Run `powercrew connect shell`.", "Rode `powercrew connect shell`.");
        return Some(Check::attention(GROUP, id, said, fix));
    }
    if lost.is_empty() {
        let list = names(lang, &folders.iter().map(|one| one.folder.as_str()).collect::<Vec<_>>());
        let said = match lang {
            Lang::En => format!("Claude Code sends heavy commands through Powercrew: {list}."),
            Lang::Pt => format!("O Claude Code manda os comandos pesados pelo Powercrew: {list}."),
        };
        return Some(Check::ok(GROUP, id, said));
    }
    let list = names(lang, &lost);
    let said = match lang {
        Lang::En => format!("Somebody took Powercrew out of the settings in {list}."),
        Lang::Pt => format!("Alguém tirou o Powercrew da configuração em {list}."),
    };
    let fix = match lang {
        Lang::En => format!("Run `powercrew connect claude --folder {}`.", lost[0]),
        Lang::Pt => format!("Rode `powercrew connect claude --folder {}`.", lost[0]),
    };
    Some(Check::attention(GROUP, id, said, fix))
}

fn order(exam: &Exam, id: &'static str, shell: &Path, login: Option<&Login>) -> Option<Check> {
    let lang = exam.lang;
    let links = links(exam);
    if links.is_empty() {
        return None;
    }
    let shell = shell.file_name()?.to_str()?;
    let Some(login) = login else {
        let said = match lang {
            Lang::En => format!("`{shell}` did not open, so it is not known what it finds first."),
            Lang::Pt => format!("O `{shell}` não abriu, então não dá para saber o que ele encontra primeiro."),
        };
        return Some(Check::not_checked(GROUP, id, said));
    };
    let shims = exam.home.shims();
    let lead = |wanted| links.iter().copied().filter(|name| login.leads(name, &shims) == wanted).collect::<Vec<_>>();
    if let Some(name) = lead(Leads::ByAlias).first() {
        let (said, fix) = match lang {
            Lang::En => (
                format!("In a new `{shell}`, `{name}` is an alias of something that does not go through Powercrew."),
                format!(
                    "Take the line that starts with `alias {name}=` out of `~/.{shell}rc`, and open a new Terminal window."
                ),
            ),
            Lang::Pt => (
                format!("Em um `{shell}` novo, `{name}` é um apelido de algo que não passa pelo Powercrew."),
                format!(
                    "Tire do `~/.{shell}rc` a linha que começa com `alias {name}=` e abra uma janela nova do Terminal."
                ),
            ),
        };
        return Some(Check::attention(GROUP, id, said, fix));
    }
    let (elsewhere, nowhere) = (lead(Leads::Elsewhere), lead(Leads::Nowhere));
    let said = match (elsewhere.is_empty(), nowhere.is_empty(), lang) {
        (true, true, _) => {
            let said = match lang {
                Lang::En => format!("A new `{shell}` finds them first."),
                Lang::Pt => format!("Um `{shell}` novo encontra eles primeiro."),
            };
            return Some(Check::ok(GROUP, id, said));
        }
        (true, false, Lang::En) => format!("A new `{shell}` does not find {}.", names(lang, &nowhere)),
        (true, false, Lang::Pt) => format!("Um `{shell}` novo não encontra {}.", names(lang, &nowhere)),
        (false, _, Lang::En) => format!(
            "A new `{shell}` finds another {} first, so that does not go through Powercrew.",
            names(lang, &elsewhere)
        ),
        (false, _, Lang::Pt) => format!(
            "Um `{shell}` novo encontra outro {} primeiro, que não passa pelo Powercrew.",
            names(lang, &elsewhere)
        ),
    };
    Some(Check::attention(GROUP, id, said, connect_again(lang, &[elsewhere, nowhere].concat())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_greeting_of_a_shell_is_skipped() {
        let text = "Welcome back!\n/not/this\n\npowercrew: path\n/a:relative:/b\npowercrew: commands\n/a/dotnet\n\
                    alias cargo=x\npowercrew: key\nbye";
        let login = Login::read(text).unwrap();
        assert_eq!(login.path, [PathBuf::from("/a"), PathBuf::from("/b")]);
        assert!(login.has_key);
        assert_eq!(Login::read("Welcome back!\n"), None);
    }

    #[test]
    fn an_alias_that_only_adds_options_still_uses_the_name() {
        for (line, elsewhere) in [
            ("alias claude='claude --continue'", false),
            ("alias claude='CLAUDE_X=1 claude'", false),
            ("alias claude=/Users/one/.claude/local/claude", true),
            ("alias claude='/Users/one/.claude/local/claude --continue'", true),
            ("alias claudette=x", false),
            ("/usr/local/bin/claude", false),
            ("claude", false),
        ] {
            assert_eq!(is_alias_elsewhere(line, "claude"), elsewhere, "{line}");
        }
    }
}
