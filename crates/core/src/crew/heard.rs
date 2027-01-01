//! What an agent says while it works, one line of its output at a time.
#![expect(clippy::todo, unused_variables, reason = "the two brands are still to be read")]

use super::Brand;
use super::account::Window;
use super::round::How;

#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    /// The conversation has this name. `on_plan` is false when the round would be billed, and `None` when the brand does
    /// not say.
    Began {
        session: String,
        on_plan: Option<bool>,
    },
    Doing(Doing),
    Said(String),
    Window(Window),
    Ended(How),
}

/// What it is doing now, for a line on the phone. Names of files come without their folders, and commands without their
/// arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Doing {
    Edits(String),
    Reads(String),
    Runs(String),
    /// On the web.
    Searches,
}

/// Reads the output of one round from its first line. What a line means can depend on those before it.
#[derive(Clone, Debug)]
pub struct Ear {
    pub brand: Brand,
}

impl Ear {
    pub fn new(brand: Brand) -> Ear {
        Ear { brand }
    }

    /// What one line says. A line that nobody knows says nothing. `Ended` comes at most once, and never from the text of a
    /// failure: only from fields that the brand has for programs. For Codex a limit looks like `How::Failed`, and whoever
    /// asked has to read the windows of the account to know.
    pub fn hear(&mut self, line: &str) -> Vec<Heard> {
        todo!()
    }
}
