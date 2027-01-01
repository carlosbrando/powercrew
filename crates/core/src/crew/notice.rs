//! When the phone rings. The rule knows times and kinds, and no names.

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

/// More than two of one request in this time are too many.
const MANY: Moment = 30 * 60;
/// So long after the second one comes the third.
const APART: Moment = 15 * 60;

/// - Silent when the owner is looking at that request, and for a card that was sent before.
/// - In the quiet hours everything is held until they end.
/// - `NeedsYou` and `Stopped` are sent at once. A third one of the same request in 30 minutes is held until 15 minutes
///   after the second.
/// - The first `Ready` is sent at once. Those of the next ten minutes are held until the ten minutes are over.
pub fn decide(now: Moment, settings: &Settings, recent: &Recent, news: &News) -> Decision {
    let looks = recent.looking.is_some_and(|(request, at)| news.request == Some(request) && now - at <= LOOKING);
    let sent_before = news.card.is_some() && recent.sent.iter().any(|(sent, _)| sent.card == news.card);
    if looks || sent_before {
        return Decision::Silent;
    }
    if let Some(end) = settings.quiet.and_then(|quiet| quiet.end(now, settings.zone)) {
        return Decision::Hold(end);
    }
    let ready = news.kind == NoticeKind::Ready;
    let like_it = |sent: &News| (sent.kind == NoticeKind::Ready) == ready && (ready || sent.request == news.request);
    let times = || recent.sent.iter().filter(|(sent, _)| like_it(sent)).map(|(_, at)| *at);
    let free = match times().max() {
        Some(last) if ready => last + TOGETHER,
        Some(last) if times().filter(|at| now - at < MANY).count() >= 2 => last + APART,
        _ => now,
    };
    if free > now { Decision::Hold(free) } else { Decision::Send }
}

impl Quiet {
    /// When they end, if it is quiet now. The same minute twice means no quiet hours.
    fn end(self, now: Moment, zone: i32) -> Option<Moment> {
        const DAY: Moment = 24 * 60 * 60;
        let second = (now + Moment::from(zone)).rem_euclid(DAY);
        let until = |minute: u16| (Moment::from(minute) * 60 - second).rem_euclid(DAY);
        let (begins, ends) = (until(self.from), until(self.to));
        // Inside of them the end is nearer than the next beginning. A beginning at this second is a whole day away.
        let begins = if begins == 0 { DAY } else { begins };
        (self.from != self.to && ends > 0 && ends < begins).then_some(now + ends)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1970-01-02, 12:00 in Greenwich.
    const NOON: Moment = 36 * 3_600;
    const MINUTE: Moment = 60;

    fn news(kind: NoticeKind, request: RequestId) -> News {
        News { kind, request: Some(request), card: None }
    }

    fn asked(card: CardId) -> News {
        News { card: Some(card), ..news(NoticeKind::NeedsYou, 1) }
    }

    fn after(sent: &[(News, Moment)], news: News, now: Moment) -> Decision {
        decide(now, &Settings::default(), &Recent { looking: None, sent: sent.to_vec() }, &news)
    }

    #[test]
    fn nothing_rings_for_what_the_owner_is_looking_at() {
        let recent = Recent { looking: Some((1, NOON - LOOKING)), sent: vec![] };
        let decide = |now, recent: &Recent, news| decide(now, &Settings::default(), recent, &news);
        assert_eq!(decide(NOON, &recent, news(NoticeKind::Ready, 1)), Decision::Silent);
        assert_eq!(decide(NOON, &recent, news(NoticeKind::Ready, 2)), Decision::Send);
        assert_eq!(decide(NOON + 1, &recent, news(NoticeKind::Ready, 1)), Decision::Send, "the phone was put away");
        let computer = News { kind: NoticeKind::NeedsYou, request: None, card: None };
        assert_eq!(decide(NOON, &recent, computer), Decision::Send);
    }

    #[test]
    fn a_card_rings_once() {
        let sent = [(asked(7), NOON - 20 * 3_600)];
        assert_eq!(after(&sent, asked(7), NOON), Decision::Silent);
        assert_eq!(after(&sent, asked(8), NOON), Decision::Send);
    }

    #[test]
    fn everything_waits_for_the_end_of_the_quiet_hours() {
        let at = |from, to, zone, now| {
            let settings = Settings { quiet: Some(Quiet { from, to }), zone };
            decide(now, &settings, &Recent::default(), &news(NoticeKind::Stopped, 1))
        };
        let (night, morning) = (22 * 60, 7 * 60 + 30);
        let hour = |hour: Moment| NOON + (hour - 12) * 3_600;
        let wakes = Decision::Hold(hour(24 + 7) + 30 * MINUTE);
        assert_eq!(at(night, morning, 0, hour(22)), wakes);
        assert_eq!(at(night, morning, 0, hour(24 + 1)), wakes);
        assert_eq!(at(night, morning, 0, hour(22) - 1), Decision::Send);
        assert_eq!(at(night, morning, 0, hour(24 + 7) + 30 * MINUTE), Decision::Send);
        assert_eq!(at(night, morning, -3 * 3_600, hour(22)), Decision::Send, "19:00 on the wall");
        assert_eq!(at(13 * 60, 14 * 60, 3_600, NOON), Decision::Hold(hour(13)));
        assert_eq!(at(9 * 60, 9 * 60, 0, hour(9)), Decision::Send);
    }

    #[test]
    fn the_third_question_of_a_request_waits() {
        let sent = [(asked(1), NOON), (news(NoticeKind::Stopped, 1), NOON + 2 * MINUTE)];
        assert_eq!(after(&sent[..1], asked(3), NOON + 1), Decision::Send);
        let until = NOON + 17 * MINUTE;
        assert_eq!(after(&sent, asked(3), NOON + 3 * MINUTE), Decision::Hold(until));
        assert_eq!(after(&sent, asked(3), until), Decision::Send, "it is not held a second time");
        assert_eq!(after(&sent, News { request: Some(2), ..asked(3) }, NOON + 3 * MINUTE), Decision::Send);
        assert_eq!(after(&sent, news(NoticeKind::Ready, 1), NOON + 3 * MINUTE), Decision::Send);
    }

    #[test]
    fn what_is_ready_within_ten_minutes_comes_together() {
        let ready = |request| news(NoticeKind::Ready, request);
        let sent = [(ready(1), NOON)];
        assert_eq!(after(&[], ready(1), NOON), Decision::Send);
        assert_eq!(after(&sent, ready(2), NOON + 1), Decision::Hold(NOON + TOGETHER));
        assert_eq!(after(&sent, ready(3), NOON + 9 * MINUTE), Decision::Hold(NOON + TOGETHER));
        assert_eq!(after(&sent, ready(3), NOON + TOGETHER), Decision::Send);
        assert_eq!(after(&sent, asked(1), NOON + 1), Decision::Send);
    }
}
