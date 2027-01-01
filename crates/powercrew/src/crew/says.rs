//! Every sentence of the crew for the owner, in both languages and in the owner's words. Never here: branch, commit, merge,
//! pull request, worktree, session, token, round, lint, CI.

use powercrew_core::crew::account::{Account, LONG_IS_FULL, Out, SHORT_IS_FULL, Window};
use powercrew_core::crew::api::{CardView, Light, Mac, StepView};
use powercrew_core::crew::card::{CardKind, Choice};
use powercrew_core::crew::heard::Doing;
use powercrew_core::crew::next::{Line, Why, World};
use powercrew_core::crew::notice::NoticeKind;
use powercrew_core::crew::request::{Limits, Request, Stage, Work};
use powercrew_core::crew::step::{StepResult, StepState};
use powercrew_core::crew::{AccountId, Brand, CardId, Moment, ProjectId, RequestId, Role};
use powercrew_core::pressure::Color;

use super::web::Refusal;
use crate::text::Lang;

/// What the title of a request is before the agent gives one: the first five words.
pub fn first_words(text: &str) -> String {
    text.split_whitespace().take(5).collect::<Vec<_>>().join(" ")
}

/// The title of a request that nobody wrote: one that takes out `other`, or mends a test. Any other has words.
pub fn title(lang: Lang, work: &Work, other: &str) -> Option<String> {
    match work {
        Work::Undo(_) => Some(lang.pick(format!("Undo: {other}"), format!("Desfazer: {other}"))),
        Work::Repair(test) => Some(lang.pick(format!("Mend a test: {test}"), format!("Consertar um teste: {test}"))),
        Work::Change | Work::Chat => None,
    }
}

/// Why a request waits or what it does. The names of other requests are in `world`. Times are on the wall of the owner:
/// `zone` is what to add to a moment.
pub fn why(lang: Lang, why: &Why, request: &Request, world: &World, zone: i32) -> String {
    match why {
        Why::Over => stage(lang, request),
        Why::Quiet => lang.pick("I am listening", "Pode falar").into(),
        Why::Paused => lang.pick("Stopped by you", "Parado por você").into(),
        Why::You => lang.pick("Needs your answer", "Precisa da sua resposta").into(),
        Why::After(other) => {
            let other = name(lang, world, *other);
            lang.pick(
                format!("Begins when this is ready: {other}"),
                format!("Começa quando isto ficar pronto: {other}"),
            )
        }
        Why::Working(Role::Review) => {
            lang.pick("Another agent is checking the change", "Outro agente está conferindo a mudança").into()
        }
        Why::Working(Role::Chat) => lang.pick("Thinking about your message", "Pensando na sua mensagem").into(),
        Why::Working(Role::Work) => match request.work {
            Work::Undo(_) => lang.pick("Taking it out again", "Tirando de novo").into(),
            Work::Repair(_) => lang.pick("Mending a test", "Consertando um teste").into(),
            Work::Change | Work::Chat => lang.pick("Making the change", "Fazendo a mudança").into(),
        },
        Why::Rounds => lang
            .pick("In line. As many agents as fit are at work", "Na fila. Já trabalham tantos agentes quantos cabem")
            .into(),
        Why::Account(Some(at)) => {
            let until = until(lang, *at, world.now, zone);
            lang.pick(format!("Waiting for an account {until}"), format!("Esperando uma conta {until}"))
        }
        Why::Account(None) => lang
            .pick(
                "No account can work. What is missing is on the page of the Mac",
                "Nenhuma conta pode trabalhar. O que falta está na página do Mac",
            )
            .into(),
        Why::Memory | Why::Step { line: Some(Line::Memory), .. } => {
            lang.pick("Waiting for memory on the Mac", "Esperando memória no Mac").into()
        }
        Why::Network => lang.pick("Waiting for the internet to come back", "Esperando a internet voltar").into(),
        Why::Step { line: Some(Line::Thing { name: thing, with }), .. } => {
            let thing = thing_name(lang, thing);
            match with.map(|other| name(lang, world, other)) {
                Some(with) => lang.pick(
                    format!("Waiting for {thing}, which is with {with}"),
                    format!("Esperando {thing}, que está com {with}"),
                ),
                None => lang.pick(
                    format!("Waiting for {thing}, which is in use on the Mac"),
                    format!("Esperando {thing}, que está em uso no Mac"),
                ),
            }
        }
        Why::Step { name, line: None } => {
            let step = step_name(lang, world, request.project, name);
            lang.pick(format!("Now: {step}"), format!("Agora: {step}"))
        }
        Why::Turn(others) => {
            let others = names(lang, world, others);
            lang.pick(format!("Goes in after {others}"), format!("Entra depois de {others}"))
        }
    }
}

