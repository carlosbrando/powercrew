//! The first message of a conversation.
#![expect(clippy::todo, unused_variables, reason = "the texts are still to be written")]

use super::{Change, Role};

#[derive(Clone, Debug)]
pub struct Brief {
    pub role: Role,
    /// What the owner said about it, from the first word to the last.
    pub words: Vec<String>,
    /// Files with the pictures, as the agent can open them from its folder.
    pub pictures: Vec<String>,
    /// The steps that it may call, each with what the recipe says about it.
    pub steps: Vec<(String, String)>,
    /// The text of `AGENTS.md` on main, for the brand that does not read it by itself.
    pub rules: Option<String>,
    /// For a reviewer: the change, the command that shows it, and what the service found out by itself, such as that there
    /// are fewer tests than before.
    pub changed: Vec<Change>,
    pub show: Option<String>,
    pub found: Vec<String>,
}

/// In English. For a worker: what the owner wants, in the owner's words; the first call is `name`; work in this folder; do
/// not commit; heavy work only with `step`; end with `done`, `ask` or `step`. For a reviewer: change nothing, end with
/// `verdict`. For the manager: make requests and do not do the work; look for a tool that exists before asking for
/// something large.
pub fn brief(brief: &Brief) -> String {
    todo!()
}
