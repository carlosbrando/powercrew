//! What the phone and the service say to each other, as JSON.
//!
//! All sentences are ready for the owner, in the language of the owner. Places in a list count from 0.

use serde::{Deserialize, Serialize};

use super::{Brand, CardId, DeviceId, Moment, ProjectId, RequestId, WordId};
use crate::pressure::Color;

/// What is in the address of `GET /api/news`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ask {
    /// The number of the last news. Without it, or when there is something newer, the answer comes at once. Otherwise it
    /// comes with the next change, or after 25 seconds.
    pub since: Option<u64>,
    /// The request that is open on the phone.
    pub request: Option<RequestId>,
    /// The last of its words that the phone has. Only those after it are sent.
    pub after: Option<WordId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct News {
    /// Grows with every change, at most once per second, and never goes back, also over a restart.
    pub now: u64,
    pub app: App,
    pub projects: Vec<ProjectView>,
    /// Those that are not over, and the last twenty that are. The conversations with the manager are in `projects`.
    pub requests: Vec<RequestLine>,
    /// The one that was asked for. `null` also when there is no such request.
    pub request: Option<RequestView>,
    pub mac: Mac,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct App {
    /// When it is not the one that the page came with, the page loads itself again.
    pub version: String,
    /// `en` or `pt`.
    pub lang: String,
    /// What the browser needs to subscribe to notices.
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectView {
    pub id: ProjectId,
    pub name: String,
    /// The conversation with the manager: a request that can be opened and written to like the others.
    pub chat: RequestId,
    /// `null` when the project has nothing to put on a phone.
    pub play: Option<Play>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Play {
    pub running: bool,
    /// What it is doing, how it went, or what to do before.
    pub says: String,
}

/// The parts of the list, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    NeedsYou,
    Working,
    Landing,
    Waiting,
    Done,
    Dropped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RequestLine {
    pub id: RequestId,
    pub project: ProjectId,
    /// Until the agent gives one: the first five words of the owner.
    pub title: String,
    pub group: Group,
    /// One sentence, with the reason when it waits.
    pub says: String,
    /// Since when that is so.
    pub since: Moment,
    pub card: Option<CardView>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RequestView {
    pub id: RequestId,
    pub understood: Option<String>,
    /// What the agent is doing at this moment.
    pub doing: Option<String>,
    pub words: Vec<Word>,
    /// Words of the owner up to this one were read by an agent. Those after it are only received.
    pub read: Option<WordId>,
    pub steps: Vec<StepView>,
    /// What can be done with it now.
    pub can: Vec<Can>,
    pub details: Details,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Can {
    Pause,
    Go,
    Drop,
    Undo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    Owner,
    Agent,
    /// What the service told the agent. Only behind "Details".
    Service,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub id: WordId,
    /// The `once` of the message, so that the phone can forget its own copy.
    pub once: String,
    pub who: Who,
    pub text: String,
    pub files: Vec<FileView>,
    pub at: Moment,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileView {
    /// For `GET /file/…`.
    pub id: String,
    pub kind: FileKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Jpeg,
    Png,
    Mp4,
    Text,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardView {
    pub id: CardId,
    pub text: String,
    pub options: Vec<String>,
    /// The one that the agent would take.
    pub best: Option<usize>,
    /// Written words answer it too.
    pub takes_words: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Light {
    Running,
    Good,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepView {
    /// What the recipe says about it.
    pub name: String,
    pub light: Light,
    /// How it went, such as how many of the tests ran.
    pub says: String,
    /// In seconds.
    pub took: Option<u32>,
    pub files: Vec<FileView>,
}

/// The words of programmers, which are only here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Details {
    pub branch: Option<String>,
    /// The address of the pull request.
    pub pull: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mac {
    pub memory: Color,
    pub says: String,
    pub accounts: Vec<AccountView>,
    pub devices: Vec<DeviceView>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountView {
    pub name: String,
    pub brand: Brand,
    /// In percent. `null` when nobody knows.
    pub short: Option<u8>,
    pub long: Option<u8>,
    pub says: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceView {
    pub id: DeviceId,
    pub name: String,
    pub seen: Moment,
    /// The one that asks.
    pub this: bool,
}

/// The body of `POST /api/do`. `once` is a UUID that the phone makes for each touch. The same one sent again changes nothing
/// and gets the same answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Act {
    New {
        once: String,
        project: ProjectId,
        text: String,
        #[serde(default)]
        files: Vec<String>,
    },
    /// Words for a request that is there. They also answer its card, if that takes words.
    /// When it is over, they begin a new request, and the answer names it.
    Say {
        once: String,
        request: RequestId,
        text: String,
        #[serde(default)]
        files: Vec<String>,
        /// Stops what the agent is doing, so that it reads them at once.
        #[serde(default)]
        now: bool,
    },
    Answer {
        once: String,
        card: CardId,
        option: usize,
    },
    Pause {
        once: String,
        request: RequestId,
    },
    Go {
        once: String,
        request: RequestId,
    },
    Drop {
        once: String,
        request: RequestId,
    },
    Undo {
        once: String,
        request: RequestId,
    },
    Play {
        once: String,
        project: ProjectId,
    },
    Forget {
        once: String,
        device: DeviceId,
    },
    /// Sends a notice to the device that asks.
    TestNotice {
        once: String,
    },
}

/// The answer 200 to an act. It is on the disk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Done {
    pub ok: bool,
    /// The request that was made, by `new`, by `undo`, and by words for one that is over.
    pub request: Option<RequestId>,
}

/// Any answer that is not 200, with a sentence for the owner. 401 asks for a new pairing and 409 was too late.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct No {
    pub no: String,
}

/// The body of `POST /api/pair`. The answer is `Done` with the cookie.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    pub code: String,
    /// What the owner calls the phone.
    pub name: String,
}

/// The answer to `POST /api/file`, whose body is the picture itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub id: String,
}

/// The body of `POST /api/push`, as the browser makes it. What else it says is not needed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Subscription {
    pub endpoint: String,
    pub keys: SubscriptionKeys,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubscriptionKeys {
    pub p256dh: String,
    pub auth: String,
}

/// What a notice holds when the phone has opened it. The phone shows it without waking the page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Push {
    /// Always 8030, which is how the phone knows this form.
    pub web_push: u32,
    /// How many requests need the owner.
    pub app_badge: u32,
    pub notification: Notification,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notification {
    pub title: String,
    pub body: String,
    pub lang: String,
    /// The address that a touch opens: `https://<mac>/#/r/12`.
    pub navigate: String,
}
