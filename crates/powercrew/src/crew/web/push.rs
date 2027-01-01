//! Notices: only the phone can read them, and only Powercrew can send them.
#![expect(clippy::todo, unused_variables, reason = "the encryption is still to be written")]

use std::path::Path;

use anyhow::Result;
use powercrew_core::crew::Moment;
use powercrew_core::crew::api::{Push, Subscription};

/// The pair of keys that says who sends.
pub struct Keys {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    Yes,
    /// The phone is not there any more. Its subscription has to be forgotten.
    Gone,
    /// No network, or the other side has too much to do.
    Later,
}

impl Keys {
    /// Reads the file, or makes it, closed to other users.
    pub fn open(file: &Path) -> Result<Keys> {
        todo!()
    }

    /// For the browser: `App::key`.
    pub fn public(&self) -> String {
        todo!()
    }

    /// Encrypts and sends. Only the known hosts of phones and browsers are ever called.
    pub fn send(&self, to: &Subscription, push: &Push, now: Moment) -> Sent {
        todo!()
    }
}
