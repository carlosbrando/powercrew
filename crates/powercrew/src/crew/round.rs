//! One round of an agent: a process of its own under `powercrew run`, with a file for what goes in and one for what comes
//! out. It does not care whether the service lives.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use powercrew_core::crew::heard::{Ear, Heard};
use powercrew_core::crew::round::How;
use powercrew_core::crew::{Awake, Brand, Role, RoundId};
use powercrew_core::kinds::{AGENT, Priority};
use powercrew_host::{Tree, signal_family};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::accounts::{self, Login, Reading};
use super::jobs::{self, Job, State};
use crate::paths::{Home, user_home, write_atomically};
use crate::run::{NEVER, NOT_NOW, STOPPED, detached};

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

/// A command of an agent may take ten minutes, and nothing is heard of it.
const SILENCE: Awake = 12 * 60;
const LONGEST: Awake = 2 * 60 * 60;
/// How long the program may stay after it said that its turn is over.
const GOODBYE: Awake = 60;
/// How a round is asked to stop: what it hears, and how many seconds after the first time.
const INSIST: [(Awake, i32); 3] = [(0, libc::SIGINT), (10, libc::SIGTERM), (15, libc::SIGKILL)];
/// How long what it left behind has to leave before it is ended.
const LEAVING: Awake = 5;
/// The service can be killed between starting a round and hearing from it. By then the round was heard of.
const STARTING: Duration = Duration::from_secs(30);
/// Both brands show the model what was cut, and what came of a command that nobody waited for is not known.
const GO_ON: &str = "Your last turn was cut short. Check what is already done, and go on from there.";
const TOOLS: &str = "Bash,Read,Edit,Write,WebFetch,WebSearch";
/// What no command of an agent reads, below the folder of the user.
const PRIVATE: [&str; 9] = [
    ".ssh",
    ".aws",
    ".gnupg",
    ".netrc",
    ".config/gh",
    ".config/gcloud",
    ".git-credentials",
    ".claude/.credentials.json",
    ".codex/auth.json",
];

/// What a later service has to know about the round and cannot find out by itself.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Note {
    began: Awake,
    session: Option<String>,
    /// How long the file of the conversation was before this round.
    before: u64,
    /// Why it has to stop, and since when it knows.
    stop: Option<(How, Awake)>,
    /// The round and all that it started, as far as it was seen. What it started can outlive it.
    family: Vec<(i32, u64)>,
}

/// A round that runs, or that ran while nobody looked.
pub struct Round {
    home: Home,
    plan: Plan,
    note: Note,
    ear: Ear,
    output: Option<BufReader<File>>,
    /// The beginning of a line whose end was not written yet.
    line: Vec<u8>,
    heard_at: Awake,
    /// It did or said something.
    worked: bool,
    end: Option<How>,
    /// How many steps of `INSIST` were taken.
    insisted: usize,
    leaving: Option<Awake>,
    /// Until the program did something it may be renewing its login, and nobody may read the plan.
    login: Option<File>,
    reading: Option<JoinHandle<Reading>>,
    is_over: bool,
}

impl Round {
    /// Writes the files of the round and starts it in a session of its own, as the job `job-round-<round>`. The environment
    /// is made from nothing, so that no key can come in. What goes wrong here is an error, and then nothing was started.
    pub fn start(home: &Home, plan: Plan) -> Result<Round> {
        let program = accounts::program(home, plan.login.brand)?;
        let login = accounts::lock(home, &plan.login)?;
        login.lock_shared()?;
        fs::create_dir_all(home.crew_rounds())?;
        let session = match (&plan.session, plan.login.brand) {
            (Some(session), _) => Some(session.clone()),
            (None, Brand::Claude) => Some(new_uuid()?),
            (None, Brand::Codex) => None,
        };
        let conversation = session.as_ref().and_then(|session| conversation(&plan.login, session));
        let before = conversation.and_then(|path| fs::metadata(path).ok()).map_or(0, |file| file.len());
        let mut round = Round::new(home, plan, Note { began: awake(), session, before, ..Note::default() });
        round.login = Some(login);
        round.save()?;
        let (input, output) = (round.file("in"), round.file("out"));
        write_atomically(&input, &round.input()?)?;
        let args = match round.plan.login.brand {
            Brand::Claude => claude_args(home, &round.plan, round.note.session.as_deref().unwrap_or_default())?,
            Brand::Codex => codex_args(home, &round.plan)?,
        };
        let job = Job {
            name: round.job(),
            kind: AGENT.to_owned(),
            priority: Priority::Request,
            joins: false,
            folder: round.plan.folder.clone(),
            command: std::iter::once(program.into()).chain(args.into_iter().map(OsString::from)).collect(),
            environment: Some(accounts::environment(&round.plan.login)),
            input: Some(input),
            output: Some(output),
        };
        jobs::start(home, &job)?;
        Ok(round)
    }

    /// The same round after a restart of the service. It is read again from its first line. If it never started, the first
    /// look says `How::Restarted` and that nothing was read.
    pub fn find(home: &Home, plan: Plan) -> Round {
        let mut round = Round::new(home, plan, Note { began: awake(), ..Note::default() });
        let noted = fs::read_to_string(round.file("json")).ok().and_then(|text| serde_json::from_str(&text).ok());
        round.note = noted.unwrap_or(round.note);
        round
    }

