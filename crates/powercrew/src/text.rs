//! Everything Powercrew says to people, in English and Portuguese.
//!
//! Command names, settings and states stay in English in both languages, because they are what one types.

use std::env;
use std::fmt::Display;
use std::io::{self, Write};

use powercrew_core::governor::{Block, EndWhy, JobId, Mode};
use powercrew_core::pressure::Color;
use powercrew_core::units::{Unreadable, show};
use serde::{Deserialize, Serialize};

use crate::paths::tilde;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    #[default]
    En,
    Pt,
}

impl Lang {
    /// `POWERCREW_LANG`, then the settings, then the system.
    pub fn choose(setting: Option<Lang>) -> Lang {
        let named = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
        if let Some(name) = named("POWERCREW_LANG") {
            return Lang::from_locale(&name);
        }
        setting.unwrap_or_else(|| {
            let locale = named("LC_ALL").or_else(|| named("LC_MESSAGES")).or_else(|| named("LANG"));
            locale.map_or(Lang::En, |locale| Lang::from_locale(&locale))
        })
    }

    pub fn from_locale(locale: &str) -> Lang {
        if locale.to_ascii_lowercase().starts_with("pt") { Lang::Pt } else { Lang::En }
    }

    /// The version of a text in this language.
    pub fn pick<T>(self, english: T, portuguese: T) -> T {
        match self {
            Lang::En => english,
            Lang::Pt => portuguese,
        }
    }
}

/// Tells whoever started us, if there is still somebody to read it. `eprintln!` would end the program when the terminal
/// is gone or the disk is full.
pub fn say(text: impl Display) {
    let _ = writeln!(io::stderr(), "powercrew: {}", tilde(text));
}

pub fn color(lang: Lang, color: Color) -> &'static str {
    match color {
        Color::Green => lang.pick("green", "verde"),
        Color::Yellow => lang.pick("yellow", "amarelo"),
        Color::Orange => lang.pick("orange", "laranja"),
        Color::Red => lang.pick("red", "vermelho"),
    }
}

/// Text that a repository or the name of a folder chose, safe for a terminal and for the log. Control characters could
/// clear the screen, change what was said before or fill the clipboard.
pub fn plain(text: &str) -> String {
    text.replace(char::is_control, "?")
}

/// A size, with the comma that Portuguese uses.
pub fn size(lang: Lang, bytes: u64) -> String {
    let text = show(bytes);
    lang.pick(text.clone(), text.replace('.', ","))
}

/// What to write instead of a text that is not a size or a duration.
pub fn unreadable(lang: Lang, what: Unreadable) -> &'static str {
    match what {
        Unreadable::Size => lang.pick(
            "this is not a size; write it like \"8GB\" or \"512MB\"",
            "isto não é um tamanho; escreva como \"8GB\" ou \"512MB\"",
        ),
        Unreadable::Duration => lang.pick(
            "this is not a duration; write it like \"90s\" or \"10m\"",
            "isto não é um tempo; escreva como \"90s\" ou \"10m\"",
        ),
    }
}

/// `job 1` or `jobs 1, 2 and 3`.
fn by_jobs(lang: Lang, jobs: &[JobId]) -> String {
    let and = lang.pick(" and ", " e ");
    match jobs {
        [] => lang.pick("another job", "outro trabalho").into(),
        [one] => format!("{} {one}", lang.pick("job", "trabalho")),
        [first @ .., last] => {
            let first: Vec<String> = first.iter().map(JobId::to_string).collect();
            format!("{} {}{and}{last}", lang.pick("jobs", "trabalhos"), first.join(", "))
        }
    }
}

/// What a resource is called in a sentence, with its verb.
fn is_taken(lang: Lang, name: &str) -> String {
    match name {
        "unity" => lang.pick("every Unity seat is in use", "todas as vagas do Unity estão em uso").into(),
        "unity@project" => lang.pick("this Unity project is in use", "este projeto do Unity está em uso").into(),
        "playmode" => lang.pick("PlayMode is in use", "o PlayMode está em uso").into(),
        "iphone" => lang.pick("the iPhone is in use", "o iPhone está em uso").into(),
        "gpu" => lang.pick("the graphics card is in use", "a placa de vídeo está em uso").into(),
        other => {
            let other = plain(other);
            lang.pick(format!("`{other}` is in use"), format!("`{other}` está em uso"))
        }
    }
}

