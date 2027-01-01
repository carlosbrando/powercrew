//! Every sentence of the crew for the owner, in both languages and in the owner's words. Never here: branch, commit, merge,
//! pull request, worktree, session, token, round, lint, CI.
#![expect(clippy::todo, unused_variables, reason = "the texts are still to be written")]

use powercrew_core::crew::account::Account;
use powercrew_core::crew::api::{CardView, Mac, StepView};
use powercrew_core::crew::card::CardKind;
use powercrew_core::crew::heard::Doing;
use powercrew_core::crew::next::{Why, World};
use powercrew_core::crew::notice::NoticeKind;
use powercrew_core::crew::request::Request;
use powercrew_core::crew::step::StepResult;
use powercrew_core::crew::{CardId, Moment, RequestId};
use powercrew_core::pressure::Color;

use super::web::Refusal;
use crate::text::Lang;

/// What the title of a request is before the agent gives one: the first five words.
pub fn first_words(text: &str) -> String {
    text.split_whitespace().take(5).collect::<Vec<_>>().join(" ")
}

/// Why a request waits or what it does. The names of other requests are in `world`. Times are on the wall of the owner:
/// `zone` is what to add to a moment.
pub fn why(lang: Lang, why: &Why, request: &Request, world: &World, zone: i32) -> String {
    todo!()
}

/// What a request is at while the service has something to do for it, and how it ended: it is in, nothing changed, or it
/// was given up.
pub fn stage(lang: Lang, request: &Request) -> String {
    todo!()
}

pub fn doing(lang: Lang, doing: &Doing) -> String {
    todo!()
}

/// The text and the buttons. Those of `CardKind::choices` are in their order.
pub fn card(lang: Lang, id: CardId, card: &CardKind, world: &World, zone: i32) -> CardView {
    todo!()
}

/// `says` is the sentence of the recipe. Includes how many of the tests ran.
pub fn step(lang: Lang, says: &str, result: &StepResult, took: Option<u32>) -> StepView {
    todo!()
}

/// The title and the line below it. `names` are those of the requests, `line` the question or the reason.
pub fn notice(lang: Lang, kind: NoticeKind, names: &[&str], line: Option<&str>) -> (String, String) {
    todo!()
}

pub fn account(lang: Lang, account: &Account, now: Moment, zone: i32) -> String {
    todo!()
}

/// The line about the computer. Accounts and devices are added by whoever asks.
pub fn mac(lang: Lang, memory: Color) -> Mac {
    todo!()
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
    todo!()
}