/// What a request is at while the service has something to do for it, and how it ended: it is in, nothing changed, or it
/// was given up.
pub fn stage(lang: Lang, request: &Request) -> String {
    match (request.stage, &request.work) {
        (Stage::Line, _) => lang.pick("Starting", "Começando"),
        (Stage::Work, Work::Undo(_)) => lang.pick("Taking it out again", "Tirando de novo"),
        (Stage::Work, _) => lang.pick("Working", "Fazendo"),
        (Stage::Check, _) => lang.pick("Checking", "Conferindo"),
        (Stage::Land, Work::Undo(_)) => lang.pick("Taking it out again", "Tirando de novo"),
        (Stage::Land, _) => lang.pick("Going in", "Entrando"),
        (Stage::Done, _) if request.landed.is_none() => lang.pick("Nothing had to change", "Nada precisou mudar"),
        (Stage::Done, Work::Undo(_)) => lang.pick("Undone", "Desfeito"),
        (Stage::Done, _) => lang.pick("Ready, and it is in", "Pronto, já entrou"),
        (Stage::Dropped, _) => lang.pick("Given up", "Desistido"),
    }
    .into()
}

pub fn doing(lang: Lang, doing: &Doing) -> String {
    match doing {
        Doing::Edits(file) => lang.pick(format!("Changing {file}"), format!("Mudando {file}")),
        Doing::Reads(file) => lang.pick(format!("Reading {file}"), format!("Lendo {file}")),
        Doing::Runs(program) => lang.pick(format!("Running {program}"), format!("Rodando {program}")),
        Doing::Searches => lang.pick("Searching the web", "Procurando na internet").into(),
    }
}

/// The text and the buttons. Those of `CardKind::choices` are in their order.
pub fn card(lang: Lang, id: CardId, card: &CardKind, world: &World, zone: i32) -> CardView {
    let (mut options, mut best) =
        (card.choices().iter().map(|choice| button(lang, *choice, card, world)).collect(), None);
    // The card does not say whose it is, and the recipe of its project names the step.
    let project = world.requests.iter().find(|request| request.card.as_ref() == Some(card)).map(|one| one.project);
    let step_name = |name: &str| project.map_or_else(|| a_check(lang), |project| step_name(lang, world, project, name));
    let limits = Limits::default();
    let text = match card {
        CardKind::Question { text, options: own, best: place } => {
            (options, best) = (own.clone(), *place);
            text.clone()
        }
        CardKind::Guarded { files, .. } => {
            let files = files.iter().map(|path| path.rsplit('/').next().unwrap_or(path).to_owned()).collect();
            let files = list(lang, files);
            lang.pick(
                format!("This changes what is allowed to run on the Mac: {files}. May it go on?"),
                format!("Isto muda o que pode rodar no Mac: {files}. Pode continuar?"),
            )
        }
        CardKind::Fixes { step, failed } => {
            let mut what = step_name(step);
            if !failed.is_empty() {
                what = format!("{what} ({})", list(lang, failed.clone()));
            }
            let tries = limits.fixes;
            lang.pick(
                format!("I tried {tries} times and this still fails: {what}. What now?"),
                format!("Tentei {tries} vezes e isto ainda falha: {what}. E agora?"),
            )
        }
        CardKind::Reviews { problems } => {
            let problems = problems.join("\n");
            lang.pick(
                format!("The check still finds something wrong:\n{problems}"),
                format!("A conferência ainda vê algo errado:\n{problems}"),
            )
        }
        CardKind::Clashes { files } => {
            let files = list(lang, files.iter().map(|path| path.rsplit('/').next().unwrap_or(path).into()).collect());
            lang.pick(
                format!("Other requests keep changing the same places: {files}. What now?"),
                format!("Outros pedidos mudam sempre os mesmos lugares: {files}. E agora?"),
            )
        }
        CardKind::Cuts => lang.pick(
            format!("The work was cut off {} times in a row, and I do not know why.", limits.cuts),
            format!("O trabalho foi cortado {} vezes seguidas, e não sei por quê.", limits.cuts),
        ),
        CardKind::Stopped => lang
            .pick("The agent stopped without saying what is missing.", "O agente parou sem dizer o que falta.")
            .into(),
        CardKind::Account { full, other, until: at } => {
            let (full, other) = (account_name(lang, world, *full), account_name(lang, world, *other));
            let until = until(lang, *at, world.now, zone);
            lang.pick(
                format!("The account {full} is used up {until}. Go on with {other}?"),
                format!("A conta {full} acabou {until}. Continuo com {other}?"),
            )
        }
        CardKind::Machine { step } => {
            let (step, tries) = (step_name(&step.name), limits.machine);
            lang.pick(
                format!("This did not run on the Mac, and I tried {tries} times: {step}. The change is not to blame."),
                format!("Isto não rodou no Mac, e tentei {tries} vezes: {step}. A culpa não é da mudança."),
            )
        }
        CardKind::Owner { step } => {
            let step = step_name(&step.name);
            lang.pick(
                format!("This needs your hands: {step}. Unlock the iPhone, or look for a window on the Mac."),
                format!("Isto precisa das suas mãos: {step}. Desbloqueie o iPhone, ou procure uma janela no Mac."),
            )
        }
    };
    CardView { id, text, options, best, takes_words: card.takes_words() }
}

