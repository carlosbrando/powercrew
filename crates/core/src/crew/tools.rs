//! What agents and commands say to the crew, through the socket of the service.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Brand, RequestId, Role};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum ToCrew {
    /// `powercrew mcp` began in this folder and wants to know whose tools to show.
    Who { folder: PathBuf },
    /// An agent called a tool. The folder says which request it is.
    Agent { folder: PathBuf, call: Call },
    /// The owner typed a command.
    Owner { order: Order },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "crew", rename_all = "snake_case")]
pub enum FromCrew {
    /// The answer to `Who`. `None`: no round runs there, so there are no tools.
    Role { role: Option<Role> },
    /// What the agent or the owner reads.
    Said { text: String },
    /// For the QR code. The code works once.
    Phone { code: String },
    /// It was not done, and this is why.
    No { text: String },
}

/// The tools, by the name that the agent sees. None of them takes a command line or the path of a program.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tool", content = "with", rename_all = "snake_case")]
pub enum Call {
    /// Worker, first of all. At most five words, and what it understood in a sentence, in the language of the owner.
    Name { title: String, understood: String },
    /// Worker. Two to four options, and the place of the best one, from 0.
    Ask { question: String, options: Vec<String>, best: Option<usize> },
    /// Worker. A step of the recipe with `agents = true`.
    Step { name: String, args: BTreeMap<String, String> },
    /// Worker. What was done, for the owner.
    Done { summary: String },
    /// Reviewer.
    Verdict { ok: bool, problems: Vec<String> },
    /// Manager.
    Requests,
    /// Manager. `after` is the request that has to be over before.
    New { text: String, after: Option<RequestId> },
    /// Manager. It counts as words of the owner.
    Tell { request: RequestId, text: String },
    /// Manager.
    Pause { request: RequestId },
}

impl Call {
    /// Whose tool it is. A call of another role is refused.
    pub fn role(&self) -> Role {
        match self {
            Call::Name { .. } | Call::Ask { .. } | Call::Step { .. } | Call::Done { .. } => Role::Work,
            Call::Verdict { .. } => Role::Review,
            Call::Requests | Call::New { .. } | Call::Tell { .. } | Call::Pause { .. } => Role::Chat,
        }
    }
}

/// What the agent reads after `ask`, `done`, `verdict`, and a step that takes longer than `LONGEST_CALL`.
pub const END_YOUR_TURN: &str = "Noted. End your turn now. The answer comes as the next message.";
/// How long a step may keep the agent waiting, in seconds. An agent takes a longer silence for a failure.
pub const LONGEST_CALL: u64 = 45;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Order {
    /// `powercrew project add`. `home` is the folder that the crew works in, where the clone is already.
    AddProject { name: String, folder: PathBuf, home: PathBuf, origin: String, main: String },
    /// `powercrew account add`, after the sign-in. `folder` is `None` for the login that the program uses by itself.
    AddAccount { brand: Brand, name: String, folder: Option<PathBuf>, share: bool },
    /// `powercrew take`: a folder in which another program worked.
    Take { folder: PathBuf, pull: Option<u64>, says: String },
    /// `powercrew phone`: a new code for one more phone.
    PairPhone,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_goes_through_the_socket_as_it_is() {
        let folder = PathBuf::from("/crew/one/r12");
        let args = BTreeMap::from([("only".to_owned(), "Boats".to_owned())]);
        for message in [
            ToCrew::Who { folder: folder.clone() },
            ToCrew::Agent { folder: folder.clone(), call: Call::Step { name: "play-tests".into(), args } },
            ToCrew::Agent { folder, call: Call::Requests },
            ToCrew::Owner { order: Order::PairPhone },
        ] {
            let text = serde_json::to_string(&message).unwrap();
            assert_eq!(serde_json::from_str::<ToCrew>(&text).unwrap(), message, "{text}");
        }
    }
}
