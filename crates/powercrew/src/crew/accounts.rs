//! The logins of the owner, one folder for each. The official programs sign in and keep them; nothing here reads one.
#![expect(clippy::todo, unused_variables, reason = "the two programs are still to be asked")]

use std::path::PathBuf;
use std::process::Command;

use anyhow::Result;
use powercrew_core::crew::Brand;
use powercrew_core::crew::account::Window;

use crate::paths::Home;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    pub brand: Brand,
    /// `None`: the one that the program uses by itself. It is always written the same way, because macOS ties the login to
    /// the text of the path.
    pub folder: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    Windows(Vec<Window>),
    SignedOut,
    /// It could not be read. The reason can hold private text and stays here.
    Unknown,
}

/// Makes the folder of one more account, with the settings that its rounds need. For a name that is there already, it
/// writes the settings again and leaves the login.
pub fn prepare(home: &Home, brand: Brand, name: &str) -> Result<Login> {
    todo!()
}

/// The official program, ready to sign in at this terminal.
pub fn sign_in(login: &Login) -> Command {
    todo!()
}

/// Asks how full the plan is, without using a model. One at a time for each login, and never while a round of it starts.
pub fn read(home: &Home, login: &Login) -> Reading {
    todo!()
}