fn button(lang: Lang, choice: Choice, card: &CardKind, world: &World) -> String {
    match (choice, card) {
        (Choice::Allow, _) => lang.pick("Allow", "Pode").into(),
        (Choice::Again, CardKind::Reviews { .. }) => lang.pick("Mend it", "Arrumar").into(),
        (Choice::Again, _) => lang.pick("Try again", "Tentar de novo").into(),
        (Choice::AsItIs, _) => lang.pick("Let it in as it is", "Deixar entrar assim").into(),
        (Choice::WithoutIt, _) => lang.pick("Go on without it", "Continuar sem isso").into(),
        (Choice::OtherAccount, CardKind::Account { other, .. }) => {
            let other = account_name(lang, world, *other);
            lang.pick(format!("Go on with {other}"), format!("Continuar com {other}"))
        }
        (Choice::OtherAccount, _) => lang.pick("Use the other account", "Usar a outra conta").into(),
        (Choice::Wait, _) => lang.pick("Wait", "Esperar").into(),
        (Choice::GiveUp, _) => lang.pick("Give up", "Desistir").into(),
    }
}

/// `says` is the sentence of the recipe. Includes how many of the tests ran.
pub fn step(lang: Lang, says: &str, result: &StepResult, took: Option<u32>) -> StepView {
    let light = match result.state {
        StepState::Running => Light::Running,
        StepState::Ok => Light::Good,
        StepState::Fix | StepState::Machine | StepState::Owner | StepState::Waived => Light::Bad,
    };
    let how = match result.state {
        StepState::Running => lang.pick("Running", "Rodando").into(),
        StepState::Ok => match (result.ran, result.of) {
            (Some(0), _) => lang.pick("No test ran", "Nenhum teste rodou").into(),
            (Some(1), None | Some(1)) => lang.pick("The one test is fine", "O único teste está bem").into(),
            (Some(ran), Some(of)) if ran < of => lang.pick(
                format!("{ran} of {of} tests ran, and they are fine"),
                format!("Rodaram {ran} de {of} testes, e estão bem"),
            ),
            (Some(ran), _) => lang.pick(format!("All {ran} tests are fine"), format!("Os {ran} testes estão bem")),
            (None, _) => lang.pick("Fine", "Certo").into(),
        },
        StepState::Fix => failed(lang, result),
        StepState::Machine => lang.pick("It did not run on the Mac", "Não rodou no Mac").into(),
        StepState::Owner => lang.pick("It needs your hands", "Precisa das suas mãos").into(),
        StepState::Waived => lang.pick("Left out, as you said", "Ficou de fora, como você disse").into(),
    };
    let name = if says.is_empty() { a_check(lang) } else { says.to_owned() };
    StepView { name, light, says: how, took, files: Vec::new() }
}

fn failed(lang: Lang, result: &StepResult) -> String {
    let count = result.failed.len();
    let Some(ran) = result.ran.filter(|_| count > 0) else {
        return lang.pick("It failed", "Falhou").into();
    };
    let mut text = match count {
        1 => lang.pick(format!("1 of {ran} tests failed"), format!("1 de {ran} testes falhou")),
        _ => lang.pick(format!("{count} of {ran} tests failed"), format!("{count} de {ran} testes falharam")),
    };
    if let Some(of) = result.of.filter(|of| *of > ran) {
        text += &lang.pick(format!(". There are {of}"), format!(". Há {of}"));
    }
    text
}

/// A notice has room for about this much.
const LONGEST_LINE: usize = 120;

/// The title and the line below it. `names` are those of the requests, `line` the question or the reason.
pub fn notice(lang: Lang, kind: NoticeKind, names: &[&str], line: Option<&str>) -> (String, String) {
    let title = match (names, kind) {
        ([], NoticeKind::Ready) => lang.pick("Ready", "Pronto").into(),
        ([], _) => lang.pick("The Mac needs you", "O Mac precisa de você").into(),
        ([name], NoticeKind::NeedsYou) => lang.pick(format!("{name}: I need you"), format!("{name}: preciso de você")),
        ([name], NoticeKind::Ready) => lang.pick(format!("{name}: ready"), format!("{name}: pronto")),
        ([name], NoticeKind::Stopped) => lang.pick(format!("{name}: stopped"), format!("{name}: parou")),
        (_, kind) => {
            let count = names.len();
            match kind {
                NoticeKind::NeedsYou => {
                    lang.pick(format!("{count} requests need you"), format!("{count} pedidos precisam de você"))
                }
                NoticeKind::Ready => lang.pick(format!("{count} requests ready"), format!("{count} pedidos prontos")),
                NoticeKind::Stopped => {
                    lang.pick(format!("{count} requests stopped"), format!("{count} pedidos pararam"))
                }
            }
        }
    };
    let line = match (line, names) {
        (Some(line), _) => line.to_owned(),
        (None, [_, _, ..]) => names.join(", "),
        (None, _) => match kind {
            NoticeKind::NeedsYou => lang.pick("Touch to answer.", "Toque para responder."),
            NoticeKind::Ready => lang.pick("Touch to see it.", "Toque para ver."),
            NoticeKind::Stopped => lang.pick("Touch to see why.", "Toque para ver por quê."),
        }
        .into(),
    };
    if line.chars().count() <= LONGEST_LINE {
        return (title, line);
    }
    let short: String = line.chars().take(LONGEST_LINE - 1).collect();
    (title, format!("{}…", short.trim_end()))
}

