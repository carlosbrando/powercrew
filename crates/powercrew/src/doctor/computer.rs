//! The computer: what it is and how it is doing now.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use powercrew_core::classify::{self, Sighting};
use powercrew_core::pressure::{Color, Gauge, Reading};
use powercrew_host::{Disk, Memory, Tree};

use super::{Check, Exam, Group, outside};
use crate::text::{self, Lang, size};

const GROUP: Group = Group::Computer;

/// What this program measured by itself.
#[derive(Clone, Debug, Default)]
pub struct Machine {
    pub memory: Option<Memory>,
    pub disk: Option<Disk>,
    pub hot: Option<bool>,
    pub on_power: Option<bool>,
    pub seen: Vec<Seen>,
}

/// An agent or a heavy program that is open now.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub kind: String,
    /// A person's own window.
    pub window: bool,
    /// It is Codex, for an agent.
    pub codex: bool,
    /// Its memory and that of what it started, except for what is in this list by itself.
    pub used: u64,
}

impl Machine {
    pub fn read(user: &Path) -> Machine {
        Machine {
            memory: powercrew_host::memory().ok(),
            disk: powercrew_host::disk(user).ok(),
            hot: powercrew_host::is_hot(),
            on_power: outside::within(Duration::from_secs(5), powercrew_host::on_power).flatten(),
            seen: Tree::read().map(|tree| look_around(&tree, sighting, footprint)).unwrap_or_default(),
        }
    }

    fn reading(&self) -> Option<Reading> {
        let (memory, disk) = (self.memory?, self.disk.unwrap_or_default());
        Some(Reading {
            ram: memory.ram,
            demand: memory.demand,
            level: memory.level,
            swap: memory.swap,
            disk_free: disk.free,
            disk_total: disk.total,
            hot: self.hot.unwrap_or(false),
        })
    }
}

fn footprint(pid: i32) -> u64 {
    powercrew_host::footprint(pid).unwrap_or(0)
}

/// What a process is, and whether it is only the wrapper of the real program.
fn sighting(pid: i32) -> Option<(Sighting, bool, bool)> {
    let exe = powercrew_host::executable(pid)?;
    let exe = exe.to_str()?;
    if !classify::worth_reading(exe) {
        return None;
    }
    let line = powercrew_host::command_line(pid)?;
    let line: Vec<&str> = line.iter().map(String::as_str).collect();
    let sighting = classify::process(exe, &line)?;
    let wrapper = exe.ends_with("/node") || exe.ends_with("/bun");
    let codex = exe.ends_with("/codex") || (wrapper && line.iter().any(|word| word.ends_with("/codex.js")));
    Some((sighting, codex, wrapper))
}

fn look_around(
    tree: &Tree,
    sighting: impl Fn(i32) -> Option<(Sighting, bool, bool)>,
    footprint: impl Fn(i32) -> u64,
) -> Vec<Seen> {
    let mut found: HashMap<i32, (Sighting, bool, bool)> =
        tree.iter().filter_map(|process| Some((process.pid, sighting(process.pid)?))).collect();
    // Codex from npm is a script that starts the real program. Together they are one agent.
    let inner: Vec<i32> = found
        .keys()
        .copied()
        .filter(|pid| {
            let parent = tree.get(*pid).and_then(|process| found.get(&process.parent));
            parent.is_some_and(|(parent, codex, wrapper)| {
                *wrapper && *codex == found[pid].1 && parent.kind == found[pid].0.kind
            })
        })
        .collect();
    for pid in inner {
        found.remove(&pid);
    }
    let mut used: HashMap<i32, u64> = HashMap::new();
    for process in tree.iter() {
        let mut line = std::iter::once(process.pid).chain(tree.ancestors(process.pid).map(|process| process.pid));
        if let Some(owner) = line.find(|pid| found.contains_key(pid)) {
            *used.entry(owner).or_default() += footprint(process.pid);
        }
    }
    let seen = found.into_iter().map(|(pid, (sighting, codex, _))| Seen {
        kind: sighting.kind,
        window: sighting.window,
        codex,
        used: used.get(&pid).copied().unwrap_or(0),
    });
    seen.collect()
}

pub fn model(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "computer.model");
    // By name: asking for everything would bring identifiers along.
    let answer = exam.ask_system("sysctl", &["-n", "hw.model", "machdep.cpu.brand_string"]);
    let text = answer.as_ref().and_then(|answer| answer.text()).unwrap_or_default();
    let words: Vec<&str> = text.lines().take(2).filter_map(outside::plain).collect();
    Some(if words.is_empty() {
        let said = lang.pick("This computer does not say which model it is.", "O computador não diz o modelo dele.");
        Check::not_checked(GROUP, id, said)
    } else {
        Check::ok(GROUP, id, format!("{}.", words.join(", ")))
    })
}

