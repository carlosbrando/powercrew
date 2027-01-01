//! Turns what clients say and what the machine shows into decisions of the governor, and carries them out.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::SystemTime;

use anyhow::Result;
use powercrew_core::classify::{AGENTS, Sighting};
use powercrew_core::governor::{Action, Block, EndWhy, Governor, JobId, Mode, Request, State};
use powercrew_core::kinds::{self, Kinds, claim};
use powercrew_core::pressure::Reading;
use powercrew_core::proto::{
    Doing, Enter, HEARTBEAT, JobView, OLDEST, OutsideView, PROTOCOL, Picture, ProcId, ToClient, ToService,
};
use powercrew_core::{MINUTE, Millis, SECOND};
use powercrew_host::Tree;
use tokio::sync::mpsc;

use super::Event;
use super::helpers::{self, Awake, close_editor, end_family, log, notify};
use super::scan::{Anchor, Look, Loose, Watcher, identify, loose, owners};
use crate::paths::Home;
use crate::settings::{self, Settings};
use crate::shim;
use crate::store::{Event as Happened, Live, Minute, Outcome, Run, Store};
use crate::text::{self, Lang};

pub type ConnId = u64;

struct Conn {
    pid: Option<i32>,
    out: mpsc::Sender<ToClient>,
    greeted: bool,
    job: Option<JobId>,
}

/// What the service knows about a job that the rules do not need.
struct Tracked {
    conn: Option<ConnId>,
    /// The process that watches the command, which is the client on the other side of `conn`.
    watcher: Option<ProcId>,
    /// The command itself.
    root: Option<ProcId>,
    members: HashMap<i32, u64>,
    /// The name under which its figures are remembered.
    work: String,
    /// The order to end it, repeated if the client was away when it was given.
    end: Option<(bool, EndWhy)>,
    /// The name of a detached job.
    name: Option<String>,
}

/// Whose Editor has a project open.
#[derive(Clone, Copy)]
enum OpenEditor {
    Ours,
    TheOwners,
}

pub struct Engine {
    home: Home,
    settings: Settings,
    /// When the settings were last looked at, and the time of the file then.
    settings_read: (Millis, Option<SystemTime>),
    kinds: Kinds,
    lang: Lang,
    governor: Governor,
    store: Store,
    events: mpsc::Sender<Event>,
    conns: HashMap<ConnId, Conn>,
    jobs: HashMap<JobId, Tracked>,
    watcher: Watcher,
    /// Commands that work inside an open Editor, and the project of that Editor.
    users: HashMap<(i32, u64), String>,
    loose: Vec<(Loose, u64)>,
    born: Millis,
    /// Jobs of before a restart present themselves again. Until then, nothing new starts.
    settled_at: Millis,
    disk: (Millis, powercrew_host::Disk),
    power: Option<bool>,
    power_asked: Option<Millis>,
    power_pending: bool,
    awake: Awake,
    scanned: Option<Millis>,
    beat: Millis,
    minute: Minute,
    minute_began: Millis,
    ticked: Option<Millis>,
    pruned: Option<Millis>,
    noticed: HashMap<&'static str, Millis>,
    blind_said: bool,
}

const NOTICE_EVERY: Millis = 15 * MINUTE;
const COMES_BACK_WITHIN: Millis = 5 * SECOND;
/// With nothing running through us, the processes are looked at less often.
const SCAN_WHEN_IDLE: Millis = 5 * SECOND;

fn now() -> Millis {
    powercrew_host::awake().as_millis() as Millis
}

/// The same folder is written in many ways.
fn canonical(project: &str) -> String {
    std::fs::canonicalize(project)
        .map_or_else(|_| project.trim_end_matches('/').to_owned(), |path| path.to_string_lossy().into_owned())
}

impl Engine {
    pub fn new(home: Home, events: mpsc::Sender<Event>) -> Result<Engine> {
        let settings = Settings::load(&home).unwrap_or_else(|error| {
            log(&format!("{error:#}; using the starting settings"));
            Settings::starting(&home)
        });
        let settings_read = helpers::changed_at(&home.settings());
        let store = Store::open(&home.database()).or_else(|error| {
            log(&format!("{error:#}; until the next start, nothing is remembered"));
            Store::in_memory()
        })?;
        let memory = helpers::memory()?;
        let disk = powercrew_host::disk(home.folder())?;
        let governor = Governor::new(settings.limits(memory.ram, disk.total), settings.mode, store.first_job()?);
        let now = now();
        let mut engine = Engine {
            kinds: settings.kinds(),
            lang: Lang::choose(settings.language),
            settings_read: (now, settings_read),
            home,
            settings,
            governor,
            store,
            events,
            conns: HashMap::new(),
            jobs: HashMap::new(),
            watcher: Watcher::new(helpers::pretended_folder()),
            users: HashMap::new(),
            loose: Vec::new(),
            born: now,
            settled_at: now,
            disk: (now, disk),
            power: None,
            power_asked: None,
            power_pending: false,
            awake: Awake::default(),
            scanned: None,
            beat: now,
            minute: Minute { level: 100, ..Minute::default() },
            minute_began: now,
            ticked: None,
            pruned: None,
            noticed: HashMap::new(),
            blind_said: false,
        };
        engine.meet_survivors(now)?;
        engine.tick();
        Ok(engine)
    }

