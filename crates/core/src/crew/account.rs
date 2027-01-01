//! The accounts of the owner, and which one works next.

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
    let home = wish.stays.and_then(|id| accounts.iter().find(|account| account.id == id));
    let full = home.filter(|home| home.room().is_none_or(|room| room > now));
    if let Some(home) = home.filter(|_| full.is_none()) {
        return if home.start() <= Some(now) { Pick::Use(home.id) } else { Pick::Wait(home.start()) };
    }
    let may = |account: &Account| {
        home.is_none_or(|home| home.brand != account.brand || home.id == account.id || account.share || wish.any)
    };
    let best = |among: &dyn Fn(&Account) -> bool| {
        let ready = accounts.iter().filter(|one| among(one) && one.start().is_some_and(|start| start <= now));
        ready.max_by(|one, other| one.compare(other, now)).map(|account| account.id)
    };
    if let Some(id) = best(&|one| may(one) && wish.rather_not != Some(one.brand)).or_else(|| best(&may)) {
        return Pick::Use(id);
    }
    // One that signed out is not back at any time, so there is nothing to choose between.
    let back = full.and_then(|full| Some((full.id, full.room()?)));
    match (back, best(&|_| true)) {
        (Some((full, until)), Some(other)) => Pick::Ask { full, other, until },
        _ => Pick::Wait(accounts.iter().filter(|one| may(one) || back.is_some()).filter_map(Account::start).min()),
    }
}

impl Window {
    fn is_full(&self) -> bool {
        self.full || self.used >= if self.short { SHORT_IS_FULL } else { LONG_IS_FULL }
    }

    fn score(&self, now: Moment) -> f64 {
        let hours = (self.until - now) as f64 / 3_600.0;
        f64::from(100_u8.saturating_sub(self.used)) / if self.short { hours.max(1.0) } else { hours }
    }
}

impl Account {
    /// Since when or from when on it has room. `None`: not before the owner does something.
    fn room(&self) -> Option<Moment> {
        let full = self.windows.iter().filter(|window| window.is_full()).map(|window| window.until);
        self.out.is_none().then(|| full.chain(self.rests_until).max().unwrap_or(Moment::MIN))
    }

    /// The same, with the distance between two rounds of Codex, which is no reason to leave a conversation.
    fn start(&self) -> Option<Moment> {
        let apart = self.began.filter(|_| self.brand == Brand::Codex).map(|began| began + CODEX_APART);
        self.room().map(|room| room.max(apart.unwrap_or(Moment::MIN)))
    }

