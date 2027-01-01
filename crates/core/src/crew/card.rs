//! Cards: what only the owner can decide.
#![expect(clippy::todo, unused_variables, reason = "the effects are still to be written")]

use serde::{Deserialize, Serialize};

use super::request::Request;
use super::step::StepKey;
use super::{AccountId, Moment};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CardKind {
    /// The agent asks. `best` is the place of the option that it would take, from 0.
    Question { text: String, options: Vec<String>, best: Option<usize> },
    /// The change touches files that decide what runs on this computer. `guard` names exactly this content.
    Guarded { files: Vec<String>, guard: String },
    /// The same step failed too often.
    Fixes { step: String, failed: Vec<String> },
    /// The reviewer still does not agree.
    Reviews { problems: Vec<String> },
    /// Others change the same places all the time.
    Clashes { files: Vec<String> },
    /// Rounds were cut or failed, one after the other.
    Cuts,
    /// The agent ends its turns without saying why.
    Stopped,
    /// Only another account of the same brand has room.
    Account { full: AccountId, other: AccountId, until: Moment },
    /// The step could not run, as often as it was tried.
    Machine { step: StepKey },
    /// The step needs hands: a locked phone, a window that waits for a click.
    Owner { step: StepKey },
}

/// The buttons of a card. Those of a question are its own options.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Allow,
    Again,
    AsItIs,
    WithoutIt,
    OtherAccount,
    Wait,
    GiveUp,
}

impl CardKind {
    /// In the order of the buttons. An answer names one by its place, from 0.
    pub fn choices(&self) -> &'static [Choice] {
        match self {
            CardKind::Question { .. } => &[],
            CardKind::Guarded { .. } => &[Choice::Allow, Choice::GiveUp],
            CardKind::Fixes { .. } | CardKind::Clashes { .. } | CardKind::Cuts | CardKind::Stopped => {
                &[Choice::Again, Choice::GiveUp]
            }
            CardKind::Reviews { .. } => &[Choice::AsItIs, Choice::Again, Choice::GiveUp],
            CardKind::Account { .. } => &[Choice::OtherAccount, Choice::Wait],
            CardKind::Machine { .. } | CardKind::Owner { .. } => &[Choice::Again, Choice::WithoutIt, Choice::GiveUp],
        }
    }

    /// Whether words of the owner answer it. They wait for an account like everybody else.
    pub fn takes_words(&self) -> bool {
        !matches!(self, CardKind::Account { .. })
    }
}

/// What a button changes in the request. All of them close the card and set `tries` back to zero.
///
/// | Choice | Besides |
/// |---|---|
/// | `Allow` | `allowed` is the guard of the card |
/// | `Again` | The result of a `Machine` or `Owner` step is taken out, so that it runs again |
/// | `AsItIs` | `unreviewed` |
/// | `WithoutIt` | The result of the step is `Waived` |
/// | `OtherAccount` | `any_account` |
/// | `Wait` | `later` is the renewal of the account |
/// | `GiveUp` | `Stage::Dropped` |
///
/// The option of a question and written words are not here: they are words of the owner, which close the card, set `tries`
/// back to zero and are unheard.
pub fn choose(request: &mut Request, card: &CardKind, choice: Choice) {
    todo!()
}