    /// Jobs that were running when the service stopped. Those with a watcher come back by themselves. Agents and warm
    /// Editors are taken in here, because they never speak. The others have nobody left to wait for them.
    fn meet_survivors(&mut self, now: Millis) -> Result<()> {
        if helpers::somebody_runs_alone(&self.home.solo_lock()) {
            self.settled_at = now + COMES_BACK_WITHIN;
        }
        let tree = Tree::read()?;
        for Live { job, root, watcher } in self.store.take_live()? {
            if root == watcher {
                if tree.is_alive(root.pid, root.start) {
                    self.take_back(now, job, root);
                }
            } else if tree.is_alive(watcher.pid, watcher.start) {
                self.settled_at = now + COMES_BACK_WITHIN;
            } else if tree.is_alive(root.pid, root.start) {
                end_family(tree.family(root.pid).iter().map(|process| (process.pid, process.start)).collect());
            }
        }
        Ok(())
    }

    /// An agent or a warm Editor from before the restart.
    fn take_back(&mut self, now: Millis, job: JobId, root: ProcId) {
        let Some(exe) = powercrew_host::executable(root.pid) else { return };
        let Look::Known(sighting) = identify(root.pid, &exe.to_string_lossy()) else { return };
        let kind = self.kinds.get(&sighting.kind);
        let (agent, lingers) = (kind.agent, kind.lingers);
        if !agent && !lingers {
            return;
        }
        let name = exe.file_stem().unwrap_or_default().to_string_lossy();
        let label = if AGENTS.contains(&name.as_ref()) { name.into_owned() } else { sighting.kind.clone() };
        let enter = Enter { label, kind: sighting.kind, project: sighting.project, agent, ..Enter::default() };
        let (request, work) = self.request(enter, None);
        let job = self.governor.take_in(now, Some(job), request, false);
        if lingers {
            self.governor.linger(now, job);
        }
        self.jobs.insert(job, Tracked { watcher: agent.then_some(root), ..tracked(None, Some(root), work) });
        self.note(|store| store.set_live(&Live { job, root, watcher: root }));
    }

    // ---- What clients say ----

    pub fn handle(&mut self, event: Event) {
        match event {
            Event::Opened { conn, pid, out } => {
                self.conns.insert(conn, Conn { pid, out, greeted: false, job: None });
            }
            Event::Said { conn, message } => self.hear(conn, message),
            Event::Closed { conn } => self.hang_up(conn),
            Event::Power(power) => {
                self.power = power;
                self.power_pending = false;
                self.awake.set(self.settings.keep_awake && self.governor.mode != Mode::Off && power == Some(true));
            }
        }
    }

    /// A client that stopped reading is treated as one that left.
    fn tell(&mut self, conn: ConnId, message: ToClient) {
        if self.conns.get(&conn).is_some_and(|conn| conn.out.try_send(message).is_err()) {
            self.hang_up(conn);
        }
    }

    fn tell_job(&mut self, job: JobId, message: ToClient) {
        if let Some(conn) = self.jobs.get(&job).and_then(|tracked| tracked.conn) {
            self.tell(conn, message);
        }
    }

    fn hear(&mut self, conn: ConnId, message: ToService) {
        let Some(client) = self.conns.get_mut(&conn) else { return };
        if let ToService::Hello { protocol, version } = &message {
            let answer = if *protocol < OLDEST {
                ToClient::Failed {
                    message: self.lang.pick(
                        format!("this powercrew ({version}) is older than the service. Run `powercrew update`"),
                        format!("este powercrew ({version}) é mais antigo que o serviço. Rode `powercrew update`"),
                    ),
                }
            } else {
                client.greeted = true;
                let version = env!("CARGO_PKG_VERSION").to_owned();
                ToClient::Welcome { protocol: PROTOCOL, version, mode: self.governor.mode }
            };
            return self.tell(conn, answer);
        }
        if !client.greeted {
            return self.tell(conn, ToClient::Failed { message: "say hello first".into() });
        }
        let now = now();
        let job = client.job;
        match message {
            ToService::Hello { .. } => {}
            ToService::Enter(_) | ToService::Back { .. } if job.is_some() => {
                self.tell(conn, ToClient::Failed { message: "this connection already has a job".into() });
            }
            ToService::Enter(enter) => self.enter(now, conn, enter),
            ToService::Back { job, enter, root, frozen, ran } => {
                self.welcome_back(now, conn, job, enter, root, frozen, ran)
            }
            ToService::Started { root } => {
                let watcher = self.peer(conn);
                if let Some((job, tracked)) = job.and_then(|job| Some((job, self.jobs.get_mut(&job)?))) {
                    tracked.root = Some(root);
                    tracked.members.insert(root.pid, root.start);
                    tracked.watcher = watcher;
                    if let Some(watcher) = watcher {
                        self.note(|store| store.set_live(&Live { job, root, watcher }));
                    }
                    self.absorb(job, root);
                }
            }
            ToService::Exited { code, signal } => {
                if let Some(job) = job {
                    self.over(now, job, code.or(signal.map(|signal| 128 + signal)));
                }
            }
            ToService::Leave { hold } => {
                if let Some(job) = job {
                    self.governor.leave(now, job, hold);
                    // The turn may have been given in this very moment, and nothing was started with it.
                    if self.governor.job(job).is_some_and(|job| !matches!(job.state, State::Held { .. })) {
                        self.governor.finish(job);
                    }
                    self.forget(job);
                }
            }
            ToService::Did { frozen } => {
                if let Some(job) = job {
                    self.governor.did(now, job, frozen);
                }
            }
            ToService::Uses { project } => {
                self.uses(now, conn, canonical(&project));
                self.tell(conn, ToClient::Done);
            }
            ToService::Look => {
                let picture = self.picture(now);
                self.tell(conn, ToClient::Picture(Box::new(picture)));
            }
            ToService::Report { hours } => {
                let answer = match self.store.report(hours, self.governor.reading().ram) {
                    Ok(report) => ToClient::Report(Box::new(report)),
                    Err(error) => ToClient::Failed { message: format!("{error:#}") },
                };
                self.tell(conn, answer);
            }
            ToService::SetMode { mode } => {
                // Whatever the file looks like, `powercrew off` is the way out.
                self.settings.mode = mode;
                self.apply_settings(now);
                let answer = match settings::change(&self.home, "mode", mode.name()) {
                    Ok(()) => ToClient::Done,
                    Err(error) => ToClient::Failed { message: text::not_written(self.lang, mode, &error) },
                };
                self.tell(conn, answer);
            }
            ToService::Stop { job } => {
                let answer = self.stop(now, job);
                self.tell(conn, answer);
            }
        }
        self.decide(now);
    }