/// The notice that the owner asked for, to see whether they arrive.
pub fn test_notice(lang: Lang) -> (String, String) {
    (
        lang.pick("Notices arrive", "Os avisos chegam").into(),
        lang.pick("This is how I call you.", "É assim que eu chamo você.").into(),
    )
}

pub fn account(lang: Lang, account: &Account, now: Moment, zone: i32) -> String {
    let brand = match account.brand {
        Brand::Claude => "claude",
        Brand::Codex => "codex",
    };
    match account.out {
        Some(Out::SignedOut) => {
            let mut command = format!("powercrew account login {brand}");
            if account.name != brand {
                command = format!("{command} {}", account.name);
            }
            return lang
                .pick(format!("Sign in again on the Mac: {command}"), format!("Entre de novo no Mac: {command}"));
        }
        Some(Out::Unfit) => {
            return lang
                .pick(
                    "Not used: it would cost extra, or could not be kept apart from your files. On the Mac: powercrew doctor",
                    "Fora de uso: custaria à parte, ou não ficaria longe dos seus arquivos. No Mac: powercrew doctor",
                )
                .into();
        }
        None => {}
    }
    let is_full = |window: &&Window| {
        let most = if window.short { SHORT_IS_FULL } else { LONG_IS_FULL };
        window.until > now && (window.full || window.used >= most)
    };
    let full = account.windows.iter().filter(is_full).map(|window| window.until).max();
    if let Some(at) = full.max(account.rests_until.filter(|at| *at > now)) {
        let until = until(lang, at, now, zone);
        return lang.pick(format!("Resting {until}"), format!("Descansando {until}"));
    }
    if account.rounds > 0 { lang.pick("Working", "Trabalhando") } else { lang.pick("Free", "Livre") }.into()
}

/// The line about the computer. Accounts and devices are added by whoever asks.
pub fn mac(lang: Lang, memory: Color) -> Mac {
    let says = match memory {
        Color::Green => lang.pick("The Mac is fine", "O Mac está bem"),
        Color::Yellow => lang.pick(
            "The Mac is busy. Nothing new starts until it has room",
            "O Mac está ocupado. Nada novo começa até sobrar espaço",
        ),
        Color::Orange => lang.pick(
            "The Mac is short of memory. Work stands still for a while",
            "O Mac está com pouca memória. O trabalho parou por um tempo",
        ),
        Color::Red => lang.pick(
            "The Mac ran out of memory. I ended some work, and it starts again by itself",
            "A memória do Mac acabou. Encerrei algum trabalho, e ele recomeça sozinho",
        ),
    };
    Mac { memory, says: says.into(), accounts: Vec::new(), devices: Vec::new() }
}

/// Why a touch was not done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum No {
    /// There is no such request, card, project or device.
    Gone,
    /// The card was answered before.
    Answered,
    /// The request is over, or not yet.
    NotNow,
    /// It was taken out before, by this request.
    Undone(RequestId),
    /// The text or the files are too much.
    TooMuch,
}

pub fn no(lang: Lang, no: No) -> Refusal {
    let (status, no) = match no {
        No::Gone => (404, lang.pick("This is not here any more.", "Isto não está mais aqui.")),
        No::Answered => (409, lang.pick("This was already answered.", "Isto já foi respondido.")),
        No::NotNow => (409, lang.pick("This cannot be done now.", "Isto não dá para fazer agora.")),
        No::Undone(_) => (409, lang.pick("This was already undone.", "Isto já foi desfeito.")),
        No::TooMuch => (
            413,
            lang.pick(
                "This is too much for one message. Send it in parts.",
                "É demais para uma mensagem. Mande em partes.",
            ),
        ),
    };
    Refusal { status, no: no.into() }
}

fn name(lang: Lang, world: &World, request: RequestId) -> String {
    let title = world.requests.iter().find(|one| one.id == request).and_then(|one| one.title.clone());
    title.unwrap_or_else(|| lang.pick("another request", "outro pedido").into())
}

fn names(lang: Lang, world: &World, requests: &[RequestId]) -> String {
    list(lang, requests.iter().map(|request| name(lang, world, *request)).collect())
}

