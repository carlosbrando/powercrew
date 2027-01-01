//! The one rule: what to do next with a request, from all that is known. Nobody writes down what comes next, so nothing
//! can be lost between two steps.
#![expect(clippy::todo, unused_variables, reason = "the rule is still to be written")]

use std::collections::BTreeMap;

use super::account::Account;
use super::card::CardKind;
use super::note::Note;
use super::recipe::Recipe;
use super::request::{Request, Stage};
use super::step::StepKey;
use super::{AccountId, Moment, ProjectId, RequestId, Role, Tree, Version};

/// Everything that the rule looks at besides the request.
#[derive(Clone, Debug)]
pub struct World {
    pub now: Moment,
    /// How many agents may work at once. The conversation with the owner does not count and is never held for it.
    pub rounds: usize,
    /// Whether another agent reads each change.
    pub review: bool,
    /// Every request for which there is something left to do, repairs first and then by number. One that is not here is
    /// over.
    pub requests: Vec<Request>,
    pub projects: BTreeMap<ProjectId, Project>,
    pub accounts: Vec<Account>,
    /// Steps of these requests stand in line.
    pub lines: BTreeMap<RequestId, Line>,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub name: String,
    pub main: Version,
    /// The one on main. While that one has a mistake, the last one without.
    pub recipe: Recipe,
}

/// What a step in line waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Memory,
    /// A thing that exists once, such as `unity`.
    Thing {
        name: String,
        /// `None`: something that is not the crew's has it.
        with: Option<RequestId>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Nothing(Why),
    /// Make its folder, from `base` or from what was taken over.
    Folder,
    /// Save and remove its folder, and have nothing more to do with it.
    Clean,
    /// Begin a round with all unheard words. Without any, the agent goes on with what was cut. Begins `Stage::Work` if
    /// the role is `Work`, and closes an open card about an account.
    Round {
        role: Role,
        account: AccountId,
    },
    Stage(Stage),
    /// Leave a word of the service for the agent and go back to `Stage::Work`. Uses up one try, if one is named. What is
    /// told is forgotten: `asked` for `Note::StepOver`, `unsaved` for `Note::Unsaved`, the sum for a clash.
    Tell(Option<Count>, Note),
    Card(CardKind),
    /// Run it, or run it again if it has a result.
    Step(StepKey),
    /// Join it with main. First look whether main has it already, and then it is done. An undo without a `head` is taken
    /// out of main instead.
    Sum,
    /// Put the files that this step wrote into the sum. The step ran on the sum and was fine.
    Make(String),
    /// Push the sum. Each of the `broken` tests fails on main too and gets a repair, unless it has one.
    Push {
        broken: Vec<String>,
    },
}

/// What is counted in `Tries`. Cuts are counted when a round ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Count {
    Fixes,
    Reviews,
    Clashes,
    Nudges,
}

/// Why nothing is done. Each of them is a sentence for the owner.
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// There is nothing left to do.
    Over,
    /// A conversation in which it is the owner's turn.
    Quiet,
    Paused,
    /// A card is open.
    You,
    After(RequestId),
    Working(Role),
    /// As many agents work as may.
    Rounds,
    /// `None`: until the owner does something about the accounts.
    Account(Option<Moment>),
    Memory,
    Network,
    Step {
        name: String,
        /// `None` while it runs.
        line: Option<Line>,
    },
    /// These land first.
    Turn(Vec<RequestId>),
}

/// What the results of a step on one content mean.
#[derive(Clone, Debug, PartialEq)]
pub enum Judged {
    /// It does not stop this request. The `broken` tests fail on main too.
    Ok { broken: Vec<String> },
    /// This has to run before anybody can say.
    Run(StepKey),
    /// This is running.
    Wait(StepKey),
    /// The change is wrong. `failed` is empty when nobody knows which tests.
    Fix { key: StepKey, failed: Vec<String> },
    /// The computer is wrong.
    Machine(StepKey),
    /// Only the owner can go on.
    Owner(StepKey),
}

/// What to do next with a request.
///
/// It asks in this order: is it over? does a round run? is it paused? is a card open? does it wait by the clock? is it
/// still in line? are there unheard words? was a step asked for? how did the last round end? and then `Check` and `Land`.
/// What it promises:
///
/// - Unheard words come before checking and landing, so nothing lands over a message of the owner.
/// - Every request that is not over gets something to do, or a reason whose end somebody can name.
/// - Nothing is pushed unless every step of `[request] checks` and `[land] checks` whose `when` touches it was fine on
///   exactly the tree of the sum, and the sum was made with the main of now.
/// - No step runs while a guarded file waits for the yes of the owner.
/// - In each project one request lands at a time: repairs first, then by `land_at`. One that is paused or has a card steps
///   aside. One that has landed keeps the lane while `[land] after` runs, for at most `AFTER_LANDING`.
/// - Nothing that ends by itself opens a card, and no card is opened before its limit in `Limits` is used up.
/// - An undo that no agent touched goes from `Line` to `Land` at once.
pub fn next(request: &Request, world: &World) -> Do {
    todo!()
}

/// How long the lane waits for what runs after a landing, such as a film.
pub const AFTER_LANDING: Moment = 5 * 60;

/// What a step says about a request on this content.
///
/// A test that fails runs again alone. If it passes, it comes and goes and stops nobody. If it fails again, it runs on
/// `main`, when there is one to compare with: failing there too means that this request is not to blame. A failure without
/// the names of tests is the fault of the request.
pub fn judge(request: &Request, step: &str, tree: &Tree, main: Option<&Tree>) -> Judged {
    todo!()
}
