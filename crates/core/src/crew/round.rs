//! How a round of an agent ends, and what counts as a try.

use serde::{Deserialize, Serialize};

use super::{Awake, Moment, Role};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "how", rename_all = "snake_case")]
pub enum How {
    /// The agent ended its turn. Whether it is ready is another question.
    Finished,
    /// The plan of the account is used up.
    Limit { until: Option<Moment> },
    /// The account has to sign in again.
    SignedOut,
    /// It did not start the way we asked: it would have been billed, or there was no sandbox. It was stopped at once.
    Unfit,
    /// The conversation is too long to go on.
    TooLong,
    /// The conversation is not there any more.
    Gone,
    /// No network, or the other side has too much to do.
    Network,
    /// There was no memory for it, or it was ended to free some.
    Memory,
    /// The owner stopped it, with a pause or with words that could not wait.
    Stopped,
    /// It said nothing for too long.
    Silent,
    /// It worked for longer than a round may take.
    Overtime,
    /// The computer was started again, or Powercrew was.
    Restarted,
    /// It is gone and nobody knows why. Ending well without an answer is the same.
    Cut,
    /// It gave up for a reason that we do not know. So did a reviewer that left without a verdict.
    Failed,
}

/// Work that counts as progress between two cuts.
const PROGRESS: Awake = 5 * 60;

impl How {
    /// Whether the request may be to blame. All the rest uses up no try.
    pub fn is_a_try(self) -> bool {
        matches!(self, How::Cut | How::Failed)
    }

    /// The number of cuts in a row after this round. A long round that was cut begins a new row, unless it was a review,
    /// which leaves nothing behind.
    pub fn cuts_after(self, cuts: u32, role: Role, worked: Awake) -> u32 {
        match self {
            How::Finished => 0,
            _ if self.is_a_try() && role != Role::Review && worked >= PROGRESS => 1,
            _ if self.is_a_try() => cuts + 1,
            _ => cuts,
        }
    }
}

/// How long to wait after this many rounds in a row without network. `None`: this account has to rest for
/// `REST_AFTER_NETWORK`, and another one may try.
pub fn wait_after(setbacks: u32) -> Option<Moment> {
    match setbacks {
        0 | 1 => Some(30),
        2 => Some(2 * 60),
        3 => Some(10 * 60),
        _ => None,
    }
}

pub const REST_AFTER_NETWORK: Moment = 15 * 60;
pub const WAIT_FOR_MEMORY: Moment = 30;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crew::request::Limits;

    #[test]
    fn only_what_may_be_its_fault_is_a_try() {
        let mut cuts = 0;
        for how in [How::Cut, How::Network, How::Memory, How::Limit { until: None }, How::Restarted, How::Stopped] {
            cuts = how.cuts_after(cuts, Role::Work, 10);
        }
        assert_eq!(cuts, 1);
        cuts = How::Failed.cuts_after(cuts, Role::Work, 10);
        assert_eq!(How::Cut.cuts_after(cuts, Role::Work, 10), Limits::default().cuts);
        assert_eq!(How::Finished.cuts_after(cuts, Role::Work, 10), 0);
    }

    #[test]
    fn a_cut_after_five_minutes_of_work_begins_a_new_row() {
        assert_eq!(How::Cut.cuts_after(2, Role::Work, 300), 1);
        assert_eq!(How::Cut.cuts_after(2, Role::Work, 299), 3);
        assert_eq!(How::Failed.cuts_after(2, Role::Review, 900), 3, "a review saves nothing");
    }

    #[test]
    fn a_row_without_network_ends_with_a_rest() {
        assert_eq!([1, 2, 3, 4].map(wait_after), [Some(30), Some(120), Some(600), None]);
    }
}