/// `a`, `a and b`, or `a and 4 more`.
fn list(lang: Lang, mut all: Vec<String>) -> String {
    let and = lang.pick("and", "e");
    match all.len() {
        0 => lang.pick("another request", "outro pedido").into(),
        1 => all.remove(0),
        2 => format!("{} {and} {}", all[0], all[1]),
        more => format!("{} {and} {}", all[0], lang.pick(format!("{} more", more - 1), format!("mais {}", more - 1))),
    }
}

fn account_name(lang: Lang, world: &World, account: AccountId) -> String {
    let name = world.accounts.iter().find(|one| one.id == account).map(|one| one.name.clone());
    name.unwrap_or_else(|| lang.pick("another account", "outra conta").into())
}

/// What the recipe says about a step. Its name there is for programmers.
fn step_name(lang: Lang, world: &World, project: ProjectId, step: &str) -> String {
    let says = world.projects.get(&project).and_then(|project| project.recipe.steps.get(step)).map(|step| &step.says);
    says.filter(|says| !says.is_empty()).cloned().unwrap_or_else(|| a_check(lang))
}

fn a_check(lang: Lang) -> String {
    lang.pick("one of the checks", "uma das conferências").into()
}

fn thing_name(lang: Lang, name: &str) -> &str {
    match name {
        "unity" | "unity@project" => lang.pick("Unity", "o Unity"),
        "playmode" => lang.pick("Play Mode", "o Play Mode"),
        "iphone" => lang.pick("the iPhone", "o iPhone"),
        "gpu" => lang.pick("the graphics card", "a placa de vídeo"),
        other => other,
    }
}

const DAY: Moment = 24 * 60 * 60;

/// `until 15:40`, `until Sunday at 15:40`, or how many days when it is more than a week.
fn until(lang: Lang, at: Moment, now: Moment, zone: i32) -> String {
    let (at, now) = (at + Moment::from(zone), now + Moment::from(zone));
    let (day, minutes) = (at.div_euclid(DAY), at.rem_euclid(DAY) / 60);
    let days = day - now.div_euclid(DAY);
    let hour = format!("{}:{:02}", minutes / 60, minutes % 60);
    let hour = lang.pick(hour.clone(), if minutes / 60 == 1 { format!("à {hour}") } else { format!("às {hour}") });
    // The first day of 1970 was a Thursday.
    let weekday = (day + 4).rem_euclid(7) as usize;
    let weekday = lang.pick(
        ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"],
        ["domingo", "segunda", "terça", "quarta", "quinta", "sexta", "sábado"],
    )[weekday];
    match days {
        ..=0 => lang.pick(format!("until {hour}"), format!("até {hour}")),
        1 => lang.pick(format!("until tomorrow at {hour}"), format!("até amanhã {hour}")),
        2..=6 => lang.pick(format!("until {weekday} at {hour}"), format!("até {weekday} {hour}")),
        days => lang.pick(format!("for {days} more days"), format!("por mais {days} dias")),
    }
}

