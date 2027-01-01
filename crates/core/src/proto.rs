//! What the command and the service say to each other: one JSON object per line, over a private socket.
//!
//! Fields may be added at any time and unknown ones are ignored, so a command keeps working while the service is
//! being updated. `PROTOCOL` changes only when an old side could misunderstand a new one.

use serde::{Deserialize, Serialize};

use crate::Millis;
#[cfg(feature = "crew")]
use crate::crew::tools::{FromCrew, ToCrew};
use crate::governor::{Block, EndWhy, JobId, Limits, Mode};
use crate::kinds::Priority;
use crate::pressure::{Color, Reading};

pub const PROTOCOL: u32 = 1;
/// The oldest version the service still answers.
pub const OLDEST: u32 = 1;

/// The service speaks at least this often. A client that hears nothing for `SILENCE` resumes a paused job by itself.
pub const HEARTBEAT: Millis = 5_000;
pub const SILENCE: Millis = 30_000;

/// The name of the variable that tells a command which jobs it runs inside of: `<job>.<pid>.<start>,<pid>.<start>`. The
/// processes are those that watch these jobs, the nearest first. The number in front is the one of the nearest job, or 0
/// when it began without the service. It is for people and scripts: a number can change, and a process cannot.
pub const JOB_VARIABLE: &str = "POWERCREW_JOB";

/// A process that cannot be confused with a later one that got the same number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProcId {
    pub pid: i32,
    /// When it started, in microseconds since 1970 (macOS) or clock ticks since boot (Linux).
    pub start: u64,
}

/// A request for a turn.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Enter {
    pub kind: String,
    /// The program and its verb, such as `dotnet test`. Never the arguments.
    pub label: String,
    /// The folder of the project. It stays in the memory of the service and is never written down.
    pub project: Option<String>,
    pub priority: Priority,
    /// The processes that watch the jobs around it, the nearest first, as in `POWERCREW_JOB`.
    pub around: Vec<ProcId>,
    /// The owner's own figure, when given. It wins over what was learned.
    pub memory: Option<u64>,
    /// What to set aside while nothing was learned. It comes from the settings of the project, which only the caller
    /// has read, and so do the next three.
    pub starting_memory: Option<u64>,
    pub disk: Option<u64>,
    pub needs: Option<Vec<String>>,
    pub repeatable: Option<bool>,
    pub waited: Millis,
    pub attempt: u32,
    pub ticket: Option<String>,
    /// The name of a detached job, for `powercrew wait`.
    pub name: Option<String>,
    /// It goes through the Editor that has the project open, when there is one, instead of opening its own.
    pub joins: bool,
    /// An agent: answer at once, and follow the process instead of the connection.
    pub agent: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "say", rename_all = "snake_case")]
pub enum ToService {
    Hello {
        protocol: u32,
        version: String,
    },
    Enter(Enter),
    /// The command is running.
    Started {
        root: ProcId,
        /// By now it is known where its output begins, and it may turn out that it cannot be taken back.
        repeatable: bool,
    },
    /// The service came back and this job never stopped.
    Back {
        /// `None` when it started while the service was away.
        job: Option<JobId>,
        enter: Enter,
        root: ProcId,
        frozen: bool,
        ran: Millis,
    },
    /// The command is over.
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
    },
    /// Gives up waiting. With `hold`, the same command can come back for its place.
    Leave {
        hold: bool,
    },
    /// The job was paused or resumed.
    Did {
        frozen: bool,
    },
    /// Somebody is using the open Editor of this project.
    Uses {
        project: String,
    },
    /// Asks for the whole picture.
    Look,
    /// Asks what the last hours looked like.
    Report {
        hours: u32,
    },
    SetMode {
        mode: Mode,
    },
    /// Ends a job.
    Stop {
        job: JobId,
    },
    /// For the crew, which answers when it knows.
    #[cfg(feature = "crew")]
    Crew {
        ask: ToCrew,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "say", rename_all = "snake_case")]
pub enum ToClient {
    Welcome {
        protocol: u32,
        version: String,
        mode: Mode,
    },
    Wait {
        job: JobId,
        /// How many are ahead.
        ahead: usize,
        block: Block,
    },
    Go {
        job: JobId,
    },
    Refused {
        block: Block,
    },
    /// Pause everything the job started. `members` are the processes the service has seen, some of which may no longer
    /// descend from the command.
    Freeze {
        members: Vec<ProcId>,
    },
    Thaw,
    End {
        members: Vec<ProcId>,
        again: bool,
        why: EndWhy,
    },
    Beat,
    Picture(Box<Picture>),
    Report(Box<Report>),
    #[cfg(feature = "crew")]
    Crew {
        answer: FromCrew,
    },
    Done,
    /// The job that ends because of a `Stop`, which can be one around the one that was named.
    Ending {
        job: JobId,
    },
    Failed {
        message: String,
    },
}

