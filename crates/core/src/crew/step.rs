//! Steps of a recipe that were run, and what came out.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Tree;

/// What was run on what. The same thing on the same content is never run twice.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct StepKey {
    /// The name in the recipe.
    pub name: String,
    pub args: BTreeMap<String, String>,
    pub tree: Tree,
    /// Only these tests. Empty: those that the recipe chooses.
    pub tests: Vec<String>,
}

impl StepKey {
    pub fn new(name: &str, tree: &Tree) -> StepKey {
        StepKey { name: name.to_owned(), args: BTreeMap::new(), tree: tree.clone(), tests: Vec::new() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    /// From the moment in which somebody decided to run it, also while it waits in line.
    Running,
    Ok,
    /// The change is wrong.
    Fix,
    /// The computer, Unity or the network is wrong. The change is not to blame.
    Machine,
    /// Only the owner can go on: a locked phone, a window that waits for a click.
    Owner,
    /// The owner said to go on without it.
    Waived,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepResult {
    pub state: StepState,
    /// The tests that failed, when this step can run tests by their names. Otherwise empty: nothing can be run alone.
    pub failed: Vec<String>,
    /// What an agent needs to read to mend it: the first lines of each failure, or the end of the output.
    pub note: String,
    /// How often it was started.
    pub tries: u32,
    /// How many tests ran, and how many there are. `None` when nobody counted.
    pub ran: Option<u32>,
    pub of: Option<u32>,
}

/// `tests.json` in the folder `{out}` of a step, for a step that knows its tests. `powercrew unity test` writes it, and
/// so may a program of the project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub ran: u32,
    /// How many there are, those included that were not chosen. `None` when nobody counted.
    #[serde(default)]
    pub of: Option<u32>,
    pub failed: Vec<Failure>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    /// The name by which the test can be run again alone.
    pub test: String,
    pub says: String,
}