#[cfg(test)]
pub mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use powercrew_core::crew::next::Project;
    use powercrew_core::crew::step::StepKey;
    use powercrew_core::crew::{Commit, Tree, Version, recipe};

    use super::*;

    const BOTH: [Lang; 2] = [Lang::En, Lang::Pt];
    /// 1 January 2027, 00:30 in London, which is still 31 December at 21:30 in Brazil.
    const NOW: Moment = 1_798_763_400;
    const BRAZIL: i32 = -3 * 60 * 60;
    /// Numbers that would be seen if one of them got into a sentence.
    const REEDS: RequestId = 70_001;
    const RAIN: RequestId = 70_002;
    const GONE: RequestId = 70_003;

    fn version() -> Version {
        Version { commit: Commit("c0".into()), tree: Tree("t0".into()) }
    }

    fn request(id: RequestId, title: Option<&str>, work: Work) -> Request {
        Request { title: title.map(str::to_owned), ..Request::new(id, 1, work) }
    }

    fn one_account(id: AccountId, name: &str) -> Account {
        let (windows, rests_until, out, began) = (Vec::new(), None, None, None);
        Account {
            id,
            brand: Brand::Codex,
            name: name.into(),
            share: false,
            windows,
            rests_until,
            out,
            rounds: 0,
            began,
        }
    }

    fn world() -> World {
        let recipe = "version = 1\n[project]\nname = \"Paper Boats\"\n\
                      [steps.play-tests]\nsays = \"Tests in Play Mode\"\ntests = \"PlayMode\"\n\
                      [steps.quick]\nrun = [\"quick\"]\n";
        let recipe = recipe::parse(recipe).unwrap();
        World {
            now: NOW,
            rounds: 2,
            review: true,
            requests: vec![
                request(REEDS, Some("Reeds slow the boats"), Work::Change),
                request(RAIN, Some("Louder rain"), Work::Change),
            ],
            projects: BTreeMap::from([(1, Project { name: "Paper Boats".into(), main: version(), recipe })]),
            accounts: vec![one_account(1, "codex"), one_account(2, "work")],
            lines: BTreeMap::new(),
        }
    }

    fn all_whys() -> Vec<Why> {
        let thing = |name: &str, with| Some(Line::Thing { name: name.into(), with });
        let step = |line| Why::Step { name: "play-tests".into(), line };
        vec![
            Why::Over,
            Why::Quiet,
            Why::Paused,
            Why::You,
            Why::After(REEDS),
            Why::After(GONE),
            Why::Working(Role::Work),
            Why::Working(Role::Review),
            Why::Working(Role::Chat),
            Why::Rounds,
            Why::Account(Some(NOW + 600)),
            Why::Account(None),
            Why::Memory,
            Why::Network,
            step(None),
            step(Some(Line::Memory)),
            step(thing("unity", Some(REEDS))),
            step(thing("unity@project", None)),
            step(thing("playmode", Some(GONE))),
            step(thing("iphone", None)),
            step(thing("gpu", None)),
            Why::Step { name: "quick".into(), line: None },
            Why::Turn(vec![REEDS]),
            Why::Turn(vec![REEDS, RAIN]),
            Why::Turn(vec![REEDS, RAIN, GONE, GONE]),
        ]
    }

    fn all_cards() -> Vec<CardKind> {
        let step = StepKey::new("play-tests", &Tree("t0".into()));
        let files = vec!["Tools/build.sh".to_owned(), "powercrew.toml".to_owned(), "Tools/film.sh".to_owned()];
        let options = vec!["Yes".to_owned(), "No, it only slows down".to_owned()];
        vec![
            CardKind::Question { text: "Should a boat sink?".into(), options, best: Some(1) },
            CardKind::Guarded { files: files.clone(), guard: "g".into() },
            CardKind::Fixes { step: "play-tests".into(), failed: vec!["Boats.UpTheStream".into()] },
            CardKind::Fixes { step: "quick".into(), failed: vec![] },
            CardKind::Reviews { problems: vec!["A boat can leave the stream.".into(), "The duck is gone.".into()] },
            CardKind::Clashes { files },
            CardKind::Cuts,
            CardKind::Stopped,
            CardKind::Account { full: 1, other: 2, until: NOW + 3600 },
            CardKind::Machine { step: step.clone() },
            CardKind::Owner { step },
        ]
    }

    fn result(state: StepState, failed: usize, ran: Option<u32>, of: Option<u32>) -> StepResult {
        let failed = vec!["Boats.Float".to_owned(); failed];
        StepResult { state, failed, note: "error CS1002".into(), tries: 1, ran, of }
    }

    fn all_results() -> Vec<StepResult> {
        let states = [
            StepState::Running,
            StepState::Ok,
            StepState::Fix,
            StepState::Machine,
            StepState::Owner,
            StepState::Waived,
        ];
        let counts = [(None, None), (Some(0), None), (Some(1), Some(1)), (Some(60), Some(208)), (Some(41), Some(41))];
        let each = |state| counts.map(|(ran, of)| [0, 1, 2].map(|failed| result(state, failed, ran, of)));
        states.into_iter().flat_map(each).flatten().collect()
    }

    fn all_accounts() -> Vec<Account> {
        let window = |used, full| Window { name: "week".into(), short: false, used, until: NOW + 3 * DAY, full };
        let fine = one_account(2, "work");
        vec![
            Account { out: Some(Out::SignedOut), ..fine.clone() },
            Account { out: Some(Out::Unfit), ..fine.clone() },
            Account { rests_until: Some(NOW + 60), ..fine.clone() },
            Account { windows: vec![window(91, false)], ..fine.clone() },
            Account { windows: vec![window(5, true)], rounds: 1, ..fine.clone() },
            Account { rounds: 1, ..fine.clone() },
            fine,
        ]
    }

    /// Everything that this file can say in a language, each with where it comes from.
    fn everything(lang: Lang) -> Vec<(String, String)> {
        let (world, mut said) = (world(), Vec::new());
        let works = [Work::Change, Work::Undo(REEDS), Work::Repair("Boats.Float".into()), Work::Chat];
        for work in works {
            let mut one = request(GONE, None, work.clone());
            said.extend(title(lang, &work, "Louder rain").map(|text| (format!("title {work:?}"), text)));
            said.extend(all_whys().iter().map(|each| (format!("{each:?}"), why(lang, each, &one, &world, BRAZIL))));
            for stage in [Stage::Line, Stage::Work, Stage::Check, Stage::Land, Stage::Done, Stage::Dropped] {
                for landed in [None, Some(version())] {
                    (one.stage, one.landed) = (stage, landed);
                    said.push((format!("{stage:?} {work:?}"), super::stage(lang, &one)));
                }
            }
        }
        let file = "Boat.cs".to_owned();
        for each in [Doing::Edits(file.clone()), Doing::Reads(file), Doing::Runs("dotnet".into()), Doing::Searches] {
            said.push((format!("{each:?}"), doing(lang, &each)));
        }
        for each in all_cards() {
            let mut world = world.clone();
            world.requests[0].card = Some(each.clone());
            let view = card(lang, 70_004, &each, &world, BRAZIL);
            said.extend([view.text].into_iter().chain(view.options).map(|text| (format!("{each:?}"), text)));
        }
        for each in all_results() {
            for says in ["", "Film of the change"] {
                let view = step(lang, says, &each, Some(3));
                said.extend([view.name, view.says].map(|text| (format!("{each:?}"), text)));
            }
        }
        for kind in [NoticeKind::NeedsYou, NoticeKind::Ready, NoticeKind::Stopped] {
            for names in [&[][..], &["Louder rain"], &["Louder rain", "Reeds slow the boats"]] {
                let (title, line) = notice(lang, kind, names, None);
                said.extend([title, line].map(|text| (format!("{kind:?} {names:?}"), text)));
            }
        }
        let (title, line) = test_notice(lang);
        said.extend([title, line].map(|text| ("the test notice".into(), text)));
        said.extend(all_accounts().iter().map(|each| (format!("{each:?}"), account(lang, each, NOW, BRAZIL))));
        for color in [Color::Green, Color::Yellow, Color::Orange, Color::Red] {
            said.push((format!("{color:?}"), mac(lang, color).says));
        }
        for each in [No::Gone, No::Answered, No::NotNow, No::Undone(GONE), No::TooMuch] {
            said.push((format!("{each:?}"), no(lang, each).no));
        }
        said
    }

    /// Words that the owner only meets behind "Details".
    pub const FORBIDDEN: [&str; 20] = [
        "branch", "commit", "merge", "pull", "worktree", "session", "token", "round", "lint", "ci", "tree", "job",
        "repo", "ramo", "mesclar", "sessão", "rodada", "git", "login", "null",
    ];

    #[test]
    fn nothing_is_said_in_the_words_of_programmers() {
        for lang in BOTH {
            for (from, text) in everything(lang) {
                // A command is what one types, and it stays as it is.
                let said = text.to_lowercase().replace("powercrew account login", "");
                let words: BTreeSet<&str> = said.split(|letter: char| !letter.is_alphanumeric()).collect();
                let found: Vec<_> = FORBIDDEN.iter().filter(|word| words.contains(**word)).collect();
                assert!(found.is_empty(), "{from}: {text:?} has {found:?}");
                assert!(!text.contains("7000"), "{from}: {text:?} has the number of a request");
            }
        }
    }

    #[test]
    fn every_sentence_is_there_in_both_languages_and_is_short() {
        let (english, portuguese) = (everything(Lang::En), everything(Lang::Pt));
        assert_eq!(english.len(), portuguese.len());
        let names = ["Yes", "No, it only slows down", "Should a boat sink?", "Film of the change"];
        for ((from, english), (_, portuguese)) in english.iter().zip(&portuguese) {
            for text in [english, portuguese] {
                assert!(!text.trim().is_empty() && !text.contains("  ") && text.trim() == text, "{from}: {text:?}");
                assert!(text.chars().count() <= 130, "{from}: {text:?} is long");
            }
            let same = names.contains(&english.as_str()) || *english == "Louder rain, Reeds slow the boats";
            assert_eq!(english == portuguese, same, "{from}: {english:?}");
        }
    }

    #[test]
    fn a_sentence_names_what_it_waits_for() {
        let (world, one) = (world(), request(GONE, None, Work::Change));
        let say = |lang, each: &Why| why(lang, each, &one, &world, BRAZIL);
        let unity =
            |with| Why::Step { name: "play-tests".into(), line: Some(Line::Thing { name: "unity".into(), with }) };
        assert_eq!(say(Lang::En, &unity(Some(REEDS))), "Waiting for Unity, which is with Reeds slow the boats");
        assert_eq!(say(Lang::Pt, &unity(None)), "Esperando o Unity, que está em uso no Mac");
        assert_eq!(say(Lang::En, &unity(Some(GONE))), "Waiting for Unity, which is with another request");
        assert_eq!(say(Lang::Pt, &Why::Turn(vec![REEDS, RAIN])), "Entra depois de Reeds slow the boats e Louder rain");
        assert_eq!(say(Lang::En, &Why::Turn(vec![REEDS, RAIN, GONE])), "Goes in after Reeds slow the boats and 2 more");
        assert_eq!(say(Lang::En, &Why::Step { name: "play-tests".into(), line: None }), "Now: Tests in Play Mode");
        assert_eq!(say(Lang::En, &Why::Step { name: "quick".into(), line: None }), "Now: one of the checks");
    }

    #[test]
    fn a_time_is_that_of_the_wall_of_the_owner() {
        let say = |lang, after| until(lang, NOW + after, NOW, BRAZIL);
        // It is 21:30 on a Thursday there.
        assert_eq!(say(Lang::En, 2 * 60 * 60), "until 23:30");
        assert_eq!(say(Lang::En, 3 * 60 * 60), "until tomorrow at 0:30");
        assert_eq!(say(Lang::Pt, 4 * 60 * 60), "até amanhã à 1:30");
        assert_eq!(say(Lang::Pt, 3 * DAY), "até domingo às 21:30");
        assert_eq!(say(Lang::En, 3 * DAY), "until Sunday at 21:30");
        assert_eq!(say(Lang::Pt, 9 * DAY), "por mais 9 dias");
        assert_eq!(until(Lang::En, NOW + 60, NOW, 0), "until 0:31", "midnight is somewhere else in London");
    }

    #[test]
    fn a_card_has_its_buttons_in_the_order_of_the_rule() {
        let world = world();
        for each in all_cards() {
            let view = card(Lang::En, 9, &each, &world, 0);
            assert_eq!((view.id, view.takes_words), (9, each.takes_words()));
            assert!(view.options.iter().all(|option| option.chars().count() <= 30), "{:?}", view.options);
            if !matches!(each, CardKind::Question { .. }) {
                assert_eq!((view.options.len(), view.best), (each.choices().len(), None), "{each:?}");
            }
        }
        let question = card(Lang::Pt, 9, &all_cards()[0], &world, 0);
        assert_eq!((question.text.as_str(), question.best), ("Should a boat sink?", Some(1)), "as the agent wrote it");
        let account = card(Lang::En, 9, &CardKind::Account { full: 1, other: 2, until: NOW + 3600 }, &world, BRAZIL);
        assert_eq!(account.text, "The account codex is used up until 22:30. Go on with work?");
        assert_eq!(account.options, ["Go on with work", "Wait"]);
    }

    #[test]
    fn a_card_about_a_step_says_what_the_recipe_says() {
        let mut world = world();
        let fixes = CardKind::Fixes { step: "play-tests".into(), failed: vec!["Boats.UpTheStream".into()] };
        world.requests[1].card = Some(fixes.clone());
        let text = card(Lang::En, 9, &fixes, &world, 0).text;
        assert_eq!(text, "I tried 3 times and this still fails: Tests in Play Mode (Boats.UpTheStream). What now?");
    }

    #[test]
    fn a_step_says_how_many_of_the_tests_ran() {
        let say = |state, failed, ran, of| {
            let view = step(Lang::En, "Tests in Play Mode", &result(state, failed, ran, of), Some(312));
            (view.light, view.says)
        };
        let fix = StepState::Fix;
        assert_eq!(say(StepState::Ok, 0, Some(41), Some(41)), (Light::Good, "All 41 tests are fine".into()));
        let fewer = "60 of 208 tests ran, and they are fine";
        assert_eq!(say(StepState::Ok, 0, Some(60), Some(208)), (Light::Good, fewer.into()));
        assert_eq!(say(fix, 1, Some(60), Some(208)), (Light::Bad, "1 of 60 tests failed. There are 208".into()));
        assert_eq!(say(fix, 2, Some(41), Some(41)), (Light::Bad, "2 of 41 tests failed".into()));
        assert_eq!(say(fix, 0, None, None), (Light::Bad, "It failed".into()));
        assert_eq!(say(StepState::Ok, 0, Some(0), None).1, "No test ran", "it is not called fine");
    }

    #[test]
    fn a_notice_carries_the_question_and_never_more_than_fits() {
        let (title, line) = notice(Lang::Pt, NoticeKind::NeedsYou, &["Chuva mais alta"], Some("Quanto mais alta?"));
        assert_eq!((title.as_str(), line.as_str()), ("Chuva mais alta: preciso de você", "Quanto mais alta?"));
        let long = notice(Lang::En, NoticeKind::Stopped, &["Louder rain"], Some(&"ação ".repeat(60))).1;
        assert!(long.chars().count() <= LONGEST_LINE && long.ends_with("ação…"), "{long}");
        let (title, line) = notice(Lang::En, NoticeKind::Ready, &["Louder rain", "Reeds slow the boats"], None);
        assert_eq!((title.as_str(), line.as_str()), ("2 requests ready", "Louder rain, Reeds slow the boats"));
        assert_eq!(notice(Lang::En, NoticeKind::NeedsYou, &[], Some("x")).0, "The Mac needs you");
    }

    #[test]
    fn an_account_says_when_it_is_back_and_what_to_type() {
        let say = |account: &Account| super::account(Lang::En, account, NOW, BRAZIL);
        let said: Vec<String> = all_accounts().iter().map(say).collect();
        assert_eq!(said[0], "Sign in again on the Mac: powercrew account login codex work");
        assert_eq!(said[2], "Resting until 21:31");
        assert_eq!(
            (said[3].as_str(), said[4].as_str()),
            ("Resting until Sunday at 21:30", "Resting until Sunday at 21:30")
        );
        assert_eq!((said[5].as_str(), said[6].as_str()), ("Working", "Free"));
        let old = Window { name: "week".into(), short: false, used: 99, until: NOW - 1, full: true };
        assert_eq!(say(&Account { windows: vec![old], ..one_account(1, "codex") }), "Free", "it was renewed since");
    }
}