    /// The greater one goes first.
    fn compare(&self, other: &Account, now: Moment) -> std::cmp::Ordering {
        let worth = |account: &Account| {
            let scores = account.windows.iter().filter(|window| window.until > now).map(|window| window.score(now));
            let smallest = scores.reduce(f64::min);
            (smallest.is_some(), smallest.unwrap_or(1.0) / f64::from(1 + account.rounds))
        };
        let (one, two) = (worth(self), worth(other));
        one.0.cmp(&two.0).then(one.1.total_cmp(&two.1)).then(other.id.cmp(&self.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Moment = 3_600;
    const NOW: Moment = 1_000_000;

    fn window(short: bool, used: u8, hours: Moment) -> Window {
        let name = if short { "short" } else { "long" };
        Window { name: name.to_owned(), short, used, until: NOW + hours * HOUR, full: false }
    }

    fn account(id: AccountId, brand: Brand, windows: &[Window]) -> Account {
        Account {
            id,
            brand,
            name: format!("account {id}"),
            share: false,
            windows: windows.to_vec(),
            rests_until: None,
            out: None,
            rounds: 0,
            began: None,
        }
    }

    fn claude(id: AccountId, windows: &[Window]) -> Account {
        account(id, Brand::Claude, windows)
    }

    fn codex(id: AccountId, windows: &[Window]) -> Account {
        account(id, Brand::Codex, windows)
    }

    fn free(accounts: &[Account]) -> Pick {
        pick(accounts, &Wish::default(), NOW)
    }

    fn stays(accounts: &[Account], id: AccountId) -> Pick {
        pick(accounts, &Wish { stays: Some(id), ..Wish::default() }, NOW)
    }

    #[test]
    fn what_is_renewed_soon_is_used_first() {
        let late = claude(1, &[window(false, 50, 100)]);
        let soon = claude(2, &[window(false, 50, 10)]);
        assert_eq!(free(&[late.clone(), soon.clone()]), Pick::Use(2));
        let busy = Account { rounds: 9, ..soon.clone() };
        assert_eq!(free(&[busy, late.clone()]), Pick::Use(1), "9 rounds share what is left");
        let tight = claude(3, &[window(false, 50, 10), window(true, 79, 200)]);
        assert_eq!(free(&[tight, late.clone()]), Pick::Use(1), "the smallest of its windows counts");
        assert_eq!(free(&[claude(7, &late.windows), late]), Pick::Use(1), "then the lowest number");
    }

    #[test]
    fn a_short_window_counts_for_an_hour() {
        let mut ends = window(true, 70, 1);
        ends.until = NOW + 60;
        assert_eq!(free(&[claude(1, &[ends]), claude(2, &[window(true, 60, 1)])]), Pick::Use(2));
    }

    #[test]
    fn an_account_that_nobody_could_read_goes_last_and_is_not_full() {
        let unknown = claude(1, &[]);
        assert_eq!(free(&[unknown.clone(), codex(2, &[window(false, 89, 100)])]), Pick::Use(2));
        assert_eq!(free(std::slice::from_ref(&unknown)), Pick::Use(1));
        let busy = Account { rounds: 1, ..unknown };
        assert_eq!(free(&[busy, codex(2, &[])]), Pick::Use(2));
    }

    #[test]
    fn full_resting_and_out_accounts_do_not_count() {
        let short = claude(1, &[window(true, 80, 2), window(false, 0, 50)]);
        let long = claude(2, &[window(true, 0, 1), window(false, 90, 30)]);
        let refused = claude(3, &[Window { full: true, ..window(false, 10, 40) }]);
        let rests = Account { rests_until: Some(NOW + 60), ..claude(4, &[]) };
        let out = Account { out: Some(Out::SignedOut), ..claude(5, &[]) };
        assert_eq!(free(&[short.clone(), long, refused, out.clone()]), Pick::Wait(Some(NOW + 2 * HOUR)));
        assert_eq!(free(&[short.clone(), rests]), Pick::Wait(Some(NOW + 60)));
        assert_eq!(free(&[out]), Pick::Wait(None));
        assert_eq!(pick(&[short], &Wish::default(), NOW + 2 * HOUR), Pick::Use(1), "it is renewed");
        assert_eq!(free(&[]), Pick::Wait(None));
    }

    #[test]
    fn a_conversation_stays_and_moves_to_another_brand_by_itself() {
        let poor = claude(1, &[window(true, 79, 5)]);
        let rich = codex(2, &[window(true, 0, 1)]);
        assert_eq!(stays(&[poor.clone(), rich.clone()], 1), Pick::Use(1));
        let full = claude(1, &[window(true, 80, 5)]);
        assert_eq!(stays(&[full.clone(), rich], 1), Pick::Use(2));
    }

    #[test]
    fn another_account_of_the_same_brand_needs_a_yes() {
        let full = claude(1, &[window(true, 95, 3)]);
        let other = claude(2, &[window(true, 0, 1)]);
        let both = [full.clone(), other.clone()];
        assert_eq!(stays(&both, 1), Pick::Ask { full: 1, other: 2, until: NOW + 3 * HOUR });
        assert_eq!(pick(&both, &Wish { stays: Some(1), any: true, ..Wish::default() }, NOW), Pick::Use(2));
        assert_eq!(stays(&[full.clone(), Account { share: true, ..other.clone() }], 1), Pick::Use(2));
        let later = Account { rests_until: Some(NOW + HOUR), ..other.clone() };
        assert_eq!(stays(&[full.clone(), later.clone()], 1), Pick::Wait(Some(NOW + HOUR)), "then there is a question");
        let out = Account { out: Some(Out::SignedOut), ..full };
        assert_eq!(stays(&[out.clone(), other], 1), Pick::Wait(None));
        assert_eq!(stays(&[out.clone(), later], 1), Pick::Wait(None), "nothing would change then");
        let tired = Account { rests_until: Some(NOW + 5), ..codex(3, &[]) };
        assert_eq!(stays(&[out, tired], 1), Pick::Wait(Some(NOW + 5)));
    }

    #[test]
    fn a_reviewer_is_of_another_brand_when_one_has_room() {
        let wish = Wish { rather_not: Some(Brand::Claude), ..Wish::default() };
        let author = claude(1, &[window(true, 0, 1)]);
        let other = codex(2, &[window(true, 79, 5)]);
        assert_eq!(pick(&[author.clone(), other.clone()], &wish, NOW), Pick::Use(2));
        let resting = Account { rests_until: Some(NOW + 5), ..other };
        assert_eq!(pick(&[author, resting], &wish, NOW), Pick::Use(1));
    }

    #[test]
    fn two_rounds_of_one_codex_account_begin_apart() {
        let busy = Account { began: Some(NOW - 4), rounds: 1, ..codex(1, &[]) };
        assert_eq!(free(std::slice::from_ref(&busy)), Pick::Wait(Some(NOW + 6)));
        assert_eq!(free(&[busy.clone(), claude(2, &[])]), Pick::Use(2));
        assert_eq!(stays(&[busy.clone(), claude(2, &[])], 1), Pick::Wait(Some(NOW + 6)), "no reason to move");
        assert_eq!(pick(&[busy], &Wish::default(), NOW + 6), Pick::Use(1));
        let claude = Account { began: Some(NOW - 4), ..claude(2, &[]) };
        assert_eq!(free(&[claude]), Pick::Use(2));
    }
}
