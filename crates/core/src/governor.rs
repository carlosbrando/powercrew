//! Who starts, who waits, who is slowed down.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::kinds::{Priority, claim_name};
use crate::pressure::{Color, Gauge, Reading};
use crate::units::GB;
use crate::{MINUTE, Millis, SECOND};

pub type JobId = u64;

/// How much Powercrew is allowed to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Everything runs as if Powercrew were not there.
    Off,
    /// It measures and writes down what it would have held. It holds nothing.
    #[default]
    Observe,
    /// Work waits for its turn. Running work is never touched.
    Queue,
    /// Work waits for its turn, and is paused or ended when the machine runs short.
    Full,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Off, Mode::Observe, Mode::Queue, Mode::Full];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Observe => "observe",
            Mode::Queue => "queue",
            Mode::Full => "full",
        }
    }

    pub fn from_name(name: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

/// What this machine can take.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    /// Memory that stays free of promises.
    pub slack: u64,
    /// The smaller margin used when one large job runs alone.
    pub tight_slack: u64,
    /// Work that writes to disk does not start below this.
    pub disk_floor: u64,
    /// How many of each resource there are. A resource that is not here exists once.
    pub capacity: BTreeMap<String, u32>,
    /// The most agents open at the same time, if the owner set one.
    pub agents: Option<u32>,
}

impl Limits {
    pub fn for_machine(ram: u64, disk_total: u64) -> Limits {
        let slack = (4 * GB).max(ram / 5).min(ram / 2);
        Limits {
            slack,
            tight_slack: slack / 2,
            // A large disk needs no larger reserve: this is room for swap and for one import.
            disk_floor: (disk_total / 100 * 8).clamp(20 * GB, 30 * GB),
            // One Unity seat runs three Editors at a time, the owner's own included.
            capacity: BTreeMap::from([("unity".to_owned(), 3)]),
            agents: None,
        }
    }

    fn capacity(&self, claim: &str) -> u32 {
        self.capacity.get(claim_name(claim).as_str()).copied().unwrap_or(1)
    }
}

/// A turn that somebody asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub kind: String,
    /// The program and its verb, such as `dotnet test`. Never the arguments.
    pub label: String,
    pub project: Option<String>,
    pub priority: Priority,
    /// The job that started this one.
    pub parent: Option<JobId>,
    /// The memory it is expected to reach, with everything it starts.
    pub memory: u64,
    pub disk: u64,
    pub claims: Vec<String>,
    pub agent: bool,
    /// Nobody is at its keyboard, and it has a name for `powercrew wait`.
    pub detached: bool,
    pub repeatable: bool,
    /// How long it had already waited, for a client that comes back.
    pub waited: Millis,
    /// How many times it was ended to free memory.
    pub attempt: u32,
    /// Recognises the same command when it comes back, so that it keeps its place.
    pub ticket: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Waiting,
    /// The caller left and may come back for the same place.
    Held {
        until: Millis,
    },
    Running,
    Frozen {
        since: Millis,
    },
    /// It was told to stop and has not stopped yet.
    Ending {
        since: Millis,
    },
    /// The command is over and the process it left behind is still there, like a warm Editor.
    Resident {
        used: Millis,
    },
}

impl State {
    fn is_live(self) -> bool {
        !matches!(self, State::Waiting | State::Held { .. })
    }
}

/// Why a job does not start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum Block {
    /// The machine is short of memory right now.
    Pressure {
        color: Color,
    },
    /// The machine is too hot.
    Hot,
    /// The machine cannot be read, so nothing is promised.
    Blind,
    /// Others have to finish first.
    Memory {
        needs: u64,
        free: u64,
    },
    /// It only fits by itself, so it waits for the others to finish.
    Alone {
        needs: u64,
        free: u64,
    },
    /// Another job is running by itself.
    Exclusive {
        job: JobId,
    },
    /// Something that exists in a limited number is taken. `outside` means by a program we did not start.
    Resource {
        name: String,
        jobs: Vec<JobId>,
        outside: bool,
    },
    /// Someone who came first is about to use that room.
    Behind {
        job: JobId,
    },
    /// Nothing of ours can make room for it. The owner has to close something.
    TooBig {
        needs: u64,
        missing: u64,
    },
    /// It is larger than this machine.
    NeverFits {
        needs: u64,
        most: u64,
    },
    Disk {
        needs: u64,
        free: u64,
        floor: u64,
    },
    /// There are already as many agents as the owner allowed.
    Agents {
        limit: u32,
    },
    /// Everyone running is waiting for someone who waits.
    Stalled,
}