    fn peer(&self, conn: ConnId) -> Option<ProcId> {
        let pid = self.conns.get(&conn)?.pid?;
        powercrew_host::process(pid).map(|process| ProcId { pid, start: process.start })
    }

    /// Takes up what the owner changed in the file. With a mistake in it, what was there before stays.
    fn read_settings(&mut self, now: Millis) {
        let changed = helpers::changed_at(&self.home.settings());
        if changed == self.settings_read.1 {
            return;
        }
        self.settings_read.1 = changed;
        match Settings::load(&self.home) {
            Ok(settings) if settings != self.settings => {
                log("the settings changed");
                self.settings = settings;
                self.apply_settings(now);
            }
            Ok(_) => {}
            Err(error) => log(&format!("{error:#}; the settings stay as they were")),
        }
    }

    fn apply_settings(&mut self, now: Millis) {
        self.kinds = self.settings.kinds();
        self.lang = Lang::choose(self.settings.language);
        let ram = self.governor.reading().ram;
        self.governor.limits = self.settings.limits(ram, self.disk.1.total);
        if self.settings.mode < Mode::Full {
            // Nobody would ever resume them.
            self.thaw_everyone(now);
        }
        if self.governor.mode != self.settings.mode {
            log(&format!("the mode is now {}", self.settings.mode.name()));
        }
        self.governor.mode = self.settings.mode;
        self.power_asked = None;
        if self.settings.mode == Mode::Off || !self.settings.keep_awake {
            self.awake.set(false);
        }
    }

    fn thaw_everyone(&mut self, now: Millis) {
        let frozen = |job: &&powercrew_core::governor::Job| matches!(job.state, State::Frozen { .. });
        let frozen: Vec<JobId> = self.governor.jobs().filter(frozen).map(|job| job.id).collect();
        for job in frozen {
            self.governor.did(now, job, false);
            self.tell_job(job, ToClient::Thaw);
        }
    }

    pub fn say_goodbye(&mut self) {
        self.thaw_everyone(now());
        self.awake.set(false);
    }

    /// The Editor of this project is in use for as long as the client runs.
    fn uses(&mut self, now: Millis, conn: ConnId, project: String) {
        self.governor.touch(now, &project);
        if let Some(user) = self.peer(conn) {
            self.users.insert((user.pid, user.start), project);
        }
    }

    fn enter(&mut self, now: Millis, conn: ConnId, enter: Enter) {
        let parent = self.parent_of(conn, enter.parent);
        let (joins, name) = (enter.joins, enter.name.clone());
        let (request, work) = self.request(enter, parent);
        if let (true, Some(project)) = (joins, request.project.clone()) {
            self.uses(now, conn, project);
        }
        let job = self.governor.enter(now, request);
        self.note(|store| store.set_last_job(job));
        self.jobs.insert(job, Tracked { name, ..tracked(Some(conn), None, work) });
        if let Some(client) = self.conns.get_mut(&conn) {
            client.job = Some(job);
        }
    }

    /// The job that a client runs inside of. Where its process stands counts more than what it says, because a variable
    /// is inherited by things that outlive the job.
    fn parent_of(&self, conn: ConnId, said: Option<JobId>) -> Option<JobId> {
        let is_live = |job: &JobId| {
            self.governor.job(*job).is_some_and(|job| !matches!(job.state, State::Waiting | State::Held { .. }))
        };
        let above = self.conns.get(&conn).and_then(|conn| conn.pid).and_then(|pid| {
            let tree = Tree::read().ok()?;
            let owners = owners(&tree, &self.anchors());
            owners.get(&pid).copied()
        });
        above.filter(is_live).or(said.filter(is_live))
    }

