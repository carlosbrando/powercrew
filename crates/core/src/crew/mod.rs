//! The crew: what the owner asks for, the agents that do it, and the way of their work to main.
//!
//! Like the rest of this crate, nothing here reads a clock, a file or a process. Facts come in, decisions go out.

pub mod account;
pub mod api;
pub mod brief;
pub mod card;
pub mod handover;
pub mod heard;
pub mod next;
pub mod note;
pub mod notice;
pub mod recipe;
pub mod request;
pub mod round;
pub mod step;
pub mod tools;

use serde::{Deserialize, Serialize};

use crate::units::GB;

/// Seconds since 1970, by the clock on the wall.
pub type Moment = i64;
/// Seconds during which the computer was awake.
pub type Awake = u32;

pub type ProjectId = i64;
pub type AccountId = i64;
pub type RequestId = i64;
pub type WordId = i64;
pub type RoundId = i64;
pub type StepId = i64;
pub type CardId = i64;
pub type DeviceId = i64;

/// Whose agent it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Brand {
    Claude,
    Codex,
}

/// What an agent is there for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// It writes the change.
    Work,
    /// It reads the change of another and gives a verdict.
    Review,
    /// The manager: it talks with the owner and makes requests.
    Chat,
}

/// The name that git gives to the whole content of a project. What was tested belongs to it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Tree(pub String);

/// The name that git gives to a point of the history. Two of them can have the same tree.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Commit(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Version {
    pub commit: Commit,
    pub tree: Tree,
}

/// A file that is not the same in two versions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    /// The name that git gives to the new content. `None` when the file is gone.
    pub blob: Option<String>,
    /// Lines. `None` when it is not text.
    pub added: Option<u32>,
    pub removed: Option<u32>,
}

/// How many agents work at once when the settings do not say.
pub fn rounds(ram: u64, slack: u64) -> usize {
    (ram.saturating_sub(slack + 12 * GB) / GB).clamp(2, 8) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_larger_computer_has_more_agents_up_to_a_limit() {
        assert_eq!(rounds(8 * GB, 4 * GB), 2);
        assert_eq!(rounds(24 * GB, 5 * GB), 7);
        assert_eq!(rounds(128 * GB, 25 * GB), 8);
    }
}