    fn new(home: &Home, plan: Plan, note: Note) -> Round {
        Round {
            home: home.clone(),
            ear: Ear::new(plan.login.brand),
            plan,
            note,
            output: None,
            line: Vec::new(),
            heard_at: awake(),
            worked: false,
            end: None,
            insisted: 0,
            leaving: None,
            login: None,
            reading: None,
            is_over: false,
        }
    }

    /// Called once per second. Stops the round by itself when it would be billed, when it is silent for 12 minutes and
    /// when it takes two hours. Says once that it is over, when the process and all that it started are gone. A limit of
    /// Codex is already told from a failure, by reading the windows of the account.
    pub fn look(&mut self) -> Result<Look> {
        let mut heard = Vec::new();
        if self.is_over {
            return Ok(Look { heard, over: None });
        }
        // Looked at before the output, so that when it is over all of the output is there.
        let state = jobs::look(&self.home, &self.job())?;
        if state == State::Unknown {
            let over = (!self.may_still_start()).then(|| self.over(How::Restarted, false));
            return Ok(Look { heard, over });
        }
        self.listen(&mut heard)?;
        if state == State::Running {
            self.look_after()?;
            return Ok(Look { heard, over: None });
        }
        self.login = None;
        let how = if self.everybody_left() { self.how(state, &mut heard) } else { None };
        let over = how.map(|how| self.over(how, true));
        Ok(Look { heard, over })
    }

    /// Asks it to stop, and then insists: SIGINT, 10 seconds later SIGTERM, 5 seconds later SIGKILL to all of it. Comes
    /// back at once. The end comes with a later look, as `How::Stopped`.
    pub fn stop(&mut self) {
        // Without a note it goes on as it is, and only a service that is killed right now forgets about it.
        let _ = self.give_up(How::Stopped);
    }

    fn give_up(&mut self, how: How) -> Result<()> {
        if self.is_over || self.note.stop.is_some() {
            return Ok(());
        }
        self.note.stop = Some((how, awake()));
        self.insist();
        self.save()
    }

    fn insist(&mut self) {
        let Some((_, since)) = self.note.stop else { return };
        let due = INSIST.iter().take_while(|(after, _)| awake().saturating_sub(since) >= *after).count();
        if due <= self.insisted {
            return;
        }
        self.insisted = due;
        let number = INSIST[due - 1].1;
        // It may be gone by now, and then nobody has to hear it.
        let _ = jobs::signal(&self.home, &self.job(), number);
        if number == libc::SIGKILL {
            self.signal_family(number);
        }
    }

    /// The round runs: remembers what it started, and decides whether it has to stop.
    fn look_after(&mut self) -> Result<()> {
        self.remember_family()?;
        let now = awake();
        let silent = now.saturating_sub(self.heard_at);
        if now.saturating_sub(self.note.began) >= LONGEST {
            self.give_up(How::Overtime)?;
        } else if silent >= SILENCE {
            self.give_up(How::Silent)?;
        } else if let Some(end) = self.end.filter(|_| silent >= GOODBYE) {
            self.give_up(end)?;
        }
        self.insist();
        Ok(())
    }

    fn listen(&mut self, heard: &mut Vec<Heard>) -> Result<()> {
        if self.output.is_none() {
            self.output = Some(BufReader::new(File::open(self.file("out"))?));
            // A round that is killed early still has a conversation, which its first line would have named.
            if self.plan.login.brand == Brand::Claude
                && let Some(session) = self.note.session.clone()
            {
                heard.push(Heard::Began { session, on_plan: None });
            }
        }
        while let Some(output) = &mut self.output
            && output.read_until(b'\n', &mut self.line)? > 0
            && self.line.ends_with(b"\n")
        {
            let line = std::mem::take(&mut self.line);
            self.heard_at = awake();
            for said in self.ear.hear(&String::from_utf8_lossy(&line)) {
                match &said {
                    Heard::Ended(how) => {
                        self.end = Some(*how);
                        continue;
                    }
                    Heard::Began { session, on_plan } => {
                        if self.note.session.as_ref() != Some(session) {
                            self.note.session = Some(session.clone());
                            self.save()?;
                        }
                        if *on_plan == Some(false) {
                            self.give_up(How::Unfit)?;
                        }
                    }
                    Heard::Doing(_) | Heard::Said(_) => self.worked = true,
                    Heard::Window(_) => {}
                }
                heard.push(said);
            }
            if self.worked || self.end.is_some() {
                self.login = None;
            }
        }
        Ok(())
    }

    fn remember_family(&mut self) -> Result<()> {
        let tree = Tree::read()?;
        let known = self.note.family.iter().copied().chain(jobs::watcher(&self.home, &self.job()));
        let alive = known.filter(|(pid, start)| tree.is_alive(*pid, *start));
        let all = alive.flat_map(|(pid, _)| tree.family(pid)).map(|process| (process.pid, process.start));
        let mut family: Vec<(i32, u64)> = all.collect();
        family.sort_unstable();
        family.dedup();
        if family != self.note.family {
            self.note.family = family;
            self.save()?;
        }
        Ok(())
    }

