//! What fits here, asked of the same rules that decide for real.

use std::collections::BTreeMap;

use powercrew_core::governor::{Action, Block, Governor, Limits, Mode, Request};
use powercrew_core::kinds::{AGENT, Kinds, claim};
use powercrew_core::pressure::Reading;
use powercrew_core::units::{GB, Size};
use serde::Serialize;

use super::{Check, Exam, Group};
use crate::text::{Lang, size};

const GROUP: Group = Group::Fits;

/// The kinds a game is made with, in the order of the table.
const WORK: [&str; 3] = ["unity", "iphone", "blender"];
/// The programs whose windows a person keeps open.
const WINDOWS: [&str; 3] = ["unity", "playmode", "blender"];
/// Counting stops here: past this, memory is not what limits.
const MANY: u32 = 50;

/// What is open and stays open while work runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Load {
    ram: u64,
    /// The memory of the system, of the owner's programs and of the agents that were not opened through us.
    background: u64,
    /// The part of it that the owner's own Unity and Blender windows use.
    windows: u64,
    /// How many of those are Unity.
    editors: usize,
    has_blender: bool,
    /// What each agent adds to that. Those in the background add nothing.
    agents: Vec<u64>,
}

/// How much of a kind of work fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "fit", rename_all = "snake_case")]
pub enum Fit {
    /// This many at the same time.
    Together { count: u32 },
    /// One, while nothing else heavy runs.
    Alone,
    /// None, until this much memory is given back.
    Missing { bytes: u64 },
    /// None, because the programs that are open hold all there are of something other than memory.
    Taken,
    /// It is larger than the most that this computer can give to one job.
    Never { most: u64 },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Row {
    pub kind: &'static str,
    /// The memory set aside for one.
    pub memory: u64,
    pub now: Fit,
    /// With the owner's Unity and Blender windows closed. `None` when there are none.
    pub windows_closed: Option<Fit>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Fits {
    pub ram: u64,
    /// What is in use and stays in use while work runs.
    pub background: u64,
    /// What always stays free.
    pub slack: u64,
    pub rows: Vec<Row>,
    #[serde(skip)]
    load: Load,
}

impl Load {
    /// Unattended work is left out: it ends by itself, and the next one takes its place.
    fn read(exam: &Exam) -> Option<Load> {
        let seen: Vec<(&str, u64, bool)>;
        let mut agents = Vec::new();
        let (ram, total) = match exam.picture() {
            Ok(picture) => {
                seen = picture.outside.iter().map(|view| (view.kind.as_str(), view.used, view.window)).collect();
                // The same as the service does, so that both say the same about what is free.
                agents.extend(picture.jobs.iter().filter(|job| job.agent).map(|job| job.reserve.max(job.used)));
                (picture.reading.ram, picture.background)
            }
            Err(_) => {
                let machine = exam.machine();
                seen = machine.seen.iter().map(|seen| (seen.kind.as_str(), seen.used, seen.window)).collect();
                (machine.memory?.ram, machine.memory?.demand)
            }
        };
        let unattended: u64 =
            seen.iter().filter(|(kind, _, window)| !window && *kind != AGENT).map(|(_, used, _)| used).sum();
        let windows: Vec<_> = seen.iter().filter(|(kind, _, window)| *window && WINDOWS.contains(kind)).collect();
        let background = total.saturating_sub(unattended);
        agents.extend(seen.iter().filter(|(kind, ..)| *kind == AGENT).map(|_| 0));
        Some(Load {
            ram,
            background,
            windows: windows.iter().map(|(_, used, _)| used).sum::<u64>().min(background),
            editors: windows.iter().filter(|(kind, ..)| *kind != "blender").count(),
            has_blender: windows.iter().any(|(kind, ..)| *kind == "blender"),
            agents,
        })
    }

    fn without_windows(&self) -> Load {
        Load { background: self.background - self.windows, windows: 0, editors: 0, has_blender: false, ..self.clone() }
    }
}

impl Fits {
    pub fn of(exam: &Exam) -> Option<Fits> {
        let load = Load::read(exam)?;
        (load.ram > 0).then_some(())?;
        Some(Fits::new(&exam.limits()?, &exam.settings.kinds(), load))
    }

    fn new(limits: &Limits, kinds: &Kinds, load: Load) -> Fits {
        let has_windows = load.editors > 0 || load.has_blender;
        let closed = load.without_windows();
        let rows = [AGENT].iter().chain(&WORK).map(|&kind| Row {
            kind,
            memory: kinds.get(kind).memory,
            now: try_out(limits, kinds, &load, kind),
            windows_closed: has_windows.then(|| try_out(limits, kinds, &closed, kind)),
        });
        let background = load.background + load.agents.iter().sum::<u64>();
        Fits { ram: load.ram, background, slack: limits.slack, rows: rows.collect(), load }
    }

    fn row(&self, kind: &str) -> &Row {
        self.rows.iter().find(|row| row.kind == kind).expect("every kind of the table has a row")
    }

    pub fn table(&self, lang: Lang) -> String {
        let label = |row: &Row| {
            let name = match row.kind {
                AGENT => lang.pick("more agents", "agentes a mais"),
                "unity" => lang.pick("Unity test or build", "teste ou build do Unity"),
                "iphone" => lang.pick("iPhone build", "build de iPhone"),
                _ => lang.pick("Blender render", "render do Blender"),
            };
            format!("{name} ({})", size(lang, row.memory))
        };
        let titles =
            [String::new(), lang.pick("with what is open", "com o que está aberto").into(), self.closed_title(lang)];
        let mut lines = vec![titles];
        lines.extend(self.rows.iter().map(|row| {
            let closed = row.windows_closed.map(|fit| fit.short(lang, row.kind)).unwrap_or_default();
            [label(row), row.now.short(lang, row.kind), closed]
        }));
        let width = |column: usize| lines.iter().map(|line| line[column].chars().count()).max().unwrap_or(0);
        let (first, second) = (width(0), width(1));
        let mut text = String::from("\n");
        for [name, now, closed] in &lines {
            let line = format!("  {name:first$}   {now:second$}   {closed}");
            text += line.trim_end();
            text.push('\n');
        }
        text
    }

    /// The owner's windows, in a sentence.
    fn windows(&self, lang: Lang) -> Option<&'static str> {
        match (self.load.editors > 0, self.load.has_blender) {
            (true, true) => Some(lang.pick("your Unity and your Blender", "o seu Unity e o seu Blender")),
            (true, false) => Some(lang.pick("your Unity", "o seu Unity")),
            (false, true) => Some(lang.pick("your Blender", "o seu Blender")),
            (false, false) => None,
        }
    }

    fn has_both(&self) -> bool {
        self.load.editors > 0 && self.load.has_blender
    }

    fn closed_title(&self, lang: Lang) -> String {
        match (self.windows(lang), lang) {
            (None, _) => String::new(),
            (Some(names), Lang::En) => format!("with {names} closed"),
            (Some(names), Lang::Pt) => format!("com {names} {}", if self.has_both() { "fechados" } else { "fechado" }),
        }
    }
}

impl Fit {
    fn is_some(self) -> bool {
        matches!(self, Fit::Together { .. } | Fit::Alone)
    }