/// Why a job does not start, and what would change that. For the owner: it may say what to close.
pub fn block(lang: Lang, block: &Block) -> String {
    let pt = lang == Lang::Pt;
    match block {
        Block::Pressure { color: now } => {
            let now = color(lang, *now);
            if pt {
                format!("o Mac está sem folga de memória (agora está {now})")
            } else {
                format!("the computer has no memory to spare (it is {now} now)")
            }
        }
        Block::Hot => lang.pick("the computer is too hot", "o Mac está quente demais").into(),
        Block::Blind => {
            lang.pick("the memory of the computer could not be read", "não deu para ler a memória do Mac").into()
        }
        Block::Memory { needs, free } => {
            let (more, needs) = (size(lang, needs.saturating_sub(*free)), size(lang, *needs));
            if pt {
                format!("precisa de {needs} de memória, {more} a mais do que há livre agora")
            } else {
                format!("it needs {needs} of memory, {more} more than is free now")
            }
        }
        Block::Alone { needs, .. } => {
            let needs = size(lang, *needs);
            if pt {
                format!("precisa de {needs}, que só cabem com nada mais rodando; começa quando os outros acabarem")
            } else {
                format!("it needs {needs}, which only fits with nothing else running; it starts when the others finish")
            }
        }
        Block::Exclusive { job } => {
            if pt {
                format!("o trabalho {job} precisa rodar sozinho")
            } else {
                format!("job {job} has to run by itself")
            }
        }
        Block::Resource { name, jobs, outside } => {
            let taken = is_taken(lang, name);
            match (outside, pt) {
                (true, true) => format!("{taken} por um programa que você abriu"),
                (true, false) => format!("{taken} by a program you opened"),
                (false, true) if jobs.len() > 1 => format!("{taken} pelos {}", by_jobs(lang, jobs)),
                (false, true) => format!("{taken} pelo {}", by_jobs(lang, jobs)),
                (false, false) => format!("{taken} by {}", by_jobs(lang, jobs)),
            }
        }
        Block::Behind { job } => {
            if pt {
                format!("o trabalho {job} chegou antes")
            } else {
                format!("job {job} came first")
            }
        }
        Block::TooBig { needs, missing } => {
            let help = lang.pick("close Unity, the browser or an agent", "feche o Unity, o navegador ou algum agente");
            too_big(lang, *needs, *missing, help)
        }
        Block::NeverFits { needs, most } => {
            let (needs, most) = (size(lang, *needs), size(lang, *most));
            if pt {
                format!(
                    "não cabe neste computador: precisa de {needs} e o máximo é {most} (`--memory` muda a previsão)"
                )
            } else {
                format!(
                    "it does not fit on this computer: it needs {needs} and the most is {most} (`--memory` changes the forecast)"
                )
            }
        }
        Block::Disk { needs, free, floor } => {
            let (needs, free, floor) = (size(lang, *needs), size(lang, *free), size(lang, *floor));
            if pt {
                format!("falta disco: há {free} livres, deve escrever {needs} e {floor} ficam sempre de reserva")
            } else {
                format!("the disk is short: {free} are free, it may write {needs} and {floor} are always kept")
            }
        }
        Block::Agents { limit: 1 } => lang
            .pick(
                "there is already 1 agent open, the most the owner allowed",
                "já há 1 agente aberto, o máximo que o dono definiu",
            )
            .into(),
        Block::Agents { limit } => {
            if pt {
                format!("já há {limit} agentes abertos, o máximo que o dono definiu")
            } else {
                format!("there are already {limit} agents open, the most the owner allowed")
            }
        }
        Block::Stalled => lang
            .pick(
                "it was waiting for a job that was waiting for it, so it gave way",
                "esperava um trabalho que esperava por ele, então cedeu a vez",
            )
            .into(),
    }
}

/// The same for whoever ran the command, which may be an agent with a shell. It must not close what the owner has open.
pub fn block_for_command(lang: Lang, why: &Block) -> String {
    match why {
        Block::TooBig { needs, missing } => {
            let help = lang.pick(
                "only the owner can make room, so ask them to close Unity, the browser or an agent, and close nothing yourself",
                "só o dono pode liberar, então peça para fechar o Unity, o navegador ou algum agente, e não feche nada por conta própria",
            );
            too_big(lang, *needs, *missing, help)
        }
        other => block(lang, other),
    }
}

fn too_big(lang: Lang, needs: u64, missing: u64, help: &str) -> String {
    let (needs, missing) = (size(lang, needs), size(lang, missing));
    lang.pick(
        format!("it needs {needs} and {missing} are missing, taken by the programs that are open; {help}"),
        format!("precisa de {needs} e faltam {missing}, ocupados pelos programas abertos; {help}"),
    )
}

/// The mode changed, and the settings file did not.
pub fn not_written(lang: Lang, mode: Mode, error: &anyhow::Error) -> String {
    let mode = mode.name();
    lang.pick(
        format!(
            "the mode is `{mode}` now. Only the settings file could not be changed, and what it says counts again as \
             soon as it is corrected. So write `mode = \"{mode}\"` in it too: {error:#}"
        ),
        format!(
            "o modo agora é `{mode}`. Só o arquivo de configuração não pôde ser mudado, e volta a valer o que está \
             nele assim que for corrigido. Por isso, escreva `mode = \"{mode}\"` nele também: {error:#}"
        ),
    )
}

