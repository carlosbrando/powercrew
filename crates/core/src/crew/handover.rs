//! What a new conversation is told about the one before. No agent writes it, so it costs nothing and is never missing.
#![expect(clippy::todo, unused_variables, reason = "the text is still to be written")]

use super::Change;

/// In characters.
pub const LONGEST: usize = 12_000;

#[derive(Clone, Debug, Default)]
pub struct Handover {
    /// What the agent before said it understood.
    pub understood: Option<String>,
    /// The words of the owner that were heard already, in their order, those of answers included.
    pub words: Vec<String>,
    /// The last three texts of the agent before.
    pub said: Vec<String>,
    /// What is in the folder by now.
    pub changed: Vec<Change>,
    /// What has to be mended.
    pub trouble: Option<String>,
}

/// It goes after the brief and before the unheard words. Never longer than `LONGEST`: first the list of files gets shorter,
/// then the texts of the agent, and the words of the owner last. It ends with the order to look at the difference before
/// going on.
pub fn handover(handover: &Handover) -> String {
    todo!()
}