impl Block {
    /// A stable name for the records.
    pub fn name(&self) -> &'static str {
        match self {
            Block::Pressure { .. } => "pressure",
            Block::Hot => "hot",
            Block::Blind => "blind",
            Block::Memory { .. } => "memory",
            Block::Alone { .. } => "alone",
            Block::Exclusive { .. } => "exclusive",
            Block::Resource { .. } => "resource",
            Block::Behind { .. } => "behind",
            Block::TooBig { .. } => "too_big",
            Block::NeverFits { .. } => "never_fits",
            Block::Disk { .. } => "disk",
            Block::Agents { .. } => "agents",
            Block::Stalled => "stalled",
        }
    }

    /// Whether waiting in front keeps the room for this job. Somebody who depends on the owner holds nobody back.
    fn keeps_its_place(&self) -> bool {
        matches!(self, Block::Memory { .. } | Block::Alone { .. } | Block::Exclusive { .. } | Block::Behind { .. })
            || matches!(self, Block::Resource { outside: false, .. })
    }

    /// Whether only our own jobs stand in the way.
    fn is_among_us(&self) -> bool {
        self.keeps_its_place()
    }

    fn same_reason(&self, other: &Block) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// Why a running job is ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndWhy {
    /// The machine was about to run out of memory.
    Memory,
    /// It gave way to more urgent work.
    GaveWay,
    /// It was paused for too long.
    FrozenTooLong,
    /// The owner asked.
    Asked,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Start(JobId),
    /// The reason it waits is new. `first` is true once per job, however often its reason changes.
    Wait {
        job: JobId,
        first: bool,
    },
    Refuse(JobId, Block),
    Freeze(JobId),
    Thaw(JobId),
    End {
        job: JobId,
        again: bool,
        why: EndWhy,
    },
    /// Close an idle warm Editor, politely.
    Close(JobId),
    /// Observing: this would have waited.
    WouldWait(JobId, Block),
    /// The machine is short and nothing of ours can be slowed down.
    OnlyTheOwnerCanHelp,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: JobId,
    pub request: Request,
    pub state: State,
    /// Started outside Powercrew, under an agent. It counts and is never signalled.
    pub adopted: bool,
    pub entered: Millis,
    pub started: Option<Millis>,
    pub reserve: u64,
    pub used: u64,
    /// The most this job and what it started ever used.
    pub peak: u64,
    /// It runs by itself, on the smaller margin.
    pub alone: bool,
    /// Observing: it would still be in line, so the others are judged as if it were not there.
    pub early: bool,
    /// Its wait was already announced.
    pub announced: bool,
    pub block: Option<Block>,
}

/// A job ahead in line that keeps its room.
struct Ahead {
    job: JobId,
    memory: u64,
    claims: Vec<String>,
    alone: bool,
}

struct Grant {
    reserve: u64,
    alone: bool,
}

const BACKGROUND_WINDOW: Millis = 10 * SECOND;
/// After this long, a waiting job keeps room for itself and smaller ones stop slipping past.
const KEEPS_ROOM_AFTER: Millis = 2 * MINUTE;
/// When nobody of a priority was served for this long, all of them move one step up, so that nothing waits for ever
/// behind newer work.
const CLIMBS_EVERY: Millis = 30 * MINUTE;
/// A machine can sit in yellow, or stay hot, for hours because of what the owner does. After this long, one job at a
/// time may run anyway, if demand says that it fits.
const PATIENCE: Millis = 10 * MINUTE;
/// The effect of an action takes a while to show.
const BETWEEN_ACTIONS: Millis = 10 * SECOND;
const THAWS_AFTER_GREEN: Millis = 5 * SECOND;
/// Yellow can last for hours too, and a paused job already has its memory.
const THAWS_AFTER_ORANGE: Millis = 30 * SECOND;
const FROZEN_AT_MOST: Millis = 15 * MINUTE;
const RESIDENT_IDLE: Millis = 15 * MINUTE;
/// The same, when the machine is short or somebody waits for what the Editor holds.
const RESIDENT_IDLE_WHEN_WANTED: Millis = 2 * MINUTE;
const STALLED_FOR: Millis = 30 * SECOND;
const OUTSIDE_FOR: Millis = 30 * SECOND;
const BLIND_AFTER: Millis = 15 * SECOND;
/// How long a caller that left can come back for its place.
pub const HOLDS_PLACE: Millis = 10 * MINUTE;
/// How many times a job is put back in line before it is given up.
pub const ATTEMPTS: u32 = 2;

#[derive(Clone, Debug)]
pub struct Governor {
    pub limits: Limits,
    pub mode: Mode,
    jobs: BTreeMap<JobId, Job>,
    next: JobId,
    gauge: Gauge,
    reading: Reading,
    read_at: Option<Millis>,
    background: VecDeque<(Millis, u64)>,
    outside: Vec<String>,
    acted: Option<Millis>,
    green_since: Option<Millis>,
    eased_since: Option<Millis>,
    /// When somebody of each priority last had a turn, or lost it.
    served: BTreeMap<Priority, Millis>,
    stalled_since: Option<Millis>,
    helpless_since: Option<Millis>,
}