    /// Whether nothing that it started is left. Asks whoever is still there to leave.
    fn everybody_left(&mut self) -> bool {
        let Ok(tree) = Tree::read() else { return false };
        self.note.family.retain(|(pid, start)| tree.is_alive(*pid, *start));
        if self.note.family.is_empty() {
            return true;
        }
        match self.leaving {
            None => self.signal_family(libc::SIGTERM),
            Some(since) if awake().saturating_sub(since) >= LEAVING => self.signal_family(libc::SIGKILL),
            Some(_) => {}
        }
        self.leaving.get_or_insert_with(awake);
        false
    }

    fn signal_family(&self, number: i32) {
        if let Some((first, rest)) = self.note.family.split_first() {
            signal_family(*first, None, rest, number);
        }
    }

    /// How it ended. `None` while the account is being asked.
    fn how(&mut self, state: State, heard: &mut Vec<Heard>) -> Option<How> {
        let how = self.note.stop.map(|(how, _)| how).or(self.end).unwrap_or_else(|| match state {
            State::Over(NOT_NOW | NEVER) => How::Memory,
            State::Over(STOPPED) => How::Stopped,
            // A resumed conversation that is not there: Codex has only a sentence for it.
            State::Over(1..128) if self.plan.session.is_some() && self.conversation().is_none() => How::Gone,
            State::Over(1..128) => How::Failed,
            State::Lost if awake() < self.note.began => How::Restarted,
            _ => How::Cut,
        });
        if how != How::Failed || self.plan.login.brand == Brand::Claude {
            return Some(how);
        }
        let reading = self.reading.get_or_insert_with(|| {
            let (home, login) = (self.home.clone(), self.plan.login.clone());
            thread::spawn(move || accounts::read(&home, &login))
        });
        if !reading.is_finished() {
            return None;
        }
        let reading = self.reading.take()?.join().unwrap_or(Reading::Unknown);
        Some(match reading {
            Reading::SignedOut => How::SignedOut,
            // What keeps us from asking kept the round from working.
            Reading::Unknown => How::Network,
            Reading::Windows(windows) => {
                let until = windows.iter().filter(|window| window.full).map(|window| window.until).max();
                heard.extend(windows.into_iter().map(Heard::Window));
                until.map_or(How::Failed, |until| How::Limit { until: Some(until) })
            }
        })
    }

    fn over(&mut self, how: How, started: bool) -> Over {
        self.is_over = true;
        let conversation = self.conversation();
        // Codex does not say that a conversation is too long. It fails at once, each time.
        let is_stuck =
            how == How::Failed && self.plan.login.brand == Brand::Codex && self.plan.session.is_some() && !self.worked;
        Over {
            how,
            worked: self.worked_for(),
            read: started && self.was_read(conversation.as_deref()),
            goes_on: conversation.is_some() && !is_stuck && !matches!(how, How::TooLong | How::Gone),
        }
    }

    fn was_read(&self, conversation: Option<&Path>) -> bool {
        let Some(message) = &self.plan.message else { return true };
        let Some(text) = conversation.and_then(|path| fs::read(path).ok()) else { return false };
        // A line that was cut is not read by the program either.
        let lines = text.split(|byte| *byte == b'\n').filter_map(|line| std::str::from_utf8(line).ok());
        let is_whole = |line: &str| serde_json::from_str::<Value>(line).ok();
        match self.plan.login.brand {
            Brand::Claude => lines.filter(|line| line.contains(&message.uuid)).any(|line| {
                is_whole(line).is_some_and(|line| line["type"] == "user" && line["uuid"] == message.uuid.as_str())
            }),
            Brand::Codex => {
                let written = Value::from(message.text.trim()).to_string();
                let written = written.trim_matches('"');
                let before = usize::try_from(self.note.before).unwrap_or(usize::MAX);
                let new = text.get(before..).unwrap_or_default().split(|byte| *byte == b'\n');
                new.filter_map(|line| std::str::from_utf8(line).ok())
                    .any(|line| line.contains(written) && is_whole(line).is_some())
            }
        }
    }

    /// Between the first and the last that was written, without the time in which the computer slept.
    fn worked_for(&self) -> Awake {
        let changed = |name| fs::metadata(self.file(name)).and_then(|file| file.modified()).ok();
        let wall = changed("in").zip(changed("out")).and_then(|(from, to)| to.duration_since(from).ok());
        let wall = wall.map_or(0, |wall| wall.as_secs() as Awake);
        // After a restart of the computer its clock begins again.
        awake().checked_sub(self.note.began).map_or(wall, |awake| awake.min(wall))
    }

    /// The log of a job is made right before it starts.
    fn may_still_start(&self) -> bool {
        let log = detached::file(&self.home, &self.job(), "log").and_then(|path| Ok(fs::metadata(path)?.modified()?));
        log.is_ok_and(|made| SystemTime::now().duration_since(made).is_ok_and(|age| age < STARTING))
    }

    fn input(&self) -> Result<String> {
        let text = self.plan.message.as_ref().map_or(GO_ON, |message| &message.text);
        Ok(match self.plan.login.brand {
            Brand::Codex => format!("{text}\n"),
            Brand::Claude => {
                let uuid = self.plan.message.as_ref().map_or_else(new_uuid, |message| Ok(message.uuid.clone()))?;
                let message = json!({ "role": "user", "content": text });
                // `client_composed`: words of the owner that begin with `/` are not a command of the program.
                let line = json!({
                    "type": "user", "message": message, "parent_tool_use_id": null, "uuid": uuid, "client_composed": true,
                });
                format!("{line}\n")
            }
        })
    }

