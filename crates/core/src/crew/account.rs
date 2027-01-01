//! The accounts of the owner, and which one works next.
#![expect(clippy::todo, unused_variables, reason = "the choice is still to be written")]

use serde::{Deserialize, Serialize};

use super::{AccountId, Brand, Moment};

/// A part of a plan that fills up and is renewed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    /// As the brand calls it. A new reading takes the place of the one with the same name.
    pub name: String,
    /// The one of a few hours. All others are long.
    pub short: bool,
    /// In percent.
    pub used: u8,
    /// When it is renewed. What was read before that says nothing after it.
    pub until: Moment,
    /// The brand refused work because of it, whatever `used` says.
    pub full: bool,
}

/// Why an account does not work until the owner does something.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Out {
    SignedOut,
    /// It would be billed, or its rounds have no sandbox.
    Unfit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    pub brand: Brand,
    pub name: String,
    /// A request may move here from another account of the same brand without asking.
    pub share: bool,
    /// Empty: nobody could read them. Such an account goes last, and it is not full.
    pub windows: Vec<Window>,
    pub rests_until: Option<Moment>,
    pub out: Option<Out>,
    /// How many rounds it has now.
    pub rounds: u32,
    /// When the last one began.
    pub began: Option<Moment>,
}

/// What a round asks of an account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wish {
    /// The one that has the conversation. It is kept while it is not full.
    pub stays: Option<AccountId>,
    /// Another brand is better, when one has room. A reviewer should not be of the brand of the author.
    pub rather_not: Option<Brand>,
    /// The owner said that any account will do, also one of the same brand that is not shared.
    pub any: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Use(AccountId),
    /// `None`: nothing will change before the owner does something.
    Wait(Option<Moment>),
    /// Only `other` has room, and the owner has to agree to it. `full` is back at `until`.
    Ask {
        full: AccountId,
        other: AccountId,
        until: Moment,
    },
}

/// From here on a window counts as full, to leave something for the owner.
pub const SHORT_IS_FULL: u8 = 80;
pub const LONG_IS_FULL: u8 = 90;
/// Two rounds of one Codex account begin at least this far apart, because both may renew the same login.
pub const CODEX_APART: Moment = 10;

/// Chooses the account for a round.
///
/// Resting, out and full accounts do not count. The score of a window is `(100 - used) / hours until it is renewed`, where
/// a short one counts for at least one hour. That of an account is the smallest of its windows, divided by one plus its
/// rounds. The highest wins, then the lowest number. Another brand needs no permission, another account of the same brand
/// needs `share` or `any`.
pub fn pick(accounts: &[Account], wish: &Wish, now: Moment) -> Pick {
    todo!()
}