impl Governor {
    pub fn new(limits: Limits, mode: Mode, first_id: JobId) -> Governor {
        Governor {
            limits,
            mode,
            jobs: BTreeMap::new(),
            next: first_id.max(1),
            gauge: Gauge::default(),
            reading: Reading::default(),
            read_at: None,
            background: VecDeque::new(),
            outside: Vec::new(),
            acted: None,
            green_since: None,
            eased_since: None,
            served: BTreeMap::new(),
            stalled_since: None,
            helpless_since: None,
        }
    }

    pub fn job(&self, id: JobId) -> Option<&Job> {
        self.jobs.get(&id)
    }

    pub fn jobs(&self) -> impl Iterator<Item = &Job> {
        self.jobs.values()
    }

    pub fn color(&self) -> Color {
        self.gauge.color()
    }

    pub fn swap_is_growing(&self) -> bool {
        self.gauge.swap_is_growing()
    }

    pub fn reading(&self) -> &Reading {
        &self.reading
    }

    /// What the owner and the system use, without our jobs: the most of the last ten seconds.
    pub fn background(&self) -> u64 {
        self.background.iter().map(|&(_, used)| used).max().unwrap_or(0)
    }

    /// Starts measuring the background again: what was seen until now counted jobs that nobody had presented yet.
    pub fn forget_background(&mut self) {
        self.background.clear();
    }

    /// Memory promised to jobs, or used by them where that is more.
    pub fn committed(&self) -> u64 {
        self.counted().filter(|job| self.parent(job).is_none()).map(|job| self.reach(job, None)).sum()
    }

    /// Room for new work.
    pub fn free(&self) -> u64 {
        self.reading.ram.saturating_sub(self.limits.slack).saturating_sub(self.background() + self.committed())
    }

    /// The waiting jobs, in the order they will be served.
    pub fn line(&self, now: Millis) -> Vec<JobId> {
        let mut line: Vec<&Job> = self.jobs.values().filter(|job| job.state == State::Waiting).collect();
        line.sort_by_key(|job| (self.rank(job, now), job.entered, job.id));
        line.into_iter().map(|job| job.id).collect()
    }

    fn live(&self) -> impl Iterator<Item = &Job> {
        self.jobs.values().filter(|job| job.state.is_live())
    }

    /// The jobs that the others have to make room for.
    fn counted(&self) -> impl Iterator<Item = &Job> {
        self.live().filter(|job| !self.is_early(job))
    }

    fn is_early(&self, job: &Job) -> bool {
        self.mode == Mode::Observe && (job.early || self.ancestors(job).any(|above| above.early))
    }

    /// The job that this one runs inside of. An agent alone does not count: what it starts asks for its own turn. One
    /// that runs inside a script passes on what the script lends.
    fn parent(&self, job: &Job) -> Option<&Job> {
        let parent = self.jobs.get(&job.request.parent?)?;
        // Parents always have a smaller number, so climbing from one to the next ends.
        let is_above = parent.id < job.id && parent.state.is_live();
        (is_above && (!parent.request.agent || self.parent(parent).is_some())).then_some(parent)
    }