pub fn system(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "computer.system");
    let answer = exam.ask_system("sw_vers", &["-productVersion"]);
    let version = answer.as_ref().and_then(|answer| answer.text()).and_then(outside::version);
    Some(match version {
        Some(version) => Check::ok(GROUP, id, format!("macOS {version}.")),
        None => Check::not_checked(
            GROUP,
            id,
            lang.pick("The version of macOS could not be read.", "Não deu para ler a versão do macOS."),
        ),
    })
}

pub fn memory(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "computer.memory");
    let Some(memory) = exam.machine().memory else {
        let said =
            lang.pick("The memory of this computer could not be read.", "Não deu para ler a memória do computador.");
        return Some(Check::not_checked(GROUP, id, said));
    };
    let (ram, demand) = (size(lang, memory.ram), size(lang, memory.demand));
    let said = match lang {
        Lang::En => format!("{ram} of memory. The open programs and the system asked for {demand}."),
        Lang::Pt => format!("{ram} de memória. Os programas abertos e o sistema pediram {demand}."),
    };
    Some(Check::ok(GROUP, id, said))
}

pub fn color(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "computer.color");
    let color = match exam.picture() {
        Ok(picture) => picture.color,
        Err(_) => Gauge::default().read(0, &exam.machine().reading()?),
    };
    let name = text::color(lang, color);
    let (english, portuguese) = match color {
        Color::Green => {
            let said = match lang {
                Lang::En => format!("Memory is {name}: it is not running short."),
                Lang::Pt => format!("A memória está no {name}: não está faltando."),
            };
            return Some(Check::ok(GROUP, id, said));
        }
        Color::Yellow if exam.holds() => {
            ("heavy work waits longer to start", "trabalho pesado espera mais para começar")
        }
        Color::Yellow => ("there is little to spare", "há pouca sobra"),
        Color::Orange => ("it is running short", "está faltando"),
        Color::Red => ("it is almost gone", "está quase acabando"),
    };
    let said = match lang {
        Lang::En => format!("Memory is {name}: {english}."),
        Lang::Pt => format!("A memória está no {name}: {portuguese}."),
    };
    let fix = lang.pick(
        "Save your work and close what you are not using: a Unity window, the browser or an agent that is done.",
        "Salve e feche o que não estiver usando: uma janela do Unity, o navegador ou um agente que já acabou.",
    );
    Some(Check::attention(GROUP, id, said, fix))
}

pub fn swap(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "computer.swap");
    let (used, growing) = match exam.picture() {
        Ok(picture) => (picture.reading.swap, picture.swap_growing),
        // One look does not show whether it grows.
        Err(_) => (exam.machine().memory?.swap, false),
    };
    let size = size(lang, used);
    if growing {
        let said = match lang {
            Lang::En => format!("The Mac is using the disk as memory, {size}, and that is growing. It gets slow."),
            Lang::Pt => format!("O Mac está usando o disco como memória, {size}, e isso está crescendo. Fica lento."),
        };
        let fix = lang.pick("Close what you are not using.", "Feche o que não estiver usando.");
        return Some(Check::attention(GROUP, id, said, fix));
    }
    let said = match lang {
        _ if used == 0 => {
            lang.pick("The disk is not being used as memory.", "O disco não está sendo usado como memória.").into()
        }
        Lang::En => format!("{size} of memory went to the disk (swap), and it is not growing."),
        Lang::Pt => format!("{size} de memória foram para o disco (swap), e isso não está crescendo."),
    };
    Some(Check::ok(GROUP, id, said))
}

pub fn disk(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "computer.disk");
    let (Some(disk), Some(limits)) = (exam.machine().disk, exam.limits()) else {
        let said = lang.pick("The disk could not be read.", "Não deu para ler o disco.");
        return Some(Check::not_checked(GROUP, id, said));
    };
    let kinds = exam.settings.kinds();
    let largest = kinds.iter().map(|(_, kind)| kind.disk).max().unwrap_or(0);
    let (free, floor) = (size(lang, disk.free), size(lang, limits.disk_floor));
    let clean = |missing: u64| {
        let missing = size(lang, missing);
        match lang {
            Lang::En => format!(
                "Free at least {missing}. To see what takes the most: Apple menu > System Settings > \
                 General > Storage."
            ),
            Lang::Pt => format!(
                "Libere pelo menos {missing}. Para ver o que mais ocupa: menu Apple > Ajustes do Sistema > \
                 Geral > Armazenamento."
            ),
        }
    };
    Some(if disk.free < limits.disk_floor && !exam.holds() {
        let said = match lang {
            Lang::En => format!(
                "{free} of disk are free, and {floor} should stay free. In the modes `queue` and `full`, heavy work \
                 would not start."
            ),
            Lang::Pt => format!(
                "Há {free} livres no disco, e deviam sobrar {floor}. Nos modos `queue` e `full`, trabalho pesado não \
                 começaria."
            ),
        };
        Check::attention(GROUP, id, said, clean(limits.disk_floor - disk.free))
    } else if disk.free < limits.disk_floor {
        let said = match lang {
            Lang::En => format!("{free} of disk are free, and {floor} have to stay free: heavy work does not start."),
            Lang::Pt => {
                format!("Há {free} livres no disco, e {floor} têm que ficar livres: trabalho pesado não começa.")
            }
        };
        Check::problem(GROUP, id, said, clean(limits.disk_floor - disk.free))
    } else if disk.free < limits.disk_floor.saturating_add(largest) {
        let said = match (lang, exam.holds()) {
            (Lang::En, true) => {
                format!("{free} of disk are free. The largest jobs do not start, because {floor} always stay free.")
            }
            (Lang::En, false) => format!(
                "{free} of disk are free. In the modes `queue` and `full`, the largest jobs would not start, because \
                 {floor} always stay free."
            ),
            (Lang::Pt, true) => format!(
                "Há {free} livres no disco. Os trabalhos maiores não começam, porque {floor} ficam sempre livres."
            ),
            (Lang::Pt, false) => format!(
                "Há {free} livres no disco. Nos modos `queue` e `full`, os trabalhos maiores não começariam, porque \
                 {floor} ficam sempre livres."
            ),
        };
        Check::attention(GROUP, id, said, clean(limits.disk_floor.saturating_add(largest) - disk.free))
    } else {
        let said = match lang {
            Lang::En => format!("{free} of disk are free. {floor} always stay free."),
            Lang::Pt => format!("Há {free} livres no disco. {floor} ficam sempre de reserva."),
        };
        Check::ok(GROUP, id, said)
    })
}

