//! When the phone rings. The rule knows times and kinds, and no names.
#![expect(clippy::todo, unused_variables, reason = "the rule is still to be written")]

use serde::{Deserialize, Serialize};

use super::{CardId, Moment, RequestId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    /// A card is open, or an account has to sign in again.
    NeedsYou,
    /// It is in main, and its film is there or is not coming.
    Ready,
    /// It will not go on by itself, or not for more than two hours.
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct News {
    pub kind: NoticeKind,
    /// `None`: it is about the computer or an account.
    pub request: Option<RequestId>,
    pub card: Option<CardId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub quiet: Option<Quiet>,
    /// Seconds to add to a moment to get the time on the wall of the owner.
    pub zone: i32,
}

/// Hours in which nothing rings, in minutes since midnight on the wall of the owner. It can go over midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quiet {
    pub from: u16,
    pub to: u16,
}

/// What was sent, and what the owner is looking at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recent {
    /// The request that is open on a phone, and when that phone last asked for news.
    pub looking: Option<(RequestId, Moment)>,
    /// What was sent in the last day, with its time.
    pub sent: Vec<(News, Moment)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Send,
    /// Ask again at this time, together with all others that are held until then. What was answered, undone or seen in
    /// the meantime is not asked about again.
    Hold(Moment),
    Silent,
}

/// A phone asks for news at least this often while it is looked at.
pub const LOOKING: Moment = 30;
/// Within this time of a `Ready`, the others come together.
pub const TOGETHER: Moment = 10 * 60;

/// - Silent when the owner is looking at that request, and for a card that was sent before.
/// - In the quiet hours everything is held until they end.
/// - `NeedsYou` and `Stopped` are sent at once. A third one of the same request in 30 minutes is held for 15.
/// - The first `Ready` is sent at once. Those of the next ten minutes are held until the ten minutes are over.
pub fn decide(now: Moment, settings: &Settings, recent: &Recent, news: &News) -> Decision {
    todo!()
}