    fn short(self, lang: Lang, kind: &str) -> String {
        match (self, lang) {
            (Fit::Together { count }, Lang::En) if count >= MANY => "as many as you want".into(),
            (Fit::Together { count }, Lang::Pt) if count >= MANY => "quantos quiser".into(),
            (Fit::Together { count }, _) if kind == AGENT => count.to_string(),
            (Fit::Together { count: 1 }, _) => lang.pick("one at a time", "um por vez").into(),
            (Fit::Together { count }, Lang::En) => format!("{count} together"),
            (Fit::Together { count }, Lang::Pt) => format!("{count} juntos"),
            (Fit::Alone, _) => lang.pick("only by itself", "só sozinho").into(),
            (Fit::Missing { bytes }, Lang::En) => format!("no, {} are missing", size(lang, bytes)),
            (Fit::Missing { bytes }, Lang::Pt) => format!("não, faltam {}", size(lang, bytes)),
            (Fit::Taken, _) if kind == AGENT => lang.pick("no, at your limit", "não, já no seu limite").into(),
            (Fit::Taken, _) => lang.pick("no, all seats taken", "não, vagas ocupadas").into(),
            (Fit::Never { .. }, _) => lang.pick("never", "nunca").into(),
        }
    }
}

/// Starts one after the other on a computer that exists only here, until one does not start.
fn try_out(limits: &Limits, kinds: &Kinds, load: &Load, name: &str) -> Fit {
    let mut governor = Governor::new(limits.clone(), Mode::Queue, 1);
    // Pressure and disk have lines of their own. This is about room, so everything else is at its best.
    let reading =
        Reading { ram: load.ram, demand: load.background, level: 100, disk_free: u64::MAX, ..Reading::default() };
    governor.read(0, reading, &BTreeMap::new(), vec!["unity".to_owned(); load.editors]);
    for &memory in &load.agents {
        governor.take_in(0, None, Request { kind: AGENT.to_owned(), memory, agent: true, ..Request::default() }, true);
    }
    let kind = kinds.get(name);
    let mut count = 0;
    while count < MANY {
        // An agent is let in whenever the computer is not short of memory, so the room for its work is asked here.
        if kind.agent && governor.free() < kind.memory {
            let wanted = governor.background() + governor.committed() + limits.slack + kind.memory;
            return if count > 0 {
                Fit::Together { count }
            } else {
                Fit::Missing { bytes: wanted.saturating_sub(load.ram) }
            };
        }
        let project = format!("/{count}");
        let job = governor.enter(
            0,
            Request {
                kind: name.to_owned(),
                memory: kind.memory,
                claims: kind.needs.iter().map(|need| claim(need, Some(&project))).collect(),
                agent: kind.agent,
                ..Request::default()
            },
        );
        let refusal = governor.decide(0).into_iter().find_map(|action| match action {
            Action::Refuse(id, block) if id == job => Some(block),
            _ => None,
        });
        let block = refusal.or_else(|| governor.job(job).and_then(|job| job.block.clone()));
        match block {
            None if governor.job(job).is_some_and(|job| job.alone) => return Fit::Alone,
            None => count += 1,
            Some(_) if count > 0 => return Fit::Together { count },
            Some(Block::NeverFits { most, .. }) => return Fit::Never { most },
            Some(Block::TooBig { missing, .. }) => return Fit::Missing { bytes: missing },
            Some(_) => return Fit::Taken,
        }
    }
    Fit::Together { count }
}

pub fn room(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "fits.room");
    let Some(fits) = Fits::of(exam) else {
        let said = lang.pick(
            "Without the memory of this computer there is nothing to compare with.",
            "Sem ler a memória do computador, não dá para saber o que cabe.",
        );
        return Some(Check::not_checked(GROUP, id, said));
    };
    let left = fits.ram.saturating_sub(fits.slack).saturating_sub(fits.background);
    let free = exam.picture().as_ref().map_or(left, |picture| picture.free);
    let text = |bytes| size(lang, bytes);
    let (ram, background, slack) = (text(fits.ram), text(fits.background), text(fits.slack));
    let used = match lang {
        Lang::En => format!("Of {ram}, {background} are for your programs, the agents and the system"),
        Lang::Pt => format!("De {ram}, {background} são dos seus programas, dos agentes e do sistema"),
    };
    let rest = match (left, lang) {
        (0, Lang::En) => format!("{slack} should stay free. Nothing is left for heavy work."),
        (0, Lang::Pt) => format!("{slack} deviam ficar de folga. Não sobra nada para trabalho pesado."),
        (_, Lang::En) => format!("{slack} always stay free. {} are left for heavy work.", text(left)),
        (_, Lang::Pt) => format!("{slack} ficam sempre de folga. Sobram {} para trabalho pesado.", text(left)),
    };
    let now = match lang {
        _ if text(free) == text(left) => String::new(),
        Lang::En => format!(" With the work that is running, {} are free now.", text(free)),
        Lang::Pt => format!(" Com o trabalho que está rodando, {} estão livres agora.", text(free)),
    };
    Some(Check::ok(GROUP, id, format!("{used}{}{rest}{now}", lang.pick(", and ", ", e "))))
}