    fn request(&self, enter: Enter, parent: Option<JobId>) -> (Request, String) {
        let kind = self.kinds.get(&enter.kind);
        let project = enter.project.as_deref().map(canonical);
        let starting = enter.starting_memory.unwrap_or(kind.memory);
        let editor = project.as_deref().filter(|_| enter.joins).and_then(|project| self.open_editor(project));
        // Inside an open Editor the same command costs something else, and must not teach us what it costs alone.
        let label = if editor.is_some() { format!("{} in the Editor", enter.label) } else { enter.label };
        let work = self.store.work(&enter.kind, &label, project.as_deref());
        let inside = editor.map(|editor| match editor {
            OpenEditor::Ours => 0,
            OpenEditor::TheOwners => starting / 2,
        });
        let memory = enter.memory.or(inside).unwrap_or_else(|| {
            let peaks = self.store.peaks(&work).unwrap_or_else(|error| {
                log(&format!("cannot remember the last runs: {error:#}"));
                Vec::new()
            });
            kinds::forecast(&peaks, starting)
        });
        let needs = enter.needs.as_deref().unwrap_or(&kind.needs);
        let needs = if editor.is_some() { &[] } else { needs };
        let request = Request {
            claims: needs.iter().map(|need| claim(need, project.as_deref())).collect(),
            kind: text::plain(&enter.kind),
            label: text::plain(&label),
            project,
            priority: enter.priority,
            parent,
            memory,
            disk: enter.disk.unwrap_or(kind.disk),
            agent: enter.agent,
            repeatable: enter.repeatable.unwrap_or(kind.repeatable),
            waited: enter.waited,
            attempt: enter.attempt,
            ticket: enter.ticket,
        };
        (request, work)
    }

    fn open_editor(&self, project: &str) -> Option<OpenEditor> {
        let is_ours = |job: &powercrew_core::governor::Job| {
            matches!(job.state, State::Resident { .. }) && job.request.project.as_deref() == Some(project)
        };
        let is_theirs = |sighting: &Sighting| {
            self.kinds.get(&sighting.kind).lingers
                && sighting.project.as_deref().map(canonical).as_deref() == Some(project)
        };
        if self.governor.jobs().any(is_ours) {
            Some(OpenEditor::Ours)
        } else if self.loose.iter().any(|(loose, _)| is_theirs(&loose.sighting)) {
            Some(OpenEditor::TheOwners)
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments, reason = "the fields of one message")]
    fn welcome_back(
        &mut self,
        now: Millis,
        conn: ConnId,
        known: Option<JobId>,
        enter: Enter,
        root: ProcId,
        frozen: bool,
        ran: Millis,
    ) {
        let same = known.filter(|job| self.jobs.get(job).is_some_and(|tracked| tracked.root == Some(root)));
        let job = same.unwrap_or_else(|| {
            // The script it runs inside of may present itself later.
            let parent = self.parent_of(conn, enter.parent).or(enter.parent);
            let name = enter.name.clone();
            let (request, work) = self.request(enter, parent);
            let job = self.governor.take_in(now.saturating_sub(ran), known, request, false);
            self.jobs.insert(job, Tracked { name, ..tracked(None, Some(root), work) });
            job
        });
        self.absorb(job, root);
        self.note(|store| store.set_last_job(job));
        let watcher = self.peer(conn);
        let Some(tracked) = self.jobs.get_mut(&job) else { return };
        tracked.conn = Some(conn);
        tracked.watcher = watcher;
        let end = tracked.end;
        if let Some(client) = self.conns.get_mut(&conn) {
            client.job = Some(job);
        }
        if let Some(watcher) = watcher {
            self.note(|store| store.set_live(&Live { job, root, watcher }));
        }
        self.tell(conn, ToClient::Go { job });
        // Orders given while it was away.
        let should_freeze = self.governor.job(job).is_some_and(|job| matches!(job.state, State::Frozen { .. }));
        if let Some((again, why)) = end {
            let members = self.family_members(job);
            self.tell(conn, ToClient::End { members, again, why });
        } else if frozen && !should_freeze {
            if self.governor.mode == Mode::Full {
                self.governor.did(now, job, true);
            } else {
                self.tell(conn, ToClient::Thaw);
            }
        } else if !frozen && should_freeze {
            self.governor.did(now, job, false);
        }
    }

    /// A look at the processes can come between the start of a command and the message about it. What was taken for work
    /// that did not ask is then this job.
    fn absorb(&mut self, job: JobId, root: ProcId) {
        if self.governor.job(job).is_none_or(|job| job.request.agent) {
            return;
        }
        let adopted: Vec<(JobId, i32)> = self
            .governor
            .jobs()
            .filter(|other| other.adopted)
            .filter_map(|other| Some((other.id, self.jobs.get(&other.id)?.root?.pid)))
            .collect();
        if adopted.is_empty() {
            return;
        }
        let Ok(tree) = Tree::read() else { return };
        for (other, pid) in adopted {
            if pid == root.pid || tree.ancestors(pid).any(|above| above.pid == root.pid) {
                self.governor.finish(other);
                self.forget(other);
            }
        }
    }

