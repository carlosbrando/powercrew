//! What stops the work when nobody is near the computer.

use powercrew_core::governor::Mode;

use super::outside::Answer;
use super::{Check, Exam, Group};

const GROUP: Group = Group::StayingUp;

pub fn awake(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "up.awake");
    if !exam.settings.keep_awake {
        let said = lang.pick(
            "The Mac may fall asleep during work, because `keep_awake` is off in the settings.",
            "O Mac pode dormir no meio do trabalho, porque `keep_awake` está desligado na configuração.",
        );
        let file = exam.show(&exam.home.settings());
        let fix = match lang {
            crate::text::Lang::En => format!("Write `keep_awake = true` in `{file}`."),
            crate::text::Lang::Pt => format!("Escreva `keep_awake = true` em `{file}`."),
        };
        return Some(Check::attention(GROUP, id, said, fix));
    }
    Some(match exam.mode() {
        Some(Mode::Off) => {
            let said = lang.pick(
                "In the mode `off` nothing keeps the Mac awake: it may fall asleep during work.",
                "No modo `off`, nada mantém o Mac acordado: ele pode dormir no meio do trabalho.",
            );
            let fix = lang.pick(
                "Any other mode keeps it awake while it is plugged in: `powercrew mode observe`.",
                "Qualquer outro modo mantém ele acordado na tomada: `powercrew mode observe`.",
            );
            Check::attention(GROUP, id, said, fix)
        }
        // What the service has may not be what we have, when there is a mistake in the file.
        Some(_) if !exam.settings.broken => {
            let said = lang.pick(
                "While it is plugged in, the service keeps the Mac awake.",
                "Enquanto está na tomada, o serviço mantém o Mac acordado.",
            );
            Check::ok(GROUP, id, said)
        }
        _ => {
            let said = lang.pick(
                "It is not known whether something keeps the Mac awake.",
                "Não dá para saber se algo mantém o Mac acordado.",
            );
            Check::not_checked(GROUP, id, said)
        }
    })
}

pub fn lid(exam: &Exam) -> Option<Check> {
    let said = exam.lang.pick(
        "On a MacBook, closing the lid without a monitor puts it to sleep, and everything stops.",
        "Num MacBook, fechar a tampa sem um monitor ligado faz o Mac dormir, e tudo para.",
    );
    Some(Check::ok(GROUP, "up.lid", said))
}

pub fn filevault(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "up.filevault");
    let answer = exam.ask_system("fdesetup", &["status"]);
    let text = answer.as_ref().and_then(Answer::text).unwrap_or_default();
    Some(if text.contains("FileVault is On") {
        let said = lang.pick(
            "The disk is protected by FileVault. After a restart nothing runs until somebody types the password.",
            "O disco está protegido pelo FileVault. Depois de reiniciar, nada roda até alguém digitar a senha.",
        );
        let fix = lang.pick(
            "Keep it on: it protects your files. After a restart, log in on the Mac once and the service comes back.",
            "Deixe ligado: ele protege os seus arquivos. Depois de reiniciar, faça login no Mac uma vez e o serviço \
             volta.",
        );
        Check::attention(GROUP, id, said, fix)
    } else if text.contains("FileVault is Off") {
        let said = lang.pick(
            "FileVault is off. After a restart, the service comes back when somebody logs in.",
            "O FileVault está desligado. Depois de reiniciar, o serviço volta quando alguém faz login.",
        );
        Check::ok(GROUP, id, said)
    } else {
        let said = lang.pick("FileVault did not say whether it is on.", "O FileVault não disse se está ligado.");
        Check::not_checked(GROUP, id, said)
    })
}

pub fn updates(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "up.updates");
    let list = "/Library/Preferences/com.apple.SoftwareUpdate";
    let answer = exam.ask_system("defaults", &["read", list, "AutomaticallyInstallMacOSUpdates"]);
    Some(match answer.as_ref().and_then(Answer::plain_line) {
        Some("1") => Check::attention(
            GROUP,
            id,
            lang.pick(
                "macOS installs its updates by itself, and restarts the Mac to do it, usually at night. \
                 The service only comes back after somebody logs in.",
                "O macOS instala atualizações sozinho e reinicia o Mac para isso, em geral de madrugada. \
                 O serviço só volta depois que alguém faz login.",
            ),
            lang.pick(
                "To choose the moment yourself: System Settings > General > Software Update > (i) next to \
                 Automatic updates > turn off \"Install macOS updates\".",
                "Para escolher a hora: Ajustes do Sistema > Geral > Atualização de Software > (i) ao lado de \
                 Atualizações Automáticas > desligue \"Instalar atualizações do macOS\".",
            ),
        ),
        Some("0") => Check::ok(
            GROUP,
            id,
            lang.pick("macOS does not restart by itself to update.", "O macOS não reinicia sozinho para atualizar."),
        ),
        // The setting does not exist until somebody changes it.
        _ => Check::not_checked(
            GROUP,
            id,
            lang.pick(
                "macOS does not say whether it installs updates by itself.",
                "O macOS não diz se instala atualizações sozinho.",
            ),
        ),
    })
}