/// Everything `ps`, `why`, `watch` and `doctor` show.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    pub version: String,
    pub mode: Mode,
    pub up: Millis,
    pub reading: Reading,
    pub color: Color,
    pub swap_growing: bool,
    pub limits: Limits,
    /// What the owner and the system use.
    pub background: u64,
    /// Promised to jobs.
    pub committed: u64,
    pub free: u64,
    pub on_power: Option<bool>,
    pub jobs: Vec<JobView>,
    /// Heavy programs and agents we did not start.
    pub outside: Vec<OutsideView>,
}

/// What a job is doing, in one word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Doing {
    Waiting,
    Running,
    Paused,
    Ending,
    /// A warm Editor, open for whoever needs it next.
    Warm,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobView {
    pub id: JobId,
    pub kind: String,
    pub label: String,
    /// The last part of the project's folder.
    pub project: Option<String>,
    pub priority: Priority,
    pub state: Doing,
    /// For how long, in milliseconds. A warm Editor counts from the last time somebody used it.
    pub state_for: Millis,
    /// The name of a detached job.
    pub name: Option<String>,
    pub adopted: bool,
    pub agent: bool,
    pub parent: Option<JobId>,
    pub waited: Millis,
    pub ran: Millis,
    pub reserve: u64,
    pub used: u64,
    pub peak: u64,
    /// The place in line, from 1.
    pub place: Option<usize>,
    pub block: Option<Block>,
    pub attempt: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutsideView {
    pub kind: String,
    pub used: u64,
    /// A person's own window.
    pub window: bool,
}

/// What the last hours looked like.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub hours: u32,
    /// How much of that time was recorded.
    pub recorded: Millis,
    /// Time in each colour, from green to red.
    pub colors: [Millis; 4],
    pub lowest_level: Option<u8>,
    pub highest_demand: u64,
    pub highest_swap: u64,
    pub ram: u64,
    pub kinds: Vec<KindReport>,
    /// What waited, or would have waited while observing, by reason.
    pub held: Vec<HeldReport>,
    pub frozen: u32,
    pub ended: u32,
    pub refused: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KindReport {
    pub kind: String,
    pub runs: u32,
    pub highest_peak: u64,
    pub longest: Millis,
    pub waited: Millis,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HeldReport {
    pub kind: String,
    /// The name of the reason, as in [`Block`].
    pub why: String,
    pub times: u32,
    /// It was only written down, not held.
    pub observed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_one_line_and_read_back() {
        let enter = Enter { kind: "unity".into(), label: "unity test\n".into(), ..Enter::default() };
        for message in [
            ToService::Hello { protocol: PROTOCOL, version: "0.1.0".into() },
            ToService::Enter(enter.clone()),
            ToService::Back { job: Some(4), enter, root: ProcId { pid: 1, start: 2 }, frozen: true, ran: 5 },
            ToService::Look,
        ] {
            let line = serde_json::to_string(&message).unwrap();
            assert!(!line.contains('\n'), "{line}");
            assert_eq!(serde_json::from_str::<ToService>(&line).unwrap(), message);
        }
        for message in [
            ToClient::Wait { job: 3, ahead: 1, block: Block::Memory { needs: 8, free: 3 } },
            ToClient::Refused { block: Block::Resource { name: "gpu".into(), jobs: vec![1], outside: false } },
            ToClient::End { members: vec![ProcId { pid: 1, start: 2 }], again: true, why: EndWhy::Memory },
            ToClient::Beat,
        ] {
            let line = serde_json::to_string(&message).unwrap();
            assert_eq!(serde_json::from_str::<ToClient>(&line).unwrap(), message);
        }
    }

    #[test]
    fn fields_from_the_future_are_ignored_and_missing_ones_have_a_value() {
        let line = r#"{"say":"enter","kind":"unity","colour_of_the_sky":"blue"}"#;
        let ToService::Enter(enter) = serde_json::from_str(line).unwrap() else { panic!() };
        assert_eq!((enter.kind.as_str(), enter.priority, enter.attempt), ("unity", Priority::Request, 0));
    }
}