    fn hang_up(&mut self, conn: ConnId) {
        let Some(client) = self.conns.remove(&conn) else { return };
        let Some(job) = client.job else { return };
        let now = now();
        let Some(tracked) = self.jobs.get_mut(&job) else { return };
        if tracked.conn != Some(conn) {
            return;
        }
        tracked.conn = None;
        let started = tracked.root.is_some();
        match self.governor.job(job).map(|job| job.state) {
            Some(State::Waiting) => {
                self.governor.leave(now, job, false);
                self.forget(job);
            }
            // The rest is looked after by `follow`, which knows the job by its processes.
            Some(_) if started => {}
            _ => {
                self.governor.finish(job);
                self.forget(job);
            }
        }
        self.decide(now);
    }

    fn stop(&mut self, now: Millis, job: JobId) -> ToClient {
        if self.governor.job(job).is_some_and(|job| job.state == State::Waiting) {
            self.tell_job(job, ToClient::End { members: Vec::new(), again: false, why: EndWhy::Asked });
            self.governor.leave(now, job, false);
            self.forget(job);
            return ToClient::Done;
        }
        match self.governor.stop(now, job) {
            Some(action) => {
                self.carry_out(now, action);
                ToClient::Done
            }
            None => ToClient::Failed {
                message: self
                    .lang
                    .pick(
                        "there is no such job, or it was not started by powercrew",
                        "esse trabalho não existe, ou não foi o powercrew que abriu",
                    )
                    .into(),
            },
        }
    }

    // ---- What the machine shows ----

    pub fn tick(&mut self) {
        let now = now();
        if now.saturating_sub(self.settings_read.0) >= 2 * SECOND {
            self.settings_read.0 = now;
            self.read_settings(now);
        }
        let busy = self.jobs.values().any(|tracked| tracked.root.is_some());
        let settles = !self.is_settled() && now >= self.settled_at;
        if settles {
            self.governor.forget_background();
        }
        if busy || settles || self.scanned.is_none_or(|at| now.saturating_sub(at) >= SCAN_WHEN_IDLE) {
            self.scanned = Some(now);
            match Tree::read() {
                Ok(tree) => self.scan(now, &tree),
                Err(error) => log(&format!("cannot list the processes: {error}")),
            }
        }
        self.read(now);
        self.decide(now);
        self.ask_about_power(now);
        if now.saturating_sub(self.beat) >= HEARTBEAT {
            self.beat = now;
            let with_jobs: Vec<ConnId> =
                self.conns.iter().filter(|(_, conn)| conn.job.is_some()).map(|(id, _)| *id).collect();
            for conn in with_jobs {
                self.tell(conn, ToClient::Beat);
            }
        }
        if self.pruned.is_none_or(|at| now.saturating_sub(at) >= 24 * 60 * MINUTE) {
            self.pruned = Some(now);
            self.note(Store::forget_old);
            helpers::keep_log_small(&self.home);
        }
    }

    /// Whether the jobs of before a restart had time to come back, and what is running was looked at since.
    fn is_settled(&self) -> bool {
        self.scanned.is_some_and(|at| at >= self.settled_at)
    }

    fn anchors(&self) -> Vec<Anchor> {
        let anchor = |(job, tracked): (&JobId, &Tracked)| {
            Some(Anchor { job: *job, root: tracked.root?, members: tracked.members.clone() })
        };
        self.jobs.iter().filter_map(anchor).collect()
    }

    fn scan(&mut self, now: Millis, tree: &Tree) {
        let owners_now = owners(tree, &self.anchors());
        for tracked in self.jobs.values_mut() {
            tracked.members.retain(|pid, start| tree.is_alive(*pid, *start));
        }
        for (pid, job) in &owners_now {
            if let (Some(tracked), Some(process)) = (self.jobs.get_mut(job), tree.get(*pid)) {
                tracked.members.insert(*pid, process.start);
            }
        }
        // A process seen under two jobs belongs to the nearest, which is what `owners` answered.
        for (job, tracked) in &mut self.jobs {
            tracked.members.retain(|pid, _| owners_now.get(pid) == Some(job));
        }

        self.users.retain(|(pid, start), _| tree.is_alive(*pid, *start));
        for project in self.users.values() {
            self.governor.touch(now, project);
        }

        let sightings = self.watcher.look(tree);
        let agent_jobs: HashSet<JobId> =
            self.governor.jobs().filter(|job| job.request.agent).map(|job| job.id).collect();
        let found = loose(tree, &sightings, &owners_now, &agent_jobs);
        let (work, others): (Vec<Loose>, Vec<Loose>) =
            found.into_iter().partition(|loose| loose.under_agent && loose.sighting.kind != kinds::AGENT);
        // Until then it may be the work of a job that is coming back.
        let ready = now >= self.settled_at;
        for loose in work.into_iter().filter(|_| ready) {
            self.adopt(now, loose);
        }
        self.loose = others
            .into_iter()
            .map(|loose| {
                let used = if loose.sighting.kind == kinds::AGENT {
                    powercrew_host::footprint(loose.process.pid).unwrap_or(0)
                } else {
                    tree.family(loose.process.pid).iter().filter_map(|p| powercrew_host::footprint(p.pid)).sum()
                };
                (loose, used)
            })
            .collect();
        self.follow(now, tree);
    }

