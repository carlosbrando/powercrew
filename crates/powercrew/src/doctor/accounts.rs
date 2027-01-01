//! Whether the agents are signed in. Only yes or no: who, with which plan and until when is nobody's business.
//!
//! Is it safe to ask while other sessions use the same account? Both are documented to only say it and to answer by
//! their exit code (<https://code.claude.com/docs/en/cli-reference>, `codex login status` in
//! <https://learn.chatgpt.com/docs/developer-commands>). Neither page promises that a login about to expire is left
//! alone, and a renewal cut short could end it for everybody, so that was looked at closely:
//! - Claude Code 2.1.358, with an expired login and every request recorded, never asked for a new one and left the saved
//!   one as it was. Its sessions also take turns to renew
//!   (<https://code.claude.com/docs/en/troubleshoot-install>).
//! - Codex reads what is saved and prints the kind of login (`run_login_status` in its source). The renewal belongs to
//!   `AuthManager`, which it does not start for a saved login.
//!
//! The keys are taken out of the environment (`KEYS`). A key wins over the saved login in Claude Code, so with one
//! this would answer about the key. This command is often run by an agent, whose environment can hold a key or a token
//! that the owner's other agents never see, while the saved login is the one they share.

use std::path::Path;

use super::outside::Answer;
use super::tools::{ask_tool, locate};
use super::{Check, Exam, Group};
use crate::text::Lang;

const GROUP: Group = Group::Accounts;

struct Account<'a> {
    id: &'static str,
    title: &'static str,
    program: &'static str,
    asks: &'static [&'static str],
    sign_in: &'static str,
    /// Exists once it was opened. Before that, asking would create its settings.
    memory: &'a Path,
    /// The shell of the owner gives it a key.
    has_key: bool,
}

pub fn claude(exam: &Exam) -> Option<Check> {
    let account = Account {
        id: "accounts.claude",
        title: "Claude Code",
        program: "claude",
        asks: &["auth", "status"],
        sign_in: "claude auth login",
        memory: &exam.places.claude,
        has_key: exam.login()?.has_key,
    };
    check(exam, &account)
}

pub fn codex(exam: &Exam) -> Option<Check> {
    let account = Account {
        id: "accounts.codex",
        title: "Codex",
        program: "codex",
        asks: &["login", "status"],
        sign_in: "codex login",
        memory: &exam.places.codex,
        // Codex does not take a key from the shell without being told to.
        has_key: false,
    };
    check(exam, &account)
}

/// Says nothing about a program that is not there: the tools already do.
fn check(exam: &Exam, account: &Account) -> Option<Check> {
    let (lang, id, title) = (exam.lang, account.id, account.title);
    let place = locate(exam, account.program)?;
    let not_signed_in = || {
        let said = match lang {
            Lang::En => format!("{title}: not signed in."),
            Lang::Pt => format!("{title}: sem conta conectada."),
        };
        let fix = match lang {
            Lang::En => format!("Run `{}` in the Terminal of the Mac and follow the browser.", account.sign_in),
            Lang::Pt => format!("Rode `{}` no Terminal do Mac e siga o navegador.", account.sign_in),
        };
        Check::attention(GROUP, id, said, fix)
    };
    let with_key = || {
        let said = match lang {
            Lang::En => format!("{title}: it uses the key that your shell gives it."),
            Lang::Pt => format!("{title}: usa a chave que o seu terminal passa para ele."),
        };
        Check::ok(GROUP, id, said)
    };
    if !account.memory.exists() {
        return Some(if account.has_key { with_key() } else { not_signed_in() });
    }
    Some(match ask_tool(exam, &place.path, account.asks) {
        Answer::Said { code: Some(0), .. } => {
            let said = match lang {
                Lang::En => format!("{title}: signed in."),
                Lang::Pt => format!("{title}: conta conectada."),
            };
            Check::ok(GROUP, id, said)
        }
        Answer::Said { code: Some(1), .. } if account.has_key => with_key(),
        Answer::Said { code: Some(1), .. } => not_signed_in(),
        _ => {
            let said = match lang {
                Lang::En => format!("{title}: it did not say whether it is signed in."),
                Lang::Pt => format!("{title}: ele não disse se há uma conta conectada."),
            };
            Check::not_checked(GROUP, id, said)
        }
    })
}