    fn conversation(&self) -> Option<PathBuf> {
        conversation(&self.plan.login, self.note.session.as_deref()?)
    }

    fn save(&self) -> Result<()> {
        Ok(write_atomically(&self.file("json"), &serde_json::to_string(&self.note)?)?)
    }

    fn job(&self) -> String {
        format!("job-round-{}", self.plan.round)
    }

    fn file(&self, extension: &str) -> PathBuf {
        self.home.crew_rounds().join(format!("{}.{extension}", self.plan.round))
    }
}

/// Seconds that the computer was awake since it started.
fn awake() -> Awake {
    powercrew_host::awake().as_secs() as Awake
}

fn new_uuid() -> Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let bits = u128::from_be_bytes(bytes) & !(0xf << 76 | 0x3 << 62) | 0x4 << 76 | 0x2 << 62;
    let text = format!("{bits:032x}");
    Ok([&text[..8], &text[8..12], &text[12..16], &text[16..20], &text[20..]].join("-"))
}

/// The file in which the program keeps this conversation. Both put it some folders deep, under a name that ends with that
/// of the conversation.
fn conversation(login: &Login, session: &str) -> Option<PathBuf> {
    fn find(folder: &Path, end: &str, depth: u32) -> Option<PathBuf> {
        let entries: Vec<PathBuf> = fs::read_dir(folder).ok()?.flatten().map(|entry| entry.path()).collect();
        let is_it = |path: &&PathBuf| path.to_str().is_some_and(|path| path.ends_with(end));
        entries.iter().find(is_it).cloned().or_else(|| {
            let mut folders = entries.iter().filter(|path| depth > 0 && path.is_dir());
            folders.find_map(|folder| find(folder, end, depth - 1))
        })
    }
    find(&accounts::conversations(login).ok()?, &format!("{session}.jsonl"), 3)
}

/// What commands may not read. The places that are open inside of these are named apart.
fn closed(home: &Home, plan: &Plan) -> Result<Vec<PathBuf>> {
    let user = user_home()?;
    let private = PRIVATE.iter().map(|name| user.join(name));
    Ok(private.chain([home.folder().to_owned(), plan.closed.clone()]).collect())
}

/// How both start the tools of the crew.
fn tools(home: &Home) -> Result<Value> {
    Ok(json!({ "command": jobs::this_program()?, "args": ["mcp"], "env": { "POWERCREW_HOME": home.folder() } }))
}

/// Nothing in here is private: others can see it.
fn claude_args(home: &Home, plan: &Plan, session: &str) -> Result<Vec<String>> {
    let mut tools = tools(home)?;
    tools["alwaysLoad"] = true.into();
    let servers = json!({ "mcpServers": { "powercrew": tools } });
    let conversation = if plan.session.is_some() { "--resume" } else { "--session-id" };
    let args = [
        &["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"] as &[&str],
        &[conversation, session, "--allow-account-switch", "--permission-mode", "dontAsk", "--tools", TOOLS],
        // The settings of the owner would open more than this.
        &["--setting-sources", "project", "--strict-mcp-config", "--mcp-config", &servers.to_string()],
        &["--settings", &claude_settings(home, plan)?.to_string()],
    ];
    Ok(args.concat().into_iter().map(ToOwned::to_owned).collect())
}

/// Commands read what is not closed. The tools of the program itself are not in the sandbox, and only see the folder.
fn claude_settings(home: &Home, plan: &Plan) -> Result<Value> {
    let edits = format!("Edit(/{}/**)", plan.folder.display());
    Ok(json!({
        "disableAllHooks": true,
        "permissions": {
            "allow": [edits, "Bash", "Read", "WebSearch", "WebFetch", "mcp__powercrew"],
            "blockReadsOutsideWorkingDirectories": true,
        },
        "sandbox": {
            "enabled": true,
            "failIfUnavailable": true,
            "autoAllowBashIfSandboxed": true,
            "allowUnsandboxedCommands": false,
            "network": { "strictAllowlist": true, "allowedDomains": plan.hosts },
            "filesystem": {
                "denyWrite": [plan.repository],
                "denyRead": closed(home, plan)?,
                "allowRead": [user_home()?, plan.folder, plan.repository],
            },
        },
    }))
}