    /// Heavy work that an agent started on its own. It counts from now on, and it is never touched.
    fn adopt(&mut self, now: Millis, loose: Loose) {
        let kind = loose.sighting.kind;
        let enter = Enter { label: kind.clone(), project: loose.sighting.project, kind, ..Enter::default() };
        let (request, work) = self.request(enter, loose.agent_job);
        if self.governor.mode == Mode::Observe
            && let Some(block) = self.governor.would_wait(now, &request)
        {
            self.happened(Happened::WouldHold, &request.kind, block.name());
        }
        let root = ProcId { pid: loose.process.pid, start: loose.process.start };
        let job = self.governor.take_in(now, None, request, true);
        self.note(|store| store.set_last_job(job));
        self.jobs.insert(job, tracked(None, Some(root), work));
    }

    /// Looks after the jobs that nobody speaks for: agents, adopted work, warm Editors and jobs whose watcher died.
    fn follow(&mut self, now: Millis, tree: &Tree) {
        let alone: Vec<JobId> = self.jobs.iter().filter(|(_, job)| job.conn.is_none()).map(|(id, _)| *id).collect();
        for id in alone {
            let tracked = &self.jobs[&id];
            let Some(root) = tracked.root else { continue };
            let watched = tracked.watcher.is_some_and(|watcher| tree.is_alive(watcher.pid, watcher.start));
            let agent = self.governor.job(id).is_some_and(|job| job.request.agent);
            let alive = tree.is_alive(root.pid, root.start);
            // An agent is its own watcher. A watcher that lives comes back by itself.
            if agent && alive || !agent && watched {
                continue;
            }
            let was_watched = tracked.watcher.is_some() && !agent;
            let left: Vec<(i32, u64)> = tracked.members.iter().map(|(pid, start)| (*pid, *start)).collect();
            if was_watched && !left.is_empty() {
                if tracked.end.is_none() {
                    log(&format!("job {id} lost its watcher, so it is ended"));
                    self.jobs.get_mut(&id).expect("just seen").end = Some((false, EndWhy::Asked));
                    end_family(left);
                }
            } else if !alive {
                self.finish(now, id, Outcome::Seen);
            }
        }
    }

    /// The command of a job is over.
    fn over(&mut self, now: Millis, job: JobId, code: Option<i32>) {
        if !self.jobs.contains_key(&job) {
            return;
        }
        self.note(|store| store.remove_live(job));
        let lingers = self.governor.job(job).is_some_and(|job| self.kinds.get(&job.request.kind).lingers);
        if lingers && self.jobs[&job].end.is_none() && self.keep_editor(now, job) {
            return;
        }
        let outcome = match (self.jobs[&job].end, code) {
            (Some((_, EndWhy::Memory)), _) => Outcome::Memory,
            (Some(_), _) => Outcome::Ended,
            (None, Some(0)) => Outcome::Ok,
            (None, _) => Outcome::Failed,
        };
        self.finish(now, job, outcome);
    }

    /// `unity open --batchmode` is over in a minute and leaves an Editor behind that uses the memory and the project for
    /// hours. The turn goes to that Editor.
    fn keep_editor(&mut self, now: Millis, job: JobId) -> bool {
        let Ok(tree) = Tree::read() else { return false };
        let Some((root, request)) = self.jobs[&job].root.zip(self.governor.job(job).map(|job| job.request.clone()))
        else {
            return false;
        };
        let owners = owners(&tree, &self.anchors());
        let sightings = self.watcher.look(&tree);
        let is_editor = |pid: i32| {
            let Some(sighting) = sightings.get(&pid).filter(|sighting| self.kinds.get(&sighting.kind).lingers) else {
                return false;
            };
            match owners.get(&pid) {
                Some(owner) => *owner == job,
                // One that hid well: it is new, has no window and opened the project of this job.
                None => {
                    !sighting.window
                        && tree.get(pid).is_some_and(|process| process.start >= root.start)
                        && request.project.is_some()
                        && sighting.project.as_deref().map(canonical) == request.project
                }
            }
        };
        let editor = sightings.keys().copied().find(|&pid| {
            // Its workers have the same name.
            is_editor(pid) && !tree.ancestors(pid).any(|above| is_editor(above.pid))
        });
        let editor = editor.and_then(|pid| Some(ProcId { pid, start: tree.get(pid)?.start }));
        let Some(editor) = editor else { return false };
        log(&format!("job {job} left a warm {} behind", request.kind));
        self.governor.linger(now, job);
        let Some(tracked) = self.jobs.get_mut(&job) else { return false };
        tracked.root = Some(editor);
        tracked.members.insert(editor.pid, editor.start);
        tracked.watcher = None;
        if let Some(conn) = tracked.conn.take()
            && let Some(client) = self.conns.get_mut(&conn)
        {
            client.job = None;
        }
        self.note(|store| store.set_live(&Live { job, root: editor, watcher: editor }));
        true
    }

    fn finish(&mut self, now: Millis, id: JobId, outcome: Outcome) {
        if let (Some(job), Some(tracked)) = (self.governor.finish(id), self.jobs.get(&id)) {
            let started = job.started.unwrap_or(now);
            let run = Run {
                work: &tracked.work,
                kind: &job.request.kind,
                waited: started.saturating_sub(job.entered),
                ran: now.saturating_sub(started),
                reserve: job.reserve,
                expected: job.request.memory,
                peak: job.peak,
                outcome,
            };
            if let Err(error) = self.store.add_run(&run) {
                log(&format!("cannot write down a run: {error:#}"));
            }
        }
        self.forget(id);
    }

