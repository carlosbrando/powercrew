//! One round of an agent: a process of its own under `powercrew run`, with a file for what goes in and one for what comes
//! out. It does not care whether the service lives.
#![expect(clippy::todo, unused_variables, reason = "the two programs are still to be started")]

use std::path::PathBuf;

use anyhow::Result;
use powercrew_core::crew::heard::Heard;
use powercrew_core::crew::round::How;
use powercrew_core::crew::{Awake, Role, RoundId};

use super::accounts::Login;
use crate::paths::Home;

/// All that a round needs, written down before it starts.
#[derive(Clone, Debug)]
pub struct Plan {
    pub round: RoundId,
    pub role: Role,
    pub login: Login,
    /// Where it works, and the only place where it writes.
    pub folder: PathBuf,
    /// The clone of the crew: it can be read and not written.
    pub repository: PathBuf,
    /// The folder of all projects. What is not named above is closed.
    pub closed: PathBuf,
    /// Hosts that commands may reach.
    pub hosts: Vec<String>,
    /// The conversation to go on with. `None` begins one.
    pub session: Option<String>,
    /// `None` goes on with what was cut, in the way of the brand.
    pub message: Option<Message>,
}

#[derive(Clone, Debug)]
pub struct Message {
    /// That of the first word in it, so that the same words sent again have the same name.
    pub uuid: String,
    pub text: String,
}

/// What came since the last look.
#[derive(Debug)]
pub struct Look {
    /// `Heard::Ended` is not among them.
    pub heard: Vec<Heard>,
    pub over: Option<Over>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Over {
    pub how: How,
    pub worked: Awake,
    /// The conversation has the message. Otherwise its words are unheard again.
    pub read: bool,
    /// The conversation can be gone on with. Otherwise the next round begins a new one.
    pub goes_on: bool,
}

/// A round that runs, or that ran while nobody looked.
pub struct Round {
    plan: Plan,
}

impl Round {
    /// Writes the files of the round and starts it in a session of its own, as the job `job-round-<round>`. The environment
    /// is made from nothing, so that no key can come in. What goes wrong here is an error, and then nothing was started.
    pub fn start(home: &Home, plan: Plan) -> Result<Round> {
        todo!()
    }

    /// The same round after a restart of the service. It is read again from its first line. If it never started, the first
    /// look says `How::Restarted` and that nothing was read.
    pub fn find(home: &Home, plan: Plan) -> Round {
        todo!()
    }

    /// Called once per second. Stops the round by itself when it would be billed, when it is silent for 12 minutes and
    /// when it takes two hours. Says once that it is over, when the process and all that it started are gone. A limit of
    /// Codex is already told from a failure, by reading the windows of the account.
    pub fn look(&mut self) -> Result<Look> {
        todo!()
    }

    /// Asks it to stop, and then insists: SIGINT, 10 seconds later SIGTERM, 5 seconds later SIGKILL to all of it. Comes
    /// back at once. The end comes with a later look, as `How::Stopped`.
    pub fn stop(&mut self) {
        todo!()
    }
}