fn codex_args(home: &Home, plan: &Plan) -> Result<Vec<String>> {
    let mut files: serde_json::Map<String, Value> = closed(home, plan)?
        .into_iter()
        // It makes a place for what it hides, and there may be none for what does not exist.
        .filter(|path| path.exists())
        .map(|path| (path.to_string_lossy().into_owned(), "deny".into()))
        .collect();
    files.insert(plan.folder.to_string_lossy().into_owned(), "write".into());
    files.insert(plan.repository.to_string_lossy().into_owned(), "read".into());
    files.insert(":slash_tmp".into(), "read".into());
    let mut agent = json!({ "extends": ":workspace", "filesystem": files });
    if !plan.hosts.is_empty() {
        let open: serde_json::Map<String, Value> =
            plan.hosts.iter().map(|host| (host.clone(), "allow".into())).collect();
        agent["network"] = json!({ "enabled": true, "domains": open });
    }
    let mut tools = tools(home)?;
    tools["default_tools_approval_mode"] = "approve".into();
    tools["required"] = true.into();
    // What is in the project, such as tools of its own, does not run.
    let stranger = json!({ "trust_level": "untrusted" });
    let projects = json!({ plan.repository.to_string_lossy(): stranger, plan.folder.to_string_lossy(): stranger });
    let settings = [
        ("approval_policy", json!("never")),
        ("default_permissions", json!("agent")),
        ("permissions", json!({ "agent": agent })),
        ("mcp_servers", json!({ "powercrew": tools })),
        ("projects", projects),
        ("shell_environment_policy", json!({ "ignore_default_excludes": false })),
        ("analytics", json!({ "enabled": false })),
        ("check_for_update_on_startup", json!(false)),
    ];
    let mut args: Vec<String> = ["exec", "--json", "--ignore-user-config", "--ignore-rules", "--skip-git-repo-check"]
        .map(ToOwned::to_owned)
        .to_vec();
    if !plan.hosts.is_empty() {
        args.extend(["--enable".to_owned(), "network_proxy".to_owned()]);
    }
    for (name, value) in settings {
        let value = toml::Value::try_from(value).context("cannot write the settings of Codex")?;
        args.extend(["-c".to_owned(), format!("{name}={value}")]);
    }
    if let Some(session) = &plan.session {
        args.extend(["resume".to_owned(), session.clone()]);
    }
    args.push("-".to_owned());
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::accounts::tests::{account, put, stand_in};
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    const WORD: &str = "00000000-0000-4000-8000-00000000000a";

    /// A place with one account of a brand and its stand-in.
    struct Place {
        place: tempfile::TempDir,
        home: Home,
        login: Login,
    }

    impl Place {
        fn new(brand: Brand) -> Place {
            let place = tempfile::tempdir().unwrap();
            let (home, login) = account(place.path(), brand);
            fs::create_dir_all(place.path().join("crew/one/r1")).unwrap();
            Place { place, home, login }
        }

        fn at(path: &Path, brand: Brand) -> (Home, Plan) {
            let home = Home::at(&path.join("h"));
            let login = accounts::prepare(&home, brand, "one").unwrap();
            (home, plan(path, login))
        }

        fn plan(&self, round: RoundId) -> Plan {
            Plan { round, ..plan(self.place.path(), self.login.clone()) }
        }

        fn start(&self, plan: Plan) -> Round {
            Round::start(&self.home, plan).unwrap()
        }

        /// Writes what the stand-in looks for next to itself.
        fn tell(&self, name: &str, text: &str) {
            fs::write(self.home.folder().join("bin").join(name), text).unwrap();
        }

        fn path(&self, name: &str) -> PathBuf {
            self.place.path().join("crew/one/r1").join(name)
        }
    }

    impl Drop for Place {
        /// Nothing of a failed test stays behind.
        fn drop(&mut self) {
            for file in fs::read_dir(self.home.jobs()).into_iter().flatten().flatten() {
                if let Some(name) = file.file_name().to_str().and_then(|name| name.strip_suffix(".json")) {
                    let _ = jobs::signal(&self.home, name, libc::SIGKILL);
                }
            }
        }
    }

    fn plan(place: &Path, login: Login) -> Plan {
        let text = "Make the \"boats\" float\nand keep the \\ é".to_owned();
        Plan {
            round: 1,
            role: Role::Work,
            login,
            folder: place.join("crew/one/r1"),
            repository: place.join("crew/one/repo.git"),
            closed: place.join("crew"),
            hosts: Vec::new(),
            session: None,
            message: Some(Message { uuid: WORD.to_owned(), text }),
        }
    }

    fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(found) = look() {
                return found;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "never happened: {what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn follow(round: &mut Round) -> (Vec<Heard>, Over) {
        let mut all = Vec::new();
        let over = until("the round is over", || {
            let look = round.look().unwrap();
            all.extend(look.heard);
            look.over
        });
        assert!(round.look().unwrap().over.is_none(), "it says so once");
        (all, over)
    }

    fn exists(path: &Path) {
        until("the file is there", || path.exists().then_some(()));
    }

    #[test]
    fn a_round_reads_the_message_works_and_ends() {
        for (brand, session) in
            [(Brand::Claude, None), (Brand::Codex, Some("00000000-0000-7000-8000-000000000001".to_owned()))]
        {
            let place = Place::new(brand);
            let mut round = place.start(place.plan(1));
            let (heard, over) = follow(&mut round);
            assert_eq!((over.how, over.read, over.goes_on), (How::Finished, true, true), "{brand:?}");
            assert!(heard.contains(&Heard::Said("The boat floats.".into())));
            assert!(!heard.iter().any(|heard| matches!(heard, Heard::Ended(_))));
            let named = heard.iter().find_map(|heard| match heard {
                Heard::Began { session, .. } => Some(session.clone()),
                _ => None,
            });
            assert!(session.is_none() || named == session);

            // The same words in an earlier round do not count as read.
            let mut next = Plan { session: named, ..place.plan(2) };
            let (_, over) = follow(&mut place.start(next.clone()));
            assert_eq!((over.how, over.read), (How::Finished, true));
            assert_eq!(fs::read_to_string(place.path("boat.txt")).unwrap(), "floats\nfloats\n");
            put(&place.home, brand, "exit 1");
            next.round = 3;
            next.message.as_mut().unwrap().uuid = WORD.replace('a', "b");
            let (_, over) = follow(&mut place.start(next));
            assert!(!over.read && over.how != How::Finished, "{over:?}");
        }
    }

    /// The service, as far as a round can see it: it starts one and lives until it is killed.
    #[test]
    #[ignore = "other tests start this one as a program of its own"]
    fn as_the_service() {
        let (Ok(place), Ok(brand)) = (std::env::var("PLACE"), std::env::var("BRAND")) else { return };
        let brand = if brand == "Claude" { Brand::Claude } else { Brand::Codex };
        let (home, plan) = Place::at(Path::new(&place), brand);
        let _round = Round::start(&home, plan).unwrap();
        fs::write(Path::new(&place).join("started"), "").unwrap();
        thread::sleep(Duration::from_secs(60));
    }

    fn service(place: &Place) -> std::process::Child {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "crew::round::tests::as_the_service", "--ignored"]).stdout(Stdio::null());
        command.env("PLACE", place.place.path()).env("BRAND", format!("{:?}", place.login.brand));
        command.env("HOME", place.place.path());
        for key in ["ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN", "CODEX_API_KEY", "OPENAI_API_KEY", "POWERCREW_JOB"]
        {
            command.env(key, "made-up");
        }
        command.spawn().unwrap()
    }

    #[test]
    fn a_round_survives_the_service_and_no_key_of_the_service_reaches_it() {
        for brand in [Brand::Claude, Brand::Codex] {
            let place = Place::new(brand);
            let name = format!("{brand:?}").to_lowercase();
            place.tell(
                &format!("{name}.does"),
                "env > env.txt; until [ -e go ]; do sleep 0.02; done; echo on > went-on",
            );
            let mut service = service(&place);
            exists(&place.place.path().join("started"));
            exists(&place.path("env.txt"));
            service.kill().unwrap();
            service.wait().unwrap();
            fs::write(place.path("go"), "").unwrap();
            let (heard, over) = follow(&mut Round::find(&place.home, place.plan(1)));
            assert!(heard.len() > 2 && place.path("went-on").exists(), "{heard:?}");
            assert_eq!((over.how, over.read, over.goes_on), (How::Finished, true, true));
            let known = fs::read_to_string(place.path("env.txt")).unwrap();
            assert!(!known.contains("made-up"), "{known}");
            assert!(known.contains(&format!("={}\n", place.login.folder.as_ref().unwrap().display())), "{known}");
        }
    }

    /// Like the real programs, it takes a moment before it reads the message and before it answers.
    fn slowly(place: &Place) {
        put(&place.home, place.login.brand, &format!("sleep 0.04\n{}", stand_in(place.login.brand)));
        for does in ["claude.does", "codex.does"] {
            place.tell(does, "sleep 0.04");
        }
    }

    /// What the service does after a cut: words that were not read are sent again, and the others are not. Gives the first
    /// end.
    fn goes_on_after_a_cut(place: &Place) -> Over {
        let mut round = Round::find(&place.home, place.plan(1));
        let (_, first) = follow(&mut round);
        let (mut over, mut number) = (first, 1);
        while over.how != How::Finished {
            number += 1;
            assert!(number < 4, "{over:?}");
            let session = round.note.session.clone().filter(|_| over.goes_on);
            let message = place.plan(1).message.filter(|_| !over.read || session.is_none());
            round = place.start(Plan { session, message, ..place.plan(number) });
            over = follow(&mut round).1;
        }
        let conversation = fs::read_to_string(round.conversation().unwrap()).unwrap();
        let word = if place.login.brand == Brand::Claude { WORD } else { "keep the" };
        assert_eq!(conversation.matches(word).count(), 1, "{conversation}");
        first
    }

    #[test]
    fn a_message_is_never_there_twice_after_the_service_is_killed_at_any_moment() {
        for delay in (0..40).step_by(3) {
            let place = Place::new(if delay % 2 == 0 { Brand::Claude } else { Brand::Codex });
            slowly(&place);
            let mut service = service(&place);
            thread::sleep(Duration::from_millis(delay));
            service.kill().unwrap();
            service.wait().unwrap();
            let over = goes_on_after_a_cut(&place);
            assert!(matches!(over.how, How::Finished | How::Restarted), "{over:?}");
        }
    }

    #[test]
    fn a_message_is_never_there_twice_after_the_round_is_killed_at_any_moment() {
        for delay in (0..90).step_by(7) {
            let place = Place::new(if delay % 2 == 0 { Brand::Claude } else { Brand::Codex });
            slowly(&place);
            drop(place.start(place.plan(1)));
            thread::sleep(Duration::from_millis(delay));
            jobs::signal(&place.home, "job-round-1", libc::SIGKILL).unwrap();
            goes_on_after_a_cut(&place);
        }
    }

    #[test]
    fn what_was_read_before_a_cut_is_known() {
        for brand in [Brand::Claude, Brand::Codex] {
            for read in [false, true] {
                let place = Place::new(brand);
                let wait = "echo > ready; while :; do sleep 0.05; done\n";
                let before = if read { "" } else { wait };
                put(&place.home, brand, &format!("{before}{}", stand_in(brand)));
                place.tell(if brand == Brand::Claude { "claude.does" } else { "codex.does" }, wait);
                drop(place.start(place.plan(1)));
                exists(&place.path("ready"));
                jobs::signal(&place.home, "job-round-1", libc::SIGKILL).unwrap();
                slowly(&place);
                let over = goes_on_after_a_cut(&place);
                assert_eq!((over.how, over.read, over.goes_on), (How::Cut, read, read), "{brand:?}");
            }
        }
    }

    #[test]
    fn a_round_that_never_started_says_so() {
        let place = Place::new(Brand::Claude);
        let (heard, over) = follow(&mut Round::find(&place.home, place.plan(1)));
        assert_eq!((heard.len(), over.how, over.read, over.goes_on), (0, How::Restarted, false, false));
    }

    #[test]
    fn what_cannot_start_is_an_error_and_leaves_nothing_running() {
        let place = Place::new(Brand::Claude);
        fs::remove_file(place.home.folder().join("bin/claude")).unwrap();
        assert!(Round::start(&place.home, place.plan(1)).is_err());
        assert_eq!(jobs::look(&place.home, "job-round-1").unwrap(), State::Unknown);
    }

    #[test]
    fn a_stop_asks_then_insists_and_then_ends_it() {
        let wait = "echo > ready; while :; do sleep 0.05; done";
        for (steps, traps) in [
            (1, "trap 'echo > int; exit 0' INT;"),
            (2, "trap 'echo > int' INT; trap 'echo > term; exit 0' TERM;"),
            (3, "trap 'echo > int' INT; trap 'echo > term' TERM;"),
        ] {
            let place = Place::new(Brand::Claude);
            put(&place.home, Brand::Claude, &format!("{traps} {wait}"));
            let mut round = place.start(place.plan(1));
            exists(&place.path("ready"));
            round.look().unwrap();
            let asked = Instant::now();
            round.stop();
            round.stop();
            assert!(asked.elapsed() < Duration::from_secs(2), "it comes back at once");
            exists(&place.path("int"));
            if steps > 1 {
                assert!(round.look().unwrap().over.is_none());
                assert!(!place.path("term").exists());
                // Ten seconds go by, and the service is another one.
                let (how, since) = round.note.stop.unwrap();
                round.note.stop = Some((how, since - 10));
                round.save().unwrap();
                round = Round::find(&place.home, place.plan(1));
                round.look().unwrap();
                exists(&place.path("term"));
            }
            if steps > 2 {
                assert!(round.look().unwrap().over.is_none());
                round.note.stop = round.note.stop.map(|(how, since)| (how, since - 5));
            }
            assert_eq!(follow(&mut round).1.how, How::Stopped, "{steps}");
        }
    }

    #[test]
    fn a_round_that_would_be_billed_is_stopped_at_once() {
        let place = Place::new(Brand::Claude);
        let line = r#"{"type":"system","subtype":"init","session_id":"one","apiKeySource":"ANTHROPIC_API_KEY"}"#;
        put(&place.home, Brand::Claude, &format!("echo '{line}'; exec sleep 60"));
        let (heard, over) = follow(&mut place.start(place.plan(1)));
        assert_eq!(heard.last(), Some(&Heard::Began { session: "one".into(), on_plan: Some(false) }));
        assert_eq!(over.how, How::Unfit);
    }

    #[test]
    fn a_silent_an_endless_and_a_lingering_round_are_stopped() {
        let end = r#"{"type":"result","is_error":false}"#;
        for (says, how) in [("", How::Silent), ("", How::Overtime), (end, How::Finished)] {
            let place = Place::new(Brand::Claude);
            put(&place.home, Brand::Claude, &format!("echo '{says}'; echo > ready; exec sleep 60"));
            let mut round = place.start(place.plan(1));
            exists(&place.path("ready"));
            assert!(round.look().unwrap().over.is_none());
            // The computer may have been on for less than that, so the limit of the round moves and not the clock.
            let later = |past: Awake| awake().checked_sub(past);
            let moved = match how {
                How::Silent => later(SILENCE).map(|at| round.heard_at = at),
                How::Overtime => later(LONGEST).map(|at| round.note.began = at),
                _ => later(GOODBYE).map(|at| round.heard_at = at),
            };
            if moved.is_some() {
                assert_eq!(follow(&mut round).1.how, how);
            }
        }
    }

    #[test]
    fn a_round_is_over_when_all_that_it_started_is_gone() {
        let place = Place::new(Brand::Claude);
        let stays = "trap '' TERM; echo $$ > pid; while :; do sleep 0.05; done";
        fs::write(place.path("stays.sh"), stays).unwrap();
        place.tell("claude.does", "sh stays.sh & until [ -e go ]; do sleep 0.02; done");
        let mut round = place.start(place.plan(1));
        exists(&place.path("pid"));
        until("the round knows it", || {
            round.look().unwrap();
            (round.note.family.len() >= 4).then_some(())
        });
        let pid = || fs::read_to_string(place.path("pid")).ok()?.trim().parse::<i32>().ok();
        let pid = until("it says who it is", pid);
        fs::write(place.path("go"), "").unwrap();
        until("the agent is gone", || {
            assert!(round.look().unwrap().over.is_none());
            round.leaving
        });
        assert!(powercrew_host::process(pid).is_some());
        assert_eq!(follow(&mut round).1.how, How::Finished);
        assert!(powercrew_host::process(pid).is_none_or(|process| process.zombie));
    }

    #[test]
    fn a_failure_of_codex_is_explained_by_its_windows() {
        let usage = |used: u8| {
            format!(r#"{{"primary":{{"usedPercent":{used},"windowDurationMins":300,"resetsAt":1800010800}}}}"#)
        };
        let failed = include_str!("../../../core/tests/heard/codex-limit.jsonl");
        for (usage, how, goes_on) in [
            (Some(usage(100)), How::Limit { until: Some(1_800_010_800) }, true),
            (Some(usage(30)), How::Failed, false),
            (Some("{}".to_owned()), How::Network, true),
            (None, How::SignedOut, true),
        ] {
            let place = Place::new(Brand::Codex);
            place.tell("codex.says", failed);
            if let Some(usage) = usage {
                place.tell("codex.usage", &usage);
            }
            // The conversation was there before, and it failed without doing anything.
            let plan = Plan { session: Some("00000000-0000-7000-8000-000000000001".into()), ..place.plan(1) };
            let (_, over) = follow(&mut place.start(plan));
            assert_eq!((over.how, over.goes_on, over.read), (how, goes_on, true));
        }
    }

    #[test]
    fn an_end_without_a_word_is_told_from_its_code() {
        for (brand, script, session, how) in [
            (Brand::Claude, "exit 75", None, How::Memory),
            (Brand::Claude, "exit 130", None, How::Stopped),
            (Brand::Claude, "exit 1", None, How::Failed),
            (Brand::Claude, "exit 0", None, How::Cut),
            (Brand::Claude, "kill -9 $$", None, How::Cut),
            (Brand::Codex, "exit 1", Some("not-there"), How::Gone),
        ] {
            let place = Place::new(brand);
            put(&place.home, brand, script);
            let plan = Plan { session: session.map(Into::into), ..place.plan(1) };
            let (_, over) = follow(&mut place.start(plan));
            assert_eq!((over.how, over.goes_on), (how, false), "{script}");
        }
    }

    #[test]
    fn a_round_that_the_computer_took_along_was_restarted() {
        let place = Place::new(Brand::Claude);
        put(&place.home, Brand::Claude, "echo > ready; exec sleep 60");
        let mut round = place.start(place.plan(1));
        exists(&place.path("ready"));
        round.look().unwrap();
        // The clock of the computer began again, and nobody wrote down how the round ended.
        round.note.began = Awake::MAX;
        round.save().unwrap();
        let (pid, start) = jobs::watcher(&place.home, "job-round-1").unwrap();
        powercrew_host::signal(pid, start, libc::SIGKILL).unwrap();
        let (_, over) = follow(&mut Round::find(&place.home, place.plan(1)));
        assert_eq!((over.how, over.read), (How::Restarted, false));
    }

    #[test]
    fn a_message_that_was_cut_while_it_was_written_was_not_read() {
        let place = Place::new(Brand::Claude);
        put(&place.home, Brand::Claude, "exit 1");
        let folder = accounts::conversations(&place.login).unwrap().join("one");
        fs::create_dir_all(&folder).unwrap();
        let plan = Plan { session: Some("talk".into()), ..place.plan(1) };
        let whole = format!(r#"{{"type":"user","uuid":"{WORD}","message":{{"content":"Float"}}}}"#);
        for (text, read) in [(&whole[..60], false), (&whole, true)] {
            fs::write(folder.join("talk.jsonl"), text).unwrap();
            let round = Round::new(&place.home, plan.clone(), Note { session: Some("talk".into()), ..Note::default() });
            assert_eq!(round.was_read(round.conversation().as_deref()), read, "{text}");
        }
    }

    #[test]
    fn the_command_holds_no_words_of_the_owner_and_closes_what_is_private() {
        let place = tempfile::tempdir().unwrap();
        let (home, mut plan) = Place::at(place.path(), Brand::Claude);
        plan.hosts = vec!["packages.example.com".into()];
        for folder in [&plan.folder, &plan.repository] {
            fs::create_dir_all(folder).unwrap();
        }
        let user = user_home().unwrap().join(".ssh");
        let settings = claude_settings(&home, &plan).unwrap();
        let files = &settings["sandbox"]["filesystem"];
        for closed in [home.folder(), &user, &plan.closed] {
            assert!(files["denyRead"].as_array().unwrap().contains(&json!(closed)), "{settings}");
        }
        let all = claude_args(&home, &plan, "talk").unwrap().join(" ");
        assert!(all.contains("--session-id talk") && !all.contains("float"), "{all}");

        plan.session = Some("talk".into());
        let args = codex_args(&home, &plan).unwrap();
        assert!(!args.join(" ").contains("float") && args.ends_with(&["resume".into(), "talk".into(), "-".into()]));
        let text: String = args.iter().filter(|arg| arg.contains('=')).map(|arg| format!("{arg}\n")).collect();
        let settings: toml::Table = toml::from_str(&text).unwrap();
        let agent = &settings["permissions"]["agent"];
        let access = |path: &Path| agent["filesystem"][path.to_str().unwrap()].as_str().unwrap();
        assert_eq!((access(home.folder()), access(&plan.closed)), ("deny", "deny"));
        assert_eq!((access(&plan.folder), access(&plan.repository)), ("write", "read"));
        assert_eq!(agent["network"]["domains"]["packages.example.com"].as_str(), Some("allow"));
    }

    #[test]
    fn a_new_name_is_one_that_claude_takes() {
        let (one, other) = (new_uuid().unwrap(), new_uuid().unwrap());
        assert_ne!(one, other);
        assert_eq!(one.split('-').map(str::len).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
        assert!(one.as_bytes()[14] == b'4' && b"89ab".contains(&one.as_bytes()[19]), "{one}");
    }
}