    fn forget(&mut self, job: JobId) {
        self.note(|store| store.remove_live(job));
        if let Some(conn) = self.jobs.remove(&job).and_then(|tracked| tracked.conn)
            && let Some(client) = self.conns.get_mut(&conn)
        {
            client.job = None;
        }
    }

    fn read(&mut self, now: Millis) {
        if now.saturating_sub(self.disk.0) >= 5 * SECOND
            && let Ok(disk) = powercrew_host::disk(self.home.folder())
        {
            self.disk = (now, disk);
        }
        let memory = match helpers::memory() {
            Ok(memory) => memory,
            Err(error) => {
                if !self.blind_said {
                    log(&format!("cannot read the memory: {error}"));
                    self.blind_said = true;
                }
                return;
            }
        };
        self.blind_said = false;
        let used: BTreeMap<JobId, u64> = self
            .jobs
            .iter()
            .map(|(job, tracked)| {
                (*job, tracked.members.keys().filter_map(|pid| powercrew_host::footprint(*pid)).sum())
            })
            .collect();
        let reading = Reading {
            ram: memory.ram,
            demand: memory.demand,
            level: memory.level,
            swap: memory.swap,
            disk_free: self.disk.1.free,
            disk_total: self.disk.1.total,
            hot: powercrew_host::is_hot().unwrap_or(false),
        };
        let outside = self.outside_claims();
        let before = self.governor.color();
        self.governor.read(now, reading, &used, outside);
        let color = self.governor.color();
        if color != before {
            log(&format!("the computer is {} (level {})", text::color(Lang::En, color), reading.level));
        }
        let passed = self.ticked.map_or(0, |at| now.saturating_sub(at)).min(MINUTE);
        self.ticked = Some(now);
        self.minute.level = self.minute.level.min(reading.level);
        self.minute.demand = self.minute.demand.max(reading.demand);
        self.minute.swap = self.minute.swap.max(reading.swap);
        self.minute.colors[color as usize] += passed;
        if now.saturating_sub(self.minute_began) >= MINUTE {
            let minute = std::mem::replace(&mut self.minute, Minute { level: 100, ..Minute::default() });
            self.minute_began = now;
            self.note(|store| store.add_minute(&minute));
        }
    }

    /// What the programs that are not ours hold. An open Editor holds its project even while nobody touches it; other
    /// windows only hold something while they work, which cannot be seen from here.
    fn outside_claims(&self) -> Vec<String> {
        let mut claims = Vec::new();
        for (loose, _) in &self.loose {
            let kind = self.kinds.get(&loose.sighting.kind);
            if kind.agent || (loose.sighting.window && !kind.lingers) {
                continue;
            }
            let project = loose.sighting.project.as_deref().map(canonical);
            claims.extend(kind.needs.iter().map(|need| claim(need, project.as_deref())));
        }
        claims
    }

    fn ask_about_power(&mut self, now: Millis) {
        // The last question may still have no answer.
        if self.power_pending || self.power_asked.is_some_and(|at| now.saturating_sub(at) < MINUTE) {
            return;
        }
        self.power_asked = Some(now);
        self.power_pending = true;
        let events = self.events.clone();
        std::thread::spawn(move || {
            let _ = events.blocking_send(Event::Power(powercrew_host::on_power()));
        });
    }

    // ---- What is done about it ----

    fn decide(&mut self, now: Millis) {
        if !self.is_settled() {
            return;
        }
        for action in self.governor.decide(now) {
            self.carry_out(now, action);
        }
    }

    /// Everything the family of a job is made of, for its watcher to signal.
    fn family_members(&self, root: JobId) -> Vec<ProcId> {
        let family = self.jobs.iter().filter(|(job, _)| self.governor.root(**job) == root);
        family.flat_map(|(_, tracked)| tracked.members.iter().map(|(&pid, &start)| ProcId { pid, start })).collect()
    }

