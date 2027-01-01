//! What the service tells an agent between two rounds.
#![expect(clippy::todo, reason = "the texts are still to be written")]

use super::step::{StepKey, StepResult};

#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    /// The last round ended for a reason that has nothing to do with the work.
    GoOn,
    /// It ended its turn without `done`, `ask` or `step`.
    SayHowItEnds,
    /// It was silent for too long. The last command gave nothing.
    Silent,
    /// The round took too long.
    Overtime,
    /// The step that it called is over.
    StepOver { step: StepKey, result: StepResult },
    /// Its change is wrong. `failed` is empty when nobody knows which tests.
    Failed { step: String, failed: Vec<String>, note: String },
    /// The reviewer does not agree.
    Objections(Vec<String>),
    /// Main changed the same places. Main is already in the folder, with the marks of git where they meet.
    Clash(Vec<String>),
    /// Something newer uses what has to go. The rule says `Clash`, and the loop, which knows the names, says this instead
    /// when the request is an undo. `takes_out` and `keeps` are names of requests.
    Undo { takes_out: String, keeps: Vec<String>, files: Vec<String> },
    /// The snapshot could not take these.
    Unsaved(Vec<String>),
}

impl Note {
    /// The words for the agent, in English and short: what happened, what to do now, and what to call at the end.
    pub fn text(&self) -> String {
        todo!()
    }
}
