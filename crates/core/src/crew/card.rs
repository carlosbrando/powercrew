//! Cards: what only the owner can decide.

use serde::{Deserialize, Serialize};

use super::request::{Later, Request, Stage, Tries, Trouble, Work};
use super::step::{StepKey, StepState};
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
/// | `GiveUp` | `Stage::Dropped`. The conversation with the manager stays, and waits for the next words |
///
/// The option of a question and written words are not here: they are words of the owner, which close the card, set `tries`
/// back to zero and are unheard.
pub fn choose(request: &mut Request, card: &CardKind, choice: Choice) {
    request.card = None;
    request.tries = Tries::default();
    match (choice, card) {
        (Choice::Allow, CardKind::Guarded { guard, .. }) => request.allowed = Some(guard.clone()),
        (Choice::Again, CardKind::Machine { step } | CardKind::Owner { step }) => {
            request.results.remove(step);
        }
        (Choice::WithoutIt, CardKind::Machine { step } | CardKind::Owner { step }) => {
            if let Some(result) = request.results.get_mut(step) {
                result.state = StepState::Waived;
            }
        }
        (Choice::AsItIs, _) => request.unreviewed = true,
        (Choice::OtherAccount, _) => request.any_account = true,
        (Choice::Wait, CardKind::Account { until, .. }) => {
            request.later = Some(Later { until: *until, why: Trouble::Account });
        }
        (Choice::GiveUp, _) if request.work == Work::Chat => request.last = None,
        (Choice::GiveUp, _) => request.stage = Stage::Dropped,
        (Choice::Allow | Choice::Again | Choice::WithoutIt | Choice::Wait, _) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crew::request::Last;
    use crate::crew::round::How;
    use crate::crew::step::StepResult;
    use crate::crew::{Role, Tree};

    fn request(work: Work, card: &CardKind) -> Request {
        let last = Last { role: Role::Work, how: How::Cut, done: false };
        let tries = Tries { fixes: 3, reviews: 2, clashes: 2, cuts: 3, nudges: 1 };
        Request { stage: Stage::Check, last: Some(last), tries, card: Some(card.clone()), ..Request::new(1, 1, work) }
    }

    /// What the button changes, next to what every button changes.
    fn check(card: &CardKind, choice: Choice, change: impl Fn(&mut Request)) {
        assert!(card.choices().contains(&choice));
        let mut after = request(Work::Change, card);
        after.results = results(card);
        let mut expected = after.clone();
        choose(&mut after, card, choice);
        expected.card = None;
        expected.tries = Tries::default();
        change(&mut expected);
        assert_eq!(after, expected, "{choice:?}");
    }

    fn key(name: &str) -> StepKey {
        StepKey::new(name, &Tree("a tree".into()))
    }

    fn results(card: &CardKind) -> std::collections::BTreeMap<StepKey, StepResult> {
        let state = if matches!(card, CardKind::Owner { .. }) { StepState::Owner } else { StepState::Machine };
        let result = StepResult { state, failed: vec![], note: String::new(), tries: 2, ran: None, of: None };
        [(key("film"), result.clone()), (key("tests"), result)].into()
    }

    #[test]
    fn allow_is_for_the_content_on_the_card() {
        let card = CardKind::Guarded { files: vec!["tools/a".into()], guard: "1 tools/a".into() };
        check(&card, Choice::Allow, |request| request.allowed = Some("1 tools/a".into()));
    }

    #[test]
    fn again_takes_out_the_result_of_a_step() {
        for card in [CardKind::Machine { step: key("film") }, CardKind::Owner { step: key("film") }] {
            check(&card, Choice::Again, |request| assert!(request.results.remove(&key("film")).is_some()));
        }
        for card in [CardKind::Cuts, CardKind::Stopped, CardKind::Clashes { files: vec![] }] {
            check(&card, Choice::Again, |_| {});
        }
    }

    #[test]
    fn as_it_is_goes_in_without_the_reviewer() {
        let card = CardKind::Reviews { problems: vec!["slow".into()] };
        check(&card, Choice::AsItIs, |request| request.unreviewed = true);
    }

    #[test]
    fn without_it_waives_that_step_only() {
        for card in [CardKind::Machine { step: key("film") }, CardKind::Owner { step: key("film") }] {
            check(&card, Choice::WithoutIt, |request| {
                request.results.get_mut(&key("film")).unwrap().state = StepState::Waived;
            });
        }
    }

    #[test]
    fn the_owner_moves_to_the_other_account_or_waits() {
        let card = CardKind::Account { full: 1, other: 2, until: 900 };
        check(&card, Choice::OtherAccount, |request| request.any_account = true);
        check(&card, Choice::Wait, |request| request.later = Some(Later { until: 900, why: Trouble::Account }));
    }

    #[test]
    fn giving_up_drops_the_request_but_never_the_manager() {
        check(&CardKind::Cuts, Choice::GiveUp, |request| request.stage = Stage::Dropped);
        let mut chat = request(Work::Chat, &CardKind::Cuts);
        choose(&mut chat, &CardKind::Cuts, Choice::GiveUp);
        assert_eq!((chat.stage, chat.last, chat.card), (Stage::Check, None, None));
    }
}