/// What the table means for the day, in one sentence.
pub fn consequence(exam: &Exam) -> Option<Check> {
    let fits = Fits::of(exam)?;
    Some(judge(exam.lang, &fits))
}

fn judge(lang: Lang, fits: &Fits) -> Check {
    let id = "fits.consequence";
    let row = fits.row("unity");
    let when = match (fits.windows(lang), lang) {
        (None, _) => lang.pick("With what is open now", "Com o que está aberto agora").to_owned(),
        (Some(names), Lang::En) => format!("With {names} open"),
        (Some(names), Lang::Pt) => format!("Com {names} {}", if fits.has_both() { "abertos" } else { "aberto" }),
    };
    let closed = match fits.has_both() {
        true => lang.pick("with them closed", "com eles fechados"),
        false => lang.pick("with it closed", "com ele fechado"),
    };
    let tests = match (row.now, lang) {
        (Fit::Together { count: 1 }, Lang::En) => "one Unity test fits at a time".to_owned(),
        (Fit::Together { count: 1 }, Lang::Pt) => "cabe um teste do Unity por vez".to_owned(),
        (Fit::Together { count }, Lang::En) => format!("{count} Unity tests fit at the same time"),
        (Fit::Together { count }, Lang::Pt) => format!("cabem {count} testes do Unity ao mesmo tempo"),
        (Fit::Alone, Lang::En) => "a Unity test only fits while nothing else heavy runs".to_owned(),
        (Fit::Alone, Lang::Pt) => "um teste do Unity só cabe se nada mais pesado estiver rodando".to_owned(),
        (_, Lang::En) => "no Unity test fits".to_owned(),
        (_, Lang::Pt) => "não cabe nenhum teste do Unity".to_owned(),
    };
    let more = match (row.windows_closed, lang) {
        (Some(fit), _) if fit == row.now => String::new(),
        (Some(Fit::Together { count: 1 }), Lang::En) => format!("; {closed}, one at a time does"),
        (Some(Fit::Together { count: 1 }), Lang::Pt) => format!("; {closed}, cabe um por vez"),
        (Some(Fit::Together { count }), Lang::En) => format!("; {closed}, {count} do"),
        (Some(Fit::Together { count }), Lang::Pt) => format!("; {closed}, cabem {count}"),
        (Some(Fit::Alone), Lang::En) => format!("; {closed}, one does, by itself"),
        (Some(Fit::Alone), Lang::Pt) => format!("; {closed}, cabe um, sozinho"),
        _ => String::new(),
    };
    let said = format!("{when}, {tests}{more}.");
    match remedy(lang, fits) {
        Some(fix) => Check::attention(GROUP, id, said, fix),
        None => Check::ok(GROUP, id, said),
    }
}

