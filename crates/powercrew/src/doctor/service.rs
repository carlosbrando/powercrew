//! Is the service there, and can what it says be believed?

use powercrew_core::COMMAND;
use powercrew_core::governor::Mode;
use powercrew_core::pressure::Reading;
use powercrew_core::units::show_time;
use powercrew_host::Memory;

use super::{Check, Exam, Group};
use crate::client::{self, Trouble};
use crate::settings::Settings;
use crate::text::{Lang, size};

const GROUP: Group = Group::Service;

fn restart(lang: Lang) -> &'static str {
    lang.pick(
        "Restart it: `powercrew service stop`, then `powercrew service start`.",
        "Reinicie: `powercrew service stop` e depois `powercrew service start`.",
    )
}

pub fn installed(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "service.installed");
    if exam.places.launch_agent.is_file() {
        let said = lang.pick("The Mac starts the service at every login.", "O Mac liga o serviço a cada login.");
        return Some(Check::ok(GROUP, id, said));
    }
    let fix = lang.pick("Run `powercrew service install`.", "Rode `powercrew service install`.");
    Some(if exam.picture().is_ok() {
        let said = lang.pick(
            "The service is running, but it will not come back by itself after a restart.",
            "O serviço está rodando, mas não volta sozinho depois de reiniciar o Mac.",
        );
        Check::attention(GROUP, id, said, fix)
    } else {
        let said = lang.pick("The service is not installed.", "O serviço não está instalado.");
        Check::problem(GROUP, id, said, fix)
    })
}

pub fn running(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "service.running");
    if exam.home.socket().is_err() {
        let said = lang.pick(
            "The folder in POWERCREW_HOME has a path that is too long, so nobody can talk to the service.",
            "A pasta em POWERCREW_HOME tem um caminho longo demais, e ninguém consegue falar com o serviço.",
        );
        let fix = lang.pick("Choose a folder with a shorter path.", "Escolha uma pasta com um caminho mais curto.");
        return Some(Check::problem(GROUP, id, said, fix));
    }
    Some(match exam.picture() {
        Ok(picture) => {
            let up = show_time(picture.up);
            let said = match lang {
                Lang::En => format!("The service has been running for {up}."),
                Lang::Pt => format!("O serviço está rodando há {up}."),
            };
            Check::ok(GROUP, id, said)
        }
        // The line above says what to do.
        Err(Trouble::Away) if !exam.places.launch_agent.is_file() => {
            let said = lang.pick("Without installing it, it does not run.", "Sem instalar, ele não roda.");
            Check::not_checked(GROUP, id, said)
        }
        Err(Trouble::Away) => {
            let said = lang.pick("The service is not running.", "O serviço não está rodando.");
            let log = exam.show(&exam.home.log());
            let fix = match lang {
                Lang::En => {
                    format!("Run `powercrew service start`. If it stops again, the reason is at the end of `{log}`.")
                }
                Lang::Pt => {
                    format!("Rode `powercrew service start`. Se parar de novo, o motivo está no fim de `{log}`.")
                }
            };
            Check::problem(GROUP, id, said, fix)
        }
        Err(Trouble::Fenced) => Check::attention(
            GROUP,
            id,
            lang.pick(
                "This command is running inside a sandbox that does not let it reach the service. \
                 The service may well be running.",
                "Este comando está dentro de uma área isolada (sandbox) que não deixa falar com o serviço. \
                 O serviço pode estar rodando normalmente.",
            ),
            match lang {
                Lang::En => format!(
                    "Run `{COMMAND} doctor` in the Terminal, outside the agent. For agents to wait their turn, \
                     their sandbox has to allow the socket `{}`.",
                    exam.show(&exam.home.folder().join("service.sock"))
                ),
                Lang::Pt => format!(
                    "Rode `{COMMAND} doctor` no Terminal, fora do agente. Para os agentes esperarem a vez, \
                     o sandbox deles precisa liberar o socket `{}`.",
                    exam.show(&exam.home.folder().join("service.sock"))
                ),
            },
        ),
        Err(Trouble::Slow) => Check::problem(
            GROUP,
            id,
            lang.pick("The service is running and does not answer.", "O serviço está rodando e não responde."),
            restart(lang),
        ),
        // The message is left out: it can repeat what the service was doing.
        Err(Trouble::Failed(_)) => Check::problem(
            GROUP,
            id,
            lang.pick(
                "The service answered something that this version does not understand.",
                "O serviço respondeu algo que esta versão não entende.",
            ),
            restart(lang),
        ),
    })
}

pub fn same_version(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "service.version");
    let picture = exam.picture().as_ref().ok()?;
    let mine = env!("CARGO_PKG_VERSION");
    if picture.version == mine {
        let said = match lang {
            Lang::En => format!("The command and the service are the same version, {mine}."),
            Lang::Pt => format!("O comando e o serviço são da mesma versão, {mine}."),
        };
        return Some(Check::ok(GROUP, id, said));
    }
    let theirs = super::outside::plain(&picture.version).unwrap_or("?");
    let said = match lang {
        Lang::En => format!("The command is version {mine} and the service is {theirs}."),
        Lang::Pt => format!("O comando é da versão {mine} e o serviço é da {theirs}."),
    };
    Some(Check::attention(GROUP, id, said, restart(lang)))
}