/// A reason by its name in the records, for summing up.
pub fn reason(lang: Lang, name: &str) -> &str {
    match name {
        "pressure" => lang.pick("the computer was short of memory", "o computador estava sem folga de memória"),
        "hot" => lang.pick("the computer was hot", "o computador estava quente"),
        "blind" => lang.pick("the memory could not be read", "não deu para ler a memória"),
        "memory" => lang.pick("there was no memory for it", "não havia memória para ele"),
        "alone" => lang.pick("it had to run alone", "precisava rodar sozinho"),
        "exclusive" => lang.pick("another job had to run alone", "outro trabalho precisava rodar sozinho"),
        "resource" => lang.pick(
            "what it needed was in use (project, seat or device)",
            "o que precisava estava em uso (projeto, vaga ou aparelho)",
        ),
        "behind" => lang.pick("another job came first", "outro trabalho chegou antes"),
        "too_big" => {
            lang.pick("your own programs left no memory for it", "os seus programas não deixaram memória para ele")
        }
        "never_fits" => lang.pick("it does not fit on this computer", "não cabe neste computador"),
        "disk" => lang.pick("there was no disk for it", "não havia disco para ele"),
        "agents" => lang.pick("there were too many agents open", "havia agentes demais abertos"),
        "stalled" => lang.pick("it was stuck with another job", "travou com outro trabalho"),
        other => other,
    }
}

pub fn end(lang: Lang, why: EndWhy) -> &'static str {
    match why {
        EndWhy::Memory => {
            lang.pick("the computer was running out of memory", "a memória do computador estava acabando")
        }
        EndWhy::GaveWay => lang.pick("it gave way to more urgent work", "cedeu a vez a trabalho mais urgente"),
        EndWhy::FrozenTooLong => lang.pick("it was paused for too long", "ficou pausado por tempo demais"),
        EndWhy::Asked => lang.pick("the owner asked", "o dono pediu"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_is_said_in_both_languages() {
        let color = Color::Orange;
        let blocks = [
            Block::Pressure { color },
            Block::Hot,
            Block::Blind,
            Block::Memory { needs: 8 << 30, free: 1 << 30 },
            Block::Alone { needs: 8 << 30, free: 1 << 30 },
            Block::Exclusive { job: 7 },
            Block::Resource { name: "gpu".into(), jobs: vec![1, 2, 3], outside: false },
            Block::Resource { name: "unity@project".into(), jobs: vec![], outside: true },
            Block::Behind { job: 7 },
            Block::TooBig { needs: 8 << 30, missing: 9 << 30 },
            Block::NeverFits { needs: 80 << 30, most: 14 << 30 },
            Block::Disk { needs: 8 << 30, free: 1 << 30, floor: 20 << 30 },
            Block::Agents { limit: 4 },
            Block::Stalled,
        ];
        for reason in &blocks {
            let (english, portuguese) = (block(Lang::En, reason), block(Lang::Pt, reason));
            assert!(!english.is_empty() && english != portuguese, "{reason:?}");
            assert!(!format!("{english}{portuguese}").contains("  "), "{english}\n{portuguese}");
            assert_ne!(super::reason(Lang::En, reason.name()), reason.name(), "it has a short form too");
        }
        assert!(block(Lang::En, &blocks[6]).ends_with("in use by jobs 1, 2 and 3"));
        assert!(block(Lang::Pt, &blocks[6]).ends_with("em uso pelos trabalhos 1, 2 e 3"));
        assert!(block(Lang::Pt, &blocks[9]).contains("faltam 9,0 GB"));
    }

    #[test]
    fn a_job_that_is_short_of_a_little_is_not_explained_by_two_equal_numbers() {
        let little = Block::Memory { needs: 8 << 30, free: (8 << 30) - (41 << 20) };
        assert_eq!(block(Lang::En, &little), "it needs 8.0 GB of memory, 41 MB more than is free now");
        assert_eq!(block(Lang::Pt, &little), "precisa de 8,0 GB de memória, 41 MB a mais do que há livre agora");
    }

    #[test]
    fn a_command_is_never_told_to_close_what_the_owner_has_open() {
        let block = Block::TooBig { needs: 8 << 30, missing: 1 << 30 };
        assert!(super::block(Lang::En, &block).ends_with("; close Unity, the browser or an agent"));
        for (lang, ask) in [(Lang::En, "close nothing yourself"), (Lang::Pt, "não feche nada por conta própria")] {
            assert!(block_for_command(lang, &block).ends_with(ask));
        }
    }

    #[test]
    fn nothing_that_a_repository_wrote_reaches_the_terminal_as_an_order() {
        assert_eq!(plain("a\u{1b}]52;c;eA==\u{7}\nb\u{9b}2J ação"), "a?]52;c;eA==??b?2J ação");
        let name = "\u{1b}[2Jgpu".to_owned();
        let said = block(Lang::En, &Block::Resource { name, jobs: vec![1], outside: false });
        assert_eq!(said, "`?[2Jgpu` is in use by job 1");
    }

    #[test]
    fn the_language_follows_the_locale() {
        assert_eq!(Lang::from_locale("pt_BR.UTF-8"), Lang::Pt);
        assert_eq!(Lang::from_locale("en_US.UTF-8"), Lang::En);
        assert_eq!(Lang::from_locale("C"), Lang::En);
    }
}