    fn carry_out(&mut self, now: Millis, action: Action) {
        match action {
            Action::Start(job) => {
                self.tell_job(job, ToClient::Go { job });
                // The client may have left in this very moment.
                if self.jobs.get(&job).is_none_or(|tracked| tracked.conn.is_none() && tracked.root.is_none()) {
                    self.governor.finish(job);
                    self.forget(job);
                }
            }
            Action::Wait { job: id, first } => {
                let Some(job) = self.governor.job(id) else { return };
                let (kind, Some(block)) = (job.request.kind.clone(), job.block.clone()) else { return };
                let ahead = self.governor.line(now).iter().take_while(|other| **other != id).count();
                if first {
                    self.happened(Happened::Held, &kind, block.name());
                }
                if let Block::TooBig { .. } = block {
                    let text = format!("{kind}: {}", text::block(self.lang, &block));
                    self.notice(now, "too_big", &text);
                }
                self.tell_job(id, ToClient::Wait { job: id, ahead, block });
            }
            Action::Refuse(job, block) => {
                self.happened(Happened::Refused, "", block.name());
                self.tell_job(job, ToClient::Refused { block });
                self.forget(job);
            }
            Action::Freeze(job) => {
                let members = self.family_members(job);
                log(&format!("job {job} is paused"));
                self.happened(Happened::Froze, &self.kind_of(job), "");
                self.tell_job(job, ToClient::Freeze { members });
            }
            Action::Thaw(job) => {
                log(&format!("job {job} goes on"));
                self.tell_job(job, ToClient::Thaw);
            }
            Action::End { job, again, why } => {
                let members = self.family_members(job);
                log(&format!("job {job} is ended: {}", text::end(Lang::En, why)));
                self.happened(Happened::Ended, &self.kind_of(job), "");
                let Some(tracked) = self.jobs.get_mut(&job) else { return };
                tracked.end = Some((again, why));
                if tracked.conn.is_some() {
                    self.tell_job(job, ToClient::End { members, again, why });
                } else if tracked.watcher.is_none() {
                    // A warm Editor has no watcher.
                    end_family(members.iter().map(|member| (member.pid, member.start)).collect());
                }
            }
            Action::Close(id) => {
                let project = self.governor.job(id).and_then(|job| job.request.project.clone());
                let Some(project) = project.filter(|project| Path::new(project).is_dir()) else { return };
                match shim::real_program(&self.home, "unity") {
                    Some(unity) => {
                        log(&format!("job {id}: closing a warm Editor that nobody uses"));
                        close_editor(unity, &project);
                    }
                    None => {
                        log(&format!("job {id}: a warm Editor stays open, because `unity` was not found to close it"))
                    }
                }
            }
            Action::WouldWait(job, block) => self.happened(Happened::WouldHold, &self.kind_of(job), block.name()),
            Action::OnlyTheOwnerCanHelp => {
                let text = self.lang.pick(
                    "Memory is running out and nothing of mine is left to pause. Close Unity, the browser or an agent.",
                    "A memória está acabando e não tenho mais nada meu para pausar. Feche o Unity, o navegador ou algum agente.",
                );
                self.notice(now, "memory", text);
            }
        }
    }

    fn kind_of(&self, job: JobId) -> String {
        self.governor.job(job).map(|job| job.request.kind.clone()).unwrap_or_default()
    }

    /// A notification, unless the same one was shown a moment ago.
    fn notice(&mut self, now: Millis, about: &'static str, text: &str) {
        if self.noticed.get(about).is_some_and(|at| now.saturating_sub(*at) < NOTICE_EVERY) {
            return;
        }
        self.noticed.insert(about, now);
        notify(text);
    }

    fn happened(&self, what: Happened, kind: &str, why: &str) {
        self.note(|store| store.add_event(what, kind, why));
    }

    /// Writing things down is useful and never worth stopping for.
    fn note(&self, write: impl FnOnce(&Store) -> Result<()>) {
        if let Err(error) = write(&self.store) {
            log(&format!("cannot write to the database: {error:#}"));
        }
    }

    fn picture(&self, now: Millis) -> Picture {
        let line = self.governor.line(now);
        let jobs = self.governor.jobs().filter(|job| !matches!(job.state, State::Held { .. })).map(|job| {
            let started = job.started.unwrap_or(now);
            let (waited, ran) = (started.saturating_sub(job.entered), now.saturating_sub(started));
            let (state, state_for) = match job.state {
                State::Waiting | State::Held { .. } => (Doing::Waiting, waited),
                State::Running => (Doing::Running, ran),
                State::Frozen { since } => (Doing::Paused, now.saturating_sub(since)),
                State::Ending { since } => (Doing::Ending, now.saturating_sub(since)),
                State::Resident { used } => (Doing::Warm, now.saturating_sub(used)),
            };
            JobView {
                id: job.id,
                kind: job.request.kind.clone(),
                label: job.request.label.clone(),
                project: job.request.project.as_deref().and_then(|project| project.rsplit('/').next()).map(text::plain),
                priority: job.request.priority,
                state,
                state_for,
                name: self.jobs.get(&job.id).and_then(|tracked| tracked.name.clone()),
                adopted: job.adopted,
                agent: job.request.agent,
                parent: job.request.parent,
                waited,
                ran,
                reserve: if job.state == State::Waiting { job.request.memory } else { job.reserve },
                used: job.used,
                peak: job.peak,
                place: line.iter().position(|id| *id == job.id).map(|index| index + 1),
                block: job.block.clone(),
                attempt: job.request.attempt,
            }
        });
        Picture {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            mode: self.governor.mode,
            up: now.saturating_sub(self.born),
            reading: *self.governor.reading(),
            color: self.governor.color(),
            swap_growing: self.governor.swap_is_growing(),
            limits: self.governor.limits.clone(),
            background: self.governor.background(),
            committed: self.governor.committed(),
            free: self.governor.free(),
            on_power: self.power,
            jobs: jobs.collect(),
            outside: self
                .loose
                .iter()
                .map(|(loose, used)| OutsideView {
                    kind: loose.sighting.kind.clone(),
                    used: *used,
                    window: loose.sighting.window,
                })
                .collect(),
        }
    }
}

fn tracked(conn: Option<ConnId>, root: Option<ProcId>, work: String) -> Tracked {
    let members = root.map(|root| (root.pid, root.start)).into_iter().collect();
    Tracked { conn, watcher: None, root, members, work, end: None, name: None }
}
