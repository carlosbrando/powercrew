//! A request of the owner: all that is known about it. What to do next is never stored, because `next` works it out.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::card::CardKind;
use super::round::How;
use super::step::{StepKey, StepResult};
use super::{AccountId, Brand, Change, Commit, Moment, ProjectId, RequestId, Role, Tree, Version};

/// How often each thing may go wrong before the owner is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub fixes: u32,
    pub reviews: u32,
    pub clashes: u32,
    pub cuts: u32,
    pub nudges: u32,
    /// How often a step is started when the computer is to blame.
    pub machine: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { fixes: 3, reviews: 2, clashes: 2, cuts: 3, nudges: 1, machine: 2 }
    }
}

/// What was used up of the limits. An answer of the owner sets all of it back to zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tries {
    /// A step said that the change is wrong.
    pub fixes: u32,
    pub reviews: u32,
    pub clashes: u32,
    /// Cuts in a row. See `How::cuts_after`.
    pub cuts: u32,
    /// The agent stopped without saying why, was silent or took too long, and was told to go on.
    pub nudges: u32,
}

/// What kind of request it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Work {
    Change,
    /// Takes a landed request out again. It has no agent, unless something newer is in the way.
    Undo(RequestId),
    /// Mends a test that fails on main. Goes before the others.
    Repair(String),
    /// The conversation with the manager, one per project. It never lands.
    Chat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Line,
    Work,
    Check,
    Land,
    Done,
    Dropped,
}

impl Stage {
    pub fn is_over(self) -> bool {
        self >= Stage::Done
    }
}

/// The conversation that the next round goes on with. It never leaves its account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Talk {
    pub account: AccountId,
    pub brand: Brand,
    /// The name that the brand gave to it.
    pub session: String,
}

/// The last round, when it is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Last {
    pub role: Role,
    pub how: How,
    /// The agent called `done`.
    pub done: bool,
}

/// What a request waits for by the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Later {
    pub until: Moment,
    pub why: Trouble,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trouble {
    Memory,
    Network,
    /// The owner chose to wait for the account.
    Account,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    pub ok: bool,
    pub problems: Vec<String>,
}

/// A request joined with main.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sum {
    /// The main that it was made with. When main is another one by now, the sum is worth nothing.
    pub main: Commit,
    pub joined: Joined,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Joined {
    Clean {
        version: Version,
        /// Steps that still have to write their files again, because both sides changed what they are made of.
        stale: Vec<String>,
    },
    /// Files that both sides changed in the same place.
    Clash(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: RequestId,
    pub project: ProjectId,
    pub work: Work,
    /// At most five words, given by the agent in its first call.
    pub title: Option<String>,
    pub stage: Stage,
    pub paused: bool,
    /// It begins when this one is over.
    pub after: Option<RequestId>,
    pub has_folder: bool,

    /// The main that its work is built on: the one it began with, or the one it took in after a clash.
    pub base: Option<Version>,
    /// The last snapshot. `None` while nothing was written.
    pub head: Option<Version>,
    /// From `base` to `head`.
    pub changed: Vec<Change>,
    /// What the last snapshot could not take, each with its reason, for the agent.
    pub unsaved: Vec<String>,

    /// Words that no round was given yet.
    pub unheard: bool,
    /// The round that is running.
    pub round: Option<Role>,
    pub last: Option<Last>,
    pub talk: Option<Talk>,
    /// The owner agreed to another account of the same brand.
    pub any_account: bool,
    pub later: Option<Later>,
    /// Rounds in a row that ended for want of network.
    pub setbacks: u32,

    /// A step that the agent called and whose result it was not told yet.
    pub asked: Option<StepKey>,
    pub results: BTreeMap<StepKey, StepResult>,
    /// The guarded files that the owner agreed to. See `Recipe::guard`.
    pub allowed: Option<String>,
    pub verdicts: BTreeMap<Tree, Verdict>,
    /// The owner said that it goes in whatever the reviewer says.
    pub unreviewed: bool,

    pub card: Option<CardKind>,
    pub tries: Tries,

    pub land_at: Option<Moment>,
    pub sum: Option<Sum>,
    pub landed: Option<Version>,
    pub landed_at: Option<Moment>,
}

impl Request {
    /// One that nobody has looked at. Its first words are unheard, unless there is nobody to hear them.
    pub fn new(id: RequestId, project: ProjectId, work: Work) -> Request {
        Request {
            id,
            project,
            unheard: !matches!(work, Work::Undo(_)),
            work,
            title: None,
            stage: Stage::Line,
            paused: false,
            after: None,
            has_folder: false,
            base: None,
            head: None,
            changed: Vec::new(),
            unsaved: Vec::new(),
            round: None,
            last: None,
            talk: None,
            any_account: false,
            later: None,
            setbacks: 0,
            asked: None,
            results: BTreeMap::new(),
            allowed: None,
            verdicts: BTreeMap::new(),
            unreviewed: false,
            card: None,
            tries: Tries::default(),
            land_at: None,
            sum: None,
            landed: None,
            landed_at: None,
        }
    }
}
