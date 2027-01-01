//! Runs one step of a recipe: moves the place to the version, gets Unity ready, chooses the tests, runs, reads what came
//! out. All of it is one process under `powercrew run`, so that it has one turn and does not care whether the service lives.
#![expect(clippy::todo, unused_variables, reason = "the steps are still to be run")]

use std::path::{Path, PathBuf};

use anyhow::Result;
use powercrew_core::crew::recipe::{Place, Step, Tests};
use powercrew_core::crew::step::{StepKey, StepResult};
use powercrew_core::crew::{Commit, RequestId, StepId, Version};
use powercrew_core::kinds::Priority;
use serde::{Deserialize, Serialize};

use crate::paths::Home;

/// All that a step needs, written down before it starts. The service never reads the recipe again for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: StepId,
    /// From 1. From the second on, the Editor is closed and opened again.
    pub attempt: u32,
    pub request: Option<RequestId>,
    pub key: StepKey,
    pub step: Step,
    pub tests: Tests,
    pub spot: Spot,
    /// What the change is compared with, for `{from}`.
    pub from: Commit,
    /// What runs, for `{to}`. Its tree is that of the key.
    pub to: Version,
    /// Files of the project that it writes: `commits` of the step and the `files` that are made by it.
    pub writes: Vec<String>,
    pub priority: Priority,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Spot {
    /// The folder of the request, as it is. Its content is `to`.
    Request(PathBuf),
    /// A place of this project, which is moved to `to` first.
    Place { home: PathBuf, main: String, name: String, place: Place },
}

/// What is left of a step that is over.
#[derive(Clone, Debug, PartialEq)]
pub struct Over {
    pub result: StepResult,
    /// For the owner, by `shows`. They are still in the folder of the run.
    pub shows: Vec<PathBuf>,
}

/// Starts it as the job `job-step-<id>-<attempt>`, or does nothing if that job was started already.
pub fn start(home: &Home, run: &Run) -> Result<()> {
    todo!()
}

/// `None` while it waits or runs. A job that is gone without a result, one without a turn and one that took too long are
/// all `StepState::Machine`.
pub fn look(home: &Home, run: &Run) -> Result<Option<Over>> {
    todo!()
}

/// Stops it. It is over when `look` says so.
pub fn stop(home: &Home, run: &Run) {
    todo!()
}

/// `{out}` of a run. Empty when the step starts.
pub fn out(home: &Home, run: &Run) -> PathBuf {
    home.crew_steps().join(format!("{}-{}/out", run.id, run.attempt))
}

/// Where the files of `writes` are after a run that was fine, each with its path in the project. The place has moved on by
/// then.
pub fn written(home: &Home, run: &Run) -> PathBuf {
    home.crew_steps().join(format!("{}-{}/written", run.id, run.attempt))
}

/// `powercrew step <file>`, which is what the job runs. The file holds the `Run`, and the result goes next to it.
pub fn carry_out(home: &Home, file: &Path) -> Result<i32> {
    todo!()
}