/// What to do about the first kind of work that does not fit.
fn remedy(lang: Lang, fits: &Fits) -> Option<String> {
    let row = WORK.map(|kind| fits.row(kind)).into_iter().find(|row| !row.now.is_some())?;
    let work = match row.kind {
        "unity" => lang.pick("a Unity test", "um teste do Unity"),
        "iphone" => lang.pick("an iPhone build", "um build de iPhone"),
        _ => lang.pick("a Blender render", "um render do Blender"),
    };
    let windows = fits.windows(lang).unwrap_or_default();
    Some(match (row.now, lang) {
        (Fit::Never { most }, Lang::En) => format!(
            "The forecast for {work} is {}, and this computer can only give {} to one job. If yours uses less than \
             that, say so: `powercrew run --memory {} -- ...`, with your command in the place of the dots.",
            size(lang, row.memory),
            size(lang, most),
            Size(most / GB * GB)
        ),
        (Fit::Never { most }, Lang::Pt) => format!(
            "A previsão para {work} é de {}, e este computador só consegue dar {} a um trabalho. Se o seu usa menos do \
             que isso, avise: `powercrew run --memory {} -- ...`, com o seu comando no lugar dos pontos.",
            size(lang, row.memory),
            size(lang, most),
            Size(most / GB * GB)
        ),
        (_, Lang::En) if row.windows_closed.is_some_and(Fit::is_some) => {
            format!("For {work} to fit, save your work and close {windows}.")
        }
        (_, Lang::Pt) if row.windows_closed.is_some_and(Fit::is_some) => {
            format!("Para caber {work}, salve o seu trabalho e feche {windows}.")
        }
        (Fit::Missing { bytes }, Lang::En) => {
            format!(
                "For {work} to fit, close the browser, agents that are done or other programs until {} are free.",
                size(lang, bytes)
            )
        }
        (Fit::Missing { bytes }, Lang::Pt) => {
            format!(
                "Para caber {work}, feche o navegador, agentes que já acabaram ou outros programas até liberar {}.",
                size(lang, bytes)
            )
        }
        (_, Lang::En) => format!("For {work} to fit, close one of the programs that are open."),
        (_, Lang::Pt) => format!("Para caber {work}, feche um dos programas que estão abertos."),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    fn fits(ram: u64, background: u64, windows: u64, editors: usize) -> Fits {
        let settings = Settings::default();
        let load = Load {
            ram: ram * GB,
            background: background * GB,
            windows: windows * GB,
            editors,
            has_blender: false,
            agents: vec![],
        };
        Fits::new(&settings.limits(ram * GB, 1000 * GB), &settings.kinds(), load)
    }

    fn now(fits: &Fits) -> [Fit; 4] {
        [AGENT, "unity", "iphone", "blender"].map(|kind| fits.row(kind).now)
    }

    #[test]
    fn a_large_computer_takes_several_and_the_one_of_a_kind_things_one_at_a_time() {
        // 64 GB: 12.8 stay free and 31.2 are left.
        let fits = fits(64, 20, 0, 0);
        let one = Fit::Together { count: 1 };
        assert_eq!(now(&fits), [Fit::Together { count: 31 }, Fit::Together { count: 3 }, one, one]);
        assert!(fits.rows.iter().all(|row| row.windows_closed.is_none()));
        assert!(!fits.table(Lang::En).contains("closed"));
        let check = judge(Lang::En, &fits);
        assert_eq!(check.said, "With what is open now, 3 Unity tests fit at the same time.");
        assert_eq!((check.state, check.fix), (super::super::State::Ok, None));
    }

    #[test]
    fn the_owners_editor_takes_memory_and_a_seat() {
        // 48 GB: 9.6 stay free. With 24 in use 14.4 are left; with the Editor closed, 22.4.
        let fits = fits(48, 24, 8, 1);
        assert_eq!(fits.row("unity").now, Fit::Together { count: 1 });
        assert_eq!(fits.row("unity").windows_closed, Some(Fit::Together { count: 2 }));
        assert_eq!(
            judge(Lang::Pt, &fits).said,
            "Com o seu Unity aberto, cabe um teste do Unity por vez; com ele fechado, cabem 2."
        );
        let table = fits.table(Lang::Pt);
        assert!(table.contains("com o seu Unity fechado") && table.contains("um por vez"), "{table}");
    }

    #[test]
    fn a_small_computer_says_what_fits_only_alone_and_what_never_does() {
        // 16 GB: 4 stay free, or 2 for one that runs alone.
        let fits = fits(16, 6, 0, 0);
        assert_eq!(
            now(&fits),
            [Fit::Together { count: 6 }, Fit::Alone, Fit::Missing { bytes: 4 * GB }, Fit::Together { count: 1 }]
        );
        let check = judge(Lang::Pt, &fits);
        assert_eq!(
            check.said,
            "Com o que está aberto agora, um teste do Unity só cabe se nada mais pesado estiver rodando."
        );
        assert_eq!(
            check.fix.unwrap(),
            "Para caber um build de iPhone, feche o navegador, agentes que já acabaram ou outros programas até liberar 4,0 GB."
        );
        let tiny = self::fits(8, 3, 0, 0);
        assert_eq!(tiny.row("unity").now, Fit::Never { most: 6 * GB });
        let fix = judge(Lang::Pt, &tiny).fix.unwrap();
        assert!(fix.contains("só consegue dar 6,0 GB") && fix.contains("`powercrew run --memory 6GB -- ...`"), "{fix}");
    }

    #[test]
    fn open_agents_take_what_was_set_aside_for_them() {
        // 24 GB: 4.8 stay free, or 2.4 for one that runs alone.
        let mut load = fits(24, 8, 0, 0).load;
        load.agents = vec![GB; 5];
        let settings = Settings::default();
        let fits = Fits::new(&settings.limits(24 * GB, 1000 * GB), &settings.kinds(), load);
        assert_eq!(fits.background, 13 * GB);
        assert_eq!(fits.row("unity").now, Fit::Alone);
        assert_eq!(fits.row(AGENT).now, Fit::Together { count: 6 });
    }

    #[test]
    fn what_is_missing_has_no_limit() {
        // 24 GB: 4.8 stay free, and the programs use 6 more than what is left.
        assert_eq!(fits(24, 25, 0, 0).row(AGENT).now, Fit::Missing { bytes: 25 * GB + GB - (24 * GB - 24 * GB / 5) });
    }

    #[test]
    fn closing_the_editor_is_the_advice_when_it_helps() {
        let fits = fits(24, 16, 8, 1);
        assert_eq!(fits.row("unity").now, Fit::Missing { bytes: 2 * GB + 2 * GB / 5 });
        assert_eq!(fits.row("unity").windows_closed, Some(Fit::Together { count: 1 }));
        let check = judge(Lang::En, &fits);
        assert_eq!(check.fix.unwrap(), "For a Unity test to fit, save your work and close your Unity.");
        assert_eq!(check.said, "With your Unity open, no Unity test fits; with it closed, one at a time does.");
    }

    #[test]
    fn what_is_missing_can_be_more_than_the_work_needs() {
        // 36 GB: 32.4 can be used by one that runs alone, and 34 are in use.
        let fits = fits(36, 34, 0, 0);
        assert_eq!(fits.row("unity").now.short(Lang::En, "unity"), "no, 9.6 GB are missing");
    }

    #[test]
    fn three_open_editors_leave_no_seat() {
        let fits = fits(256, 40, 30, 3);
        assert_eq!(fits.row("unity").now, Fit::Taken);
        assert!(fits.table(Lang::Pt).contains("vagas ocupadas"));
        assert_eq!(fits.row(AGENT).now, Fit::Together { count: MANY });
    }

    #[test]
    fn the_limits_of_the_owner_count() {
        let mut settings = Settings::default();
        settings.limits.agents = Some(2);
        settings.limits.capacity.insert("unity".into(), 1);
        let with = |agents| {
            let agents = vec![0; agents];
            let load = Load { ram: 64 * GB, background: 20 * GB, windows: 0, editors: 0, has_blender: false, agents };
            Fits::new(&settings.limits(64 * GB, 1000 * GB), &settings.kinds(), load)
        };
        assert_eq!(with(0).row("unity").now, Fit::Together { count: 1 });
        assert_eq!(with(0).row(AGENT).now, Fit::Together { count: 2 });
        assert_eq!(with(1).row(AGENT).now, Fit::Together { count: 1 });
        assert_eq!(with(2).row(AGENT).now, Fit::Taken);
    }

    #[test]
    fn programs_read_the_same_thing() {
        let json = serde_json::to_value(fits(48, 24, 8, 1)).unwrap();
        assert_eq!(json["rows"][1]["kind"], "unity");
        assert_eq!(json["rows"][1]["now"]["fit"], "together");
        assert_eq!(json["rows"][1]["windows_closed"]["count"], 2);
        assert!(json.get("load").is_none());
    }
}