pub fn heat(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "computer.heat");
    let hot = lang.pick("It is so hot that it is slowing itself down.", "Está tão quente que o Mac ficou mais lento.");
    let waits = lang.pick("Heavy work waits until it cools.", "Trabalho pesado espera ele esfriar.");
    Some(match exam.machine().hot {
        Some(false) => Check::ok(GROUP, id, lang.pick("It is not too hot.", "Não está quente demais.")),
        Some(true) => Check::attention(
            GROUP,
            id,
            if exam.holds() { format!("{hot} {waits}") } else { hot.to_owned() },
            lang.pick(
                "Put it on a hard surface, away from the sun, with the vents free.",
                "Deixe o Mac numa superfície dura, longe do sol e com as saídas de ar livres.",
            ),
        ),
        None => Check::not_checked(
            GROUP,
            id,
            lang.pick("This computer does not say whether it is hot.", "O computador não diz se está quente."),
        ),
    })
}

pub fn power(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "computer.power");
    Some(match exam.machine().on_power {
        Some(true) => Check::ok(GROUP, id, lang.pick("It is plugged in.", "Está na tomada.")),
        Some(false) => Check::attention(
            GROUP,
            id,
            lang.pick(
                "It is on battery: it goes to sleep by itself, and everything stops.",
                "Está na bateria: o Mac dorme sozinho e tudo para.",
            ),
            lang.pick("Plug it in.", "Ligue na tomada."),
        ),
        None => Check::not_checked(
            GROUP,
            id,
            lang.pick(
                "This computer does not say whether it is plugged in.",
                "O computador não diz se está na tomada.",
            ),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use powercrew_core::kinds::AGENT;
    use powercrew_host::Process;

    #[test]
    fn everything_open_is_counted_once() {
        let make = |pid, parent| Process { pid, parent, group: 0, user: 0, start: 1, stopped: false, zombie: false };
        // 10 is codex from npm with the real program (11) and a shell (12) below. The shell runs an unattended
        // Editor (13) with a helper (14). 20 is a claude, and 30 is a window of the owner.
        let pairs = [(1, 0), (10, 1), (11, 10), (12, 11), (13, 12), (14, 13), (20, 1), (30, 1), (40, 1)];
        let tree = Tree::new(pairs.map(|(pid, parent)| make(pid, parent)).to_vec());
        let see = |kind: &str, window| Sighting { kind: kind.into(), project: None, window };
        let mut seen = look_around(
            &tree,
            |pid| match pid {
                10 => Some((see(AGENT, false), true, true)),
                11 => Some((see(AGENT, false), true, false)),
                13 => Some((see("unity", false), false, false)),
                20 => Some((see(AGENT, false), false, false)),
                30 => Some((see("unity", true), false, false)),
                _ => None,
            },
            |pid| pid as u64,
        );
        seen.sort_by_key(|seen| seen.used);
        let make = |kind: &str, window, codex, used| Seen { kind: kind.into(), window, codex, used };
        assert_eq!(
            seen,
            [
                make(AGENT, false, false, 20),
                make("unity", false, false, 13 + 14),
                make("unity", true, false, 30),
                make(AGENT, false, true, 10 + 11 + 12),
            ]
        );
    }

    #[test]
    fn this_computer_can_be_measured() {
        let machine = Machine::read(Path::new("/"));
        assert!(machine.memory.is_some() && machine.disk.is_some());
        let reading = machine.reading().unwrap();
        assert!(reading.ram > 0 && reading.demand > 0 && reading.disk_total > 0);
    }
}