    fn ancestors<'a>(&'a self, job: &Job) -> impl Iterator<Item = &'a Job> {
        std::iter::successors(self.parent(job), |above| self.parent(above))
    }

    /// A job and everything inside of it, which is paused, resumed and ended together.
    pub fn family(&self, id: JobId) -> impl Iterator<Item = JobId> {
        let is_inside = move |job: &&Job| job.id == id || self.ancestors(job).any(|above| above.id == id);
        self.live().filter(is_inside).map(|job| job.id)
    }

    /// The top of the family that stops and goes on with this job. An agent is never touched, and neither is the script
    /// around it, so the family begins below them.
    pub fn root(&self, id: JobId) -> JobId {
        let above = |job| self.ancestors(job).take_while(|above| !self.has_agent(above)).last();
        self.jobs.get(&id).and_then(above).map_or(id, |top| top.id)
    }

    fn has_agent(&self, job: &Job) -> bool {
        self.family(job.id).any(|id| self.jobs[&id].request.agent)
    }

    /// The outermost job around this one, which lends what it holds to all of them.
    fn outermost(&self, job: &Job) -> JobId {
        self.ancestors(job).last().map_or(job.id, |top| top.id)
    }

    /// What a job may still use, together with what it started and with `newcomer`, if that one runs inside of it. The
    /// forecast of a job covers its whole family, so those inside only add what goes past it.
    fn reach(&self, job: &Job, newcomer: Option<&Job>) -> u64 {
        let is_inside = |other: &&Job| self.parent(other).is_some_and(|parent| parent.id == job.id);
        let started: u64 = self.counted().filter(is_inside).map(|child| self.reach(child, newcomer)).sum();
        let joins = newcomer.filter(is_inside).map_or(0, |newcomer| newcomer.request.memory);
        job.request.memory.max(job.used + started + joins)
    }

    /// What a job adds to the promises: all it asks for, or what its family did not set aside.
    fn adds(&self, job: &Job) -> u64 {
        match self.ancestors(job).last() {
            Some(top) => self.reach(top, Some(job)) - self.reach(top, None),
            None => job.request.memory,
        }
    }

    /// Keeps a number for a job that runs already and did not present itself yet, so that it is smaller than the number
    /// of whoever runs inside of it.
    pub fn reserve(&mut self) -> JobId {
        self.next += 1;
        self.next - 1
    }

    /// Asks for a turn. The answer comes from the next `decide`.
    pub fn enter(&mut self, now: Millis, request: Request) -> JobId {
        let same = |job: &&Job| {
            matches!(job.state, State::Held { .. })
                && job.request.ticket.is_some()
                && job.request.ticket == request.ticket
        };
        let held = self.jobs.values().find(same).map(|job| job.id).and_then(|id| self.jobs.remove(&id));
        // A script that is run again has a newer number than the child that kept its place.
        let id = held.as_ref().map(|job| job.id).filter(|id| request.parent.is_none_or(|parent| parent < *id));
        let id = id.unwrap_or(self.next);
        self.next = self.next.max(id + 1);
        let entered = held.as_ref().map_or(now.saturating_sub(request.waited), |job| job.entered);
        let announced = held.is_some_and(|job| job.announced);
        self.jobs.insert(id, Job { announced, ..new_job(id, request, State::Waiting, entered) });
        id
    }

    /// Takes in a job that is already running: found under an agent, or presented by a client after the service
    /// restarted. `id` is the number it had, when it had one.
    pub fn take_in(&mut self, now: Millis, id: Option<JobId>, request: Request, adopted: bool) -> JobId {
        let is_free = |id: &JobId| !self.jobs.contains_key(id) && request.parent.is_none_or(|parent| parent < *id);
        let id = id.filter(is_free).unwrap_or(self.next);
        self.next = self.next.max(id + 1);
        let mut job = new_job(id, request, State::Running, now);
        job.started = Some(now);
        job.reserve = self.adds(&job);
        job.adopted = adopted;
        job.early = adopted && self.mode == Mode::Observe && self.would_wait(now, &job.request).is_some();
        self.jobs.insert(id, job);
        id
    }

    /// Whether this would have waited, had it asked.
    pub fn would_wait(&self, now: Millis, request: &Request) -> Option<Block> {
        let job = new_job(self.next, request.clone(), State::Waiting, now);
        self.admission(now, &job, &[]).err().filter(|block| *block != Block::Blind)
    }

    /// The caller gave up waiting. With `hold`, the same command can come back for the same place.
    pub fn leave(&mut self, now: Millis, id: JobId, hold: bool) {
        let Some(job) = self.jobs.get_mut(&id) else { return };
        if job.state.is_live() {
            return;
        }
        if hold && job.request.ticket.is_some() {
            job.state = State::Held { until: now + HOLDS_PLACE };
        } else {
            self.jobs.remove(&id);
        }
    }

    /// The job is over.
    pub fn finish(&mut self, id: JobId) -> Option<Job> {
        let job = self.jobs.remove(&id)?;
        self.hand_over(id, job.request.parent);
        Some(job)
    }

    /// What a job leaves running belongs to the one around it, which may be waiting for it and hold what it needs.
    pub fn hand_over(&mut self, id: JobId, parent: Option<JobId>) {
        for job in self.jobs.values_mut().filter(|job| job.request.parent == Some(id)) {
            job.request.parent = parent;
        }
    }

    /// It turned out that doing it again is not harmless.
    pub fn cannot_be_repeated(&mut self, id: JobId) {
        if let Some(job) = self.jobs.get_mut(&id) {
            job.request.repeatable = false;
        }
    }

    /// The command is over but left a process behind that keeps its turn.
    pub fn linger(&mut self, now: Millis, id: JobId) {
        if let Some(job) = self.jobs.get_mut(&id) {
            job.state = State::Resident { used: now };
            job.alone = false;
        }
    }

    /// Somebody is using the warm Editor of this project.
    pub fn touch(&mut self, now: Millis, project: &str) {
        for job in self.jobs.values_mut() {
            if let State::Resident { used } = &mut job.state
                && job.request.project.as_deref() == Some(project)
            {
                *used = now;
            }
        }
    }

    /// The client confirms that it paused or resumed its job, possibly by itself.
    pub fn did(&mut self, now: Millis, id: JobId, frozen: bool) {
        let Some(job) = self.jobs.get_mut(&id) else { return };
        match (job.state, frozen) {
            (State::Running, true) => job.state = State::Frozen { since: now },
            (State::Frozen { .. }, false) => job.state = State::Running,
            _ => {}
        }
    }

    /// Takes a new look at the machine. `used` is what each job uses now, without what its children use, and
    /// `outside` the resources held by programs that are not ours.
    pub fn read(&mut self, now: Millis, reading: Reading, used: &BTreeMap<JobId, u64>, outside: Vec<String>) {
        self.reading = reading;
        self.read_at = Some(now);
        self.outside = outside;
        for job in self.jobs.values_mut() {
            job.used = if job.state.is_live() { used.get(&job.id).copied().unwrap_or(0) } else { 0 };
        }
        let peaks: Vec<(JobId, u64)> =
            self.live().map(|job| (job.id, self.family(job.id).map(|id| self.jobs[&id].used).sum())).collect();
        for (id, sum) in peaks {
            if let Some(job) = self.jobs.get_mut(&id) {
                job.peak = job.peak.max(sum);
            }
        }
        let ours: u64 = self.live().map(|job| job.used).sum();
        self.background.push_back((now, reading.demand.saturating_sub(ours)));
        while self.background.front().is_some_and(|&(at, _)| now.saturating_sub(at) > BACKGROUND_WINDOW) {
            self.background.pop_front();
        }
        if self.gauge.read(now, &reading) == Color::Green {
            self.green_since.get_or_insert(now);
        } else {
            self.green_since = None;
        }
        if self.color() < Color::Orange {
            self.eased_since.get_or_insert(now);
        } else {
            self.eased_since = None;
        }
    }

    /// Applies the rules to the present moment. The returned actions are already written down here; the caller
    /// carries them out.
    pub fn decide(&mut self, now: Millis) -> Vec<Action> {
        let mut actions = Vec::new();
        self.jobs.retain(|_, job| !matches!(job.state, State::Held { until } if until <= now));
        if self.mode >= Mode::Queue {
            self.close_idle(now, &mut actions);
        }
        if self.mode == Mode::Full {
            self.brake(now, &mut actions);
        }
        self.serve(now, &mut actions);
        if self.mode >= Mode::Queue {
            self.unstick(now, &mut actions);
        }
        actions
    }

    fn serve(&mut self, now: Millis, actions: &mut Vec<Action>) {
        let mut ahead: Vec<Ahead> = Vec::new();
        for id in self.line(now) {
            let job = &self.jobs[&id];
            let outcome = match self.mode {
                Mode::Off => Ok(Grant { reserve: job.request.memory, alone: false }),
                _ => self.admission(now, job, &ahead),
            };
            let block = match outcome {
                Ok(grant) => {
                    self.start(now, id, grant);
                    actions.push(Action::Start(id));
                    continue;
                }
                Err(block) => block,
            };
            if self.mode == Mode::Observe {
                // Its script would still be in line, and that is already written down.
                let known = self.ancestors(job).any(|above| self.is_early(above));
                let reserve = job.request.memory;
                self.start(now, id, Grant { reserve, alone: false });
                if !known && block != Block::Blind {
                    self.jobs.get_mut(&id).expect("the job exists").early = true;
                    actions.push(Action::WouldWait(id, block));
                }
                actions.push(Action::Start(id));
                continue;
            }
            if job.request.agent || matches!(block, Block::NeverFits { .. }) {
                self.jobs.remove(&id);
                actions.push(Action::Refuse(id, block));
                continue;
            }
            let patient =
                now.saturating_sub(job.entered) >= KEEPS_ROOM_AFTER || job.request.priority == Priority::Owner;
            if patient && block.keeps_its_place() {
                // Somebody who waits for a thing keeps that thing. Memory would not help, so it is for the others.
                let waits_for_a_thing = match &block {
                    Block::Resource { .. } => true,
                    Block::Behind { job } => ahead.iter().any(|ahead| ahead.job == *job && ahead.memory == 0),
                    _ => false,
                };
                ahead.push(Ahead {
                    job: id,
                    memory: if waits_for_a_thing { 0 } else { job.request.memory },
                    claims: job.request.claims.clone(),
                    alone: matches!(block, Block::Alone { .. }),
                });
            }
            let job = self.jobs.get_mut(&id).expect("the job is in line");
            let news = !job.block.as_ref().is_some_and(|old| old.same_reason(&block));
            job.block = Some(block);
            if news {
                actions.push(Action::Wait { job: id, first: !job.announced });
                job.announced = true;
            }
        }
    }

    fn start(&mut self, now: Millis, id: JobId, grant: Grant) {
        let job = self.jobs.get_mut(&id).expect("the job exists");
        job.state = State::Running;
        job.started = Some(now);
        job.reserve = grant.reserve;
        job.alone = grant.alone;
        job.block = None;
        self.served.insert(job.request.priority, now);
    }

    /// Whether a job may start now, and on what terms.
    fn admission(&self, now: Millis, job: &Job, ahead: &[Ahead]) -> Result<Grant, Block> {
        if self.read_at.is_none_or(|at| now.saturating_sub(at) > BLIND_AFTER) {
            return Err(Block::Blind);
        }
        if job.request.agent {
            let color = self.color();
            let open = self.live().filter(|other| other.request.agent).count();
            return match self.limits.agents {
                _ if color >= Color::Orange => Err(Block::Pressure { color }),
                Some(limit) if open >= limit as usize => Err(Block::Agents { limit }),
                _ => Ok(Grant { reserve: job.request.memory, alone: false }),
            };
        }

        let ram = self.reading.ram;
        let most = ram.saturating_sub(self.limits.tight_slack);
        if job.request.memory > most {
            return Err(Block::NeverFits { needs: job.request.memory, most });
        }
        let above: Vec<&Job> = self.ancestors(job).collect();
        let is_above = |other: &Job| above.iter().any(|one| one.id == other.id);
        // Somebody ahead in line may be waiting for this very family to finish, so its children do not queue behind.
        let ahead = if above.is_empty() { ahead } else { &[] };
        self.free_claims(job, &above, ahead)?;
        let needs = self.adds(job);
        if needs == 0 {
            return Ok(Grant { reserve: 0, alone: false });
        }

        // Adopted work may be a server that never ends, so nobody waits for it.
        let others: Vec<&Job> =
            self.counted().filter(|other| !other.request.agent && !other.adopted && !is_above(other)).collect();
        let waits = self.waiting_inside(|child| child.state == State::Waiting);
        let one_works =
            others.iter().any(|other| !matches!(other.state, State::Resident { .. }) && !waits.contains(&other.id));
        let patient = now.saturating_sub(job.entered) >= PATIENCE && !one_works;
        let color = self.color();
        let calm_yellow = color == Color::Yellow && !self.gauge.swap_is_growing();
        if color > Color::Green && !(calm_yellow && patient) {
            return Err(Block::Pressure { color });
        }
        if self.reading.hot && !patient {
            return Err(Block::Hot);
        }
        let disk_free = self.reading.disk_free;
        if disk_free < self.limits.disk_floor.saturating_add(job.request.disk) {
            return Err(Block::Disk { needs: job.request.disk, free: disk_free, floor: self.limits.disk_floor });
        }
        let family = above.last().map(|top| top.id);
        if let Some(other) = self.counted().find(|other| other.alone && Some(self.outermost(other)) != family) {
            return Err(Block::Exclusive { job: other.id });
        }

        let limit = ram.saturating_sub(self.limits.slack);
        let taken = self.background() + self.committed();
        if taken + needs <= limit {
            let kept: u64 = ahead.iter().map(|ahead| ahead.memory).sum();
            let first = ahead.iter().find(|ahead| ahead.alone).or_else(|| ahead.iter().find(|ahead| ahead.memory > 0));
            return match first {
                Some(first) if first.alone || taken + kept + needs > limit => Err(Block::Behind { job: first.job }),
                _ => Ok(Grant { reserve: needs, alone: false }),
            };
        }
        // What is used once every other job is over: the owner's programs, the agents, what was adopted, and this job
        // with those it runs inside of.
        let stays: u64 = self
            .counted()
            .filter(|other| (other.request.agent || other.adopted) && !is_above(other) && self.parent(other).is_none())
            .map(|other| self.reach(other, None))
            .sum();
        let own = above.iter().fold(job.request.memory, |inside, one| one.request.memory.max(one.used + inside));
        let whole = self.background() + stays + own;
        if whole <= limit {
            Err(Block::Memory { needs, free: limit.saturating_sub(taken) })
        } else if whole > most {
            Err(Block::TooBig { needs, missing: whole - most })
        } else if others.is_empty() {
            Ok(Grant { reserve: needs, alone: true })
        } else {
            Err(Block::Alone { needs, free: limit.saturating_sub(taken) })
        }
    }

    fn free_claims(&self, job: &Job, above: &[&Job], ahead: &[Ahead]) -> Result<(), Block> {
        for claim in &job.request.claims {
            let holders: Vec<&Job> = self.counted().filter(|other| other.request.claims.contains(claim)).collect();
            // What a job holds is lent to those inside of it, to one at a time. A lent thing counts where it is used.
            let is_above = |other: &Job| above.iter().any(|one| one.id == other.id);
            let lends = |other: &Job| {
                holders.iter().any(|holder| self.ancestors(holder).any(|one| one.id == other.id)) || is_above(other)
            };
            let users: Vec<&Job> = holders.iter().copied().filter(|holder| !lends(holder)).collect();
            let family = above.last().map(|top| top.id);
            let is_lent = holders.iter().any(|holder| is_above(holder));
            if is_lent && !users.iter().any(|user| Some(self.outermost(user)) == family) {
                continue;
            }
            let jobs: Vec<JobId> = users.iter().map(|user| user.id).collect();
            let outside = self.outside.iter().filter(|held| *held == claim).count();
            let capacity = self.limits.capacity(claim) as usize;
            if jobs.len() + outside >= capacity {
                let name = claim_name(claim);
                return Err(Block::Resource { name, outside: outside > 0 && jobs.len() < capacity, jobs });
            }
            let waiting: Vec<&Ahead> = ahead.iter().filter(|ahead| ahead.claims.contains(claim)).collect();
            if let Some(first) = waiting.first()
                && jobs.len() + outside + waiting.len() >= capacity
            {
                return Err(Block::Behind { job: first.job });
            }
        }
        Ok(())
    }

    /// Everybody who cannot finish before one of the chosen jobs does.
    fn waiting_inside(&self, chosen: impl Fn(&Job) -> bool) -> BTreeSet<JobId> {
        self.jobs.values().filter(|job| chosen(job)).flat_map(|job| self.ancestors(job)).map(|above| above.id).collect()
    }

    /// Two jobs can each hold what the other's child is waiting for. Nobody would ever finish, so the newest child
    /// is turned away.
    fn unstick(&mut self, now: Millis, actions: &mut Vec<Action>) {
        let Some(newest) = self.deadlocked().last().copied() else {
            self.stalled_since = None;
            return;
        };
        if now.saturating_sub(*self.stalled_since.get_or_insert(now)) >= STALLED_FOR {
            self.stalled_since = None;
            self.jobs.remove(&newest);
            actions.push(Action::Refuse(newest, Block::Stalled));
        }
    }

    /// The children in line that can only be let in by somebody who waits for one of them.
    fn deadlocked(&self) -> BTreeSet<JobId> {
        let is_stuck = |job: &&Job| {
            let among_us = job.block.as_ref().is_some_and(Block::is_among_us);
            job.state == State::Waiting && among_us && self.parent(job).is_some()
        };
        let mut stuck: BTreeSet<JobId> = self.jobs.values().filter(is_stuck).map(|job| job.id).collect();
        loop {
            let waits = self.waiting_inside(|job| stuck.contains(&job.id));
            let moves = |job: &&Job| !job.request.agent && !waits.contains(&job.id);
            let has_hope = |id: &JobId| match &self.jobs[id].block {
                Some(Block::Resource { jobs, .. }) => self.live().filter(moves).any(|job| jobs.contains(&job.id)),
                _ => self.live().filter(moves).any(|job| !job.adopted),
            };
            let still: BTreeSet<JobId> = stuck.iter().copied().filter(|id| !has_hope(id)).collect();
            if still.len() == stuck.len() {
                return still;
            }
            stuck = still;
        }
    }

    /// Slows our own work down when the machine runs short, and lets it go on when there is room again.
    fn brake(&mut self, now: Millis, actions: &mut Vec<Action>) {
        let color = self.color();
        // What cannot be done again stays paused: ending it would lose the work.
        let too_long: Vec<JobId> = self
            .roots()
            .filter(|job| job.request.repeatable)
            .filter(|job| matches!(job.state, State::Frozen { since } if now.saturating_sub(since) >= FROZEN_AT_MOST))
            .map(|job| job.id)
            .collect();
        for id in too_long {
            self.end(now, id, EndWhy::FrozenTooLong, actions);
        }

        let settling = self.acted.is_some_and(|at| now.saturating_sub(at) < BETWEEN_ACTIONS);
        if settling {
            return;
        }
        let acted = match color {
            Color::Green | Color::Yellow => {
                self.helpless_since = None;
                self.thaw(now, color, actions)
            }
            Color::Orange => self.slow_down(now, actions) || self.thaw(now, color, actions),
            Color::Red => match self.first_to_go() {
                Some(id) => {
                    self.end(now, id, EndWhy::Memory, actions);
                    true
                }
                None => false,
            },
        };
        if acted {
            self.acted = Some(now);
            self.helpless_since = None;
        } else if color >= Color::Orange {
            let since = *self.helpless_since.get_or_insert(now);
            if now.saturating_sub(since) >= OUTSIDE_FOR {
                self.helpless_since = Some(now);
                actions.push(Action::OnlyTheOwnerCanHelp);
            }
        }
    }

    /// The tops of the families that we may slow down.
    fn roots(&self) -> impl Iterator<Item = &Job> {
        self.live().filter(|job| !job.adopted && !self.has_agent(job) && self.root(job.id) == job.id)
    }

    /// The families that get somewhere. A script does not when it only waits for somebody who is in line or paused.
    fn working(&self) -> Vec<&Job> {
        let waits = self.waiting_inside(|job| matches!(job.state, State::Waiting | State::Frozen { .. }));
        let works = |id: JobId| self.jobs[&id].state == State::Running && !waits.contains(&id);
        self.roots().filter(|job| job.state == State::Running && self.family(job.id).any(works)).collect()
    }

    /// Closes the warm Editors that nobody uses. They are not running work, so this is done while queueing too.
    fn close_idle(&mut self, now: Millis, actions: &mut Vec<Action>) {
        let short = self.color() > Color::Green;
        let patience = |editor: &Job| {
            if short || self.is_wanted(editor.id) { RESIDENT_IDLE_WHEN_WANTED } else { RESIDENT_IDLE }
        };
        let idle: Vec<JobId> = self
            .live()
            .filter(|job| matches!(job.state, State::Resident { used } if now.saturating_sub(used) >= patience(job)))
            .map(|job| job.id)
            .collect();
        for id in idle {
            // Counts as used now, so that a refusal to close is asked again later and not every second.
            self.jobs.get_mut(&id).expect("the job exists").state = State::Resident { used: now };
            actions.push(Action::Close(id));
        }
    }

    /// Whether somebody in line waits for what this warm Editor holds.
    fn is_wanted(&self, editor: JobId) -> bool {
        self.jobs.values().filter(|job| job.state == State::Waiting).any(|job| match &job.block {
            Some(Block::Resource { jobs, .. }) => jobs.contains(&editor),
            Some(Block::Memory { .. } | Block::Alone { .. }) => true,
            _ => false,
        })
    }

    fn slow_down(&mut self, now: Millis, actions: &mut Vec<Action>) -> bool {
        let running = |job: &&Job| job.state == State::Running;
        let order = |job: &&Job| (job.request.priority, job.started);
        let can_give_way = |job: &&Job| job.request.priority.gives_way() && job.request.repeatable;
        let gives_way = self.roots().filter(running).filter(can_give_way).max_by_key(order);
        if let Some(id) = gives_way.map(|job| job.id) {
            // With nobody to give way to, it is the one that grew too much, and that must not repeat for ever.
            let several = self.roots().filter(running).count() > 1;
            self.end(now, id, if several { EndWhy::GaveWay } else { EndWhy::Memory }, actions);
            return true;
        }
        let working = self.working();
        // The last one keeps running: with everyone paused, nobody would ever give memory back.
        if working.len() < 2 {
            return false;
        }
        let Some(id) = working.into_iter().max_by_key(order).map(|job| job.id) else { return false };
        self.jobs.get_mut(&id).expect("the job exists").state = State::Frozen { since: now };
        actions.push(Action::Freeze(id));
        true
    }

    /// Warm Editors first, then the least urgent; among those, what can be done again, what is paused, and the newest,
    /// which has the least to lose.
    fn first_to_go(&self) -> Option<JobId> {
        self.roots()
            .filter(|job| !matches!(job.state, State::Ending { .. }))
            .max_by_key(|job| {
                let spare = match job.state {
                    State::Resident { .. } => 2,
                    State::Frozen { .. } => 1,
                    _ => 0,
                };
                (spare == 2, job.request.priority, job.request.repeatable, spare, job.started)
            })
            .map(|job| job.id)
    }

    /// Resumes the most urgent paused job, the oldest first.
    fn thaw(&mut self, now: Millis, color: Color, actions: &mut Vec<Action>) -> bool {
        let for_long = |since: Option<Millis>, enough| since.is_some_and(|at| now.saturating_sub(at) >= enough);
        let calm = match color {
            Color::Green => for_long(self.green_since, THAWS_AFTER_GREEN),
            Color::Yellow => !self.gauge.swap_is_growing() && for_long(self.eased_since, THAWS_AFTER_ORANGE),
            Color::Orange | Color::Red => false,
        };
        if !calm && !self.working().is_empty() {
            return false;
        }
        let next = self
            .live()
            .filter_map(|job| match job.state {
                State::Frozen { since } => Some((job.request.priority, since, job.id)),
                _ => None,
            })
            .min();
        let Some((_, _, id)) = next else { return false };
        self.jobs.get_mut(&id).expect("the job exists").state = State::Running;
        actions.push(Action::Thaw(id));
        true
    }

    /// Ends a family. It goes back in line when doing it again is harmless.
    fn end(&mut self, now: Millis, id: JobId, why: EndWhy, actions: &mut Vec<Action>) {
        let job = self.jobs.get_mut(&id).expect("the job exists");
        let resident = matches!(job.state, State::Resident { .. });
        let tired = job.request.attempt >= ATTEMPTS && why != EndWhy::GaveWay;
        let again = why != EndWhy::Asked && !resident && job.request.repeatable && !tired;
        job.state = State::Ending { since: now };
        self.served.insert(job.request.priority, now);
        actions.push(Action::End { job: id, again, why });
    }

    /// Ends a job because the owner asked. An agent that somebody has open is for them to close.
    pub fn stop(&mut self, now: Millis, id: JobId) -> Option<Action> {
        let root = self.root(id);
        let job = self.jobs.get(&root)?;
        if !job.state.is_live() || job.adopted || (job.request.agent && !job.request.detached) {
            return None;
        }
        let mut actions = Vec::new();
        self.end(now, root, EndWhy::Asked, &mut actions);
        actions.pop()
    }

    /// The place in line. A priority that is not served moves up, but never past work that is on its way in.
    fn rank(&self, job: &Job, now: Millis) -> u64 {
        let base = job.request.priority as u64;
        let best = base.min(Priority::Delivery as u64);
        let since = self.served.get(&job.request.priority).copied().unwrap_or(0).max(job.entered);
        base.saturating_sub(now.saturating_sub(since) / CLIMBS_EVERY).max(best)
    }
}

fn new_job(id: JobId, request: Request, state: State, entered: Millis) -> Job {
    Job {
        id,
        request,
        state,
        adopted: false,
        entered,
        started: None,
        reserve: 0,
        used: 0,
        peak: 0,
        alone: false,
        early: false,
        announced: false,
        block: None,
    }
}