pub fn mode(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "service.mode");
    let mode = exam.picture().as_ref().ok()?.mode;
    let wanted = exam.settings.mode;
    if mode != wanted {
        let (mode, wanted) = (mode.name(), wanted.name());
        let said = match lang {
            Lang::En => format!("The settings say mode `{wanted}`, but the service is in mode `{mode}`."),
            Lang::Pt => format!("A configuração diz modo `{wanted}`, mas o serviço está no modo `{mode}`."),
        };
        let fix = match lang {
            Lang::En => format!("Choose one again: `powercrew mode {wanted}`."),
            Lang::Pt => format!("Escolha de novo: `powercrew mode {wanted}`."),
        };
        return Some(Check::attention(GROUP, id, said, fix));
    }
    Some(match mode {
        Mode::Off => Check::attention(
            GROUP,
            id,
            lang.pick(
                "Mode `off`: everything runs as if Powercrew were not there.",
                "Modo `off`: tudo roda como se o Powercrew não existisse.",
            ),
            lang.pick("To have it watch again: `powercrew mode observe`.", "Para voltar: `powercrew mode observe`."),
        ),
        Mode::Observe => Check::ok(
            GROUP,
            id,
            lang.pick(
                "Mode `observe`: it only watches and holds nothing. `powercrew mode queue` turns the line on.",
                "Modo `observe`: só observa, não segura nada. `powercrew mode queue` liga a fila.",
            ),
        ),
        Mode::Queue => Check::ok(
            GROUP,
            id,
            lang.pick(
                "Mode `queue`: heavy work waits its turn. What is running is never touched.",
                "Modo `queue`: trabalho pesado espera a vez. O que já está rodando nunca é mexido.",
            ),
        ),
        Mode::Full => Check::ok(
            GROUP,
            id,
            lang.pick(
                "Mode `full`: heavy work waits its turn, and is paused or ended when memory runs short.",
                "Modo `full`: trabalho pesado espera a vez, e é pausado ou encerrado quando falta memória.",
            ),
        ),
    })
}

pub fn settings_file(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "service.settings");
    // What is wrong was already said when the program started. It is not repeated because it quotes the file.
    if Settings::load(exam.home).is_ok() {
        return Some(Check::ok(GROUP, id, lang.pick("The settings are valid.", "A configuração está correta.")));
    }
    let file = exam.show(&exam.home.settings());
    let said = lang.pick(
        "The settings file has a mistake, so the starting settings are in use.",
        "O arquivo de configuração tem um erro, então valem os ajustes iniciais.",
    );
    let fix = match lang {
        Lang::En => format!("Correct `{file}`, or rename it to start again without it."),
        Lang::Pt => format!("Corrija `{file}`, ou mude o nome dele para começar de novo sem ele."),
    };
    Some(Check::problem(GROUP, id, said, fix))
}

pub fn readings(exam: &Exam) -> Option<Check> {
    let first = &exam.picture().as_ref().ok()?.reading;
    let moves = || {
        // Each look may take a while by itself, so none starts late.
        exam.looks.iter().take_while(|pause| exam.left() > **pause).any(|pause| {
            std::thread::sleep(*pause);
            client::look(exam.home).is_ok_and(|picture| picture.reading != *first)
        })
    };
    let moves = is_possible(first) && moves();
    Some(judge(exam.lang, first, moves, exam.machine().memory.as_ref()))
}

/// Whether a computer could be like this at all.
fn is_possible(reading: &Reading) -> bool {
    reading.ram > 0 && reading.demand > 0 && (1..=100).contains(&reading.level) && reading.disk_total > 0
}

fn judge(lang: Lang, reading: &Reading, moves: bool, measured: Option<&Memory>) -> Check {
    let id = "service.readings";
    if !is_possible(reading) || measured.is_some_and(|measured| measured.ram != reading.ram) {
        let said = lang.pick(
            "The service cannot read the memory of this computer.",
            "O serviço não consegue ler a memória deste computador.",
        );
        return Check::problem(GROUP, id, said, restart(lang));
    }
    // Memory in use changes from one second to the next, even on a computer at rest.
    if !moves {
        let said = lang.pick(
            "The numbers of the service have stopped: they are always the same.",
            "Os números do serviço pararam: são sempre os mesmos.",
        );
        return Check::problem(GROUP, id, said, restart(lang));
    }
    if let Some(measured) = measured
        && measured.demand.abs_diff(reading.demand) > reading.ram / 8
    {
        let (theirs, mine) = (size(lang, reading.demand), size(lang, measured.demand));
        let said = match lang {
            Lang::En => format!("The service counts {theirs} of memory in use, and this check counts {mine}."),
            Lang::Pt => format!("O serviço conta {theirs} de memória em uso, e esta verificação conta {mine}."),
        };
        let fix = lang.pick(
            "Run `powercrew doctor` again. If they still differ, restart the service: `powercrew service stop`, \
             then `powercrew service start`.",
            "Rode `powercrew doctor` de novo. Se continuarem diferentes, reinicie o serviço: \
             `powercrew service stop` e depois `powercrew service start`.",
        );
        return Check::attention(GROUP, id, said, fix);
    }
    let said = lang.pick(
        "The readings of the service are fresh and match this check.",
        "As leituras do serviço são recentes e batem com esta verificação.",
    );
    Check::ok(GROUP, id, said)
}
