//! A pretend computer: jobs that grow, an owner with a browser open, and a memory compressor.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use powercrew_core::governor::{Action, Block, Governor, JobId, Limits, Mode, Request};
use powercrew_core::pressure::{Color, Reading};
use powercrew_core::units::GB;
use powercrew_core::{Millis, SECOND};

/// What a job really does, which the governor does not know.
#[derive(Clone, Debug)]
pub struct Truth {
    pub request: Request,
    pub arrives: u64,
    pub peak: u64,
    /// Seconds to reach the peak.
    pub ramp: u64,
    /// Seconds of work.
    pub work: u64,
    /// Started by this job once it runs, all at the same time; the job waits for them.
    pub children: Vec<Truth>,
    /// Gives up after waiting this many seconds, as an agent's tool does.
    pub patience: Option<u64>,
}

impl Truth {
    pub fn new(request: Request, work: u64) -> Truth {
        Truth { arrives: 0, peak: request.memory, ramp: 5, work, children: Vec::new(), patience: None, request }
    }
}

struct Live {
    truth: usize,
    done: u64,
    frozen: bool,
    ending: Option<(u64, bool)>,
    children: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Finished,
    Refused(Block),
    GaveUp,
    Ended,
}

pub struct World {
    pub governor: Governor,
    pub ram: u64,
    pub wired: u64,
    pub owner: u64,
    pub now: Millis,
    pub ends: BTreeMap<usize, End>,
    pub worst: Color,
    pub log: Vec<(u64, Action)>,
    pub told: BTreeSet<String>,
    truths: Vec<Truth>,
    jobs: BTreeMap<JobId, Live>,
    of: BTreeMap<usize, JobId>,
}

pub fn request(kind: &str, memory: u64) -> Request {
    Request { kind: kind.into(), label: kind.into(), memory, repeatable: true, ..Request::default() }
}

impl World {
    pub fn new(ram_gb: u64, owner_gb: u64, mode: Mode) -> World {
        let ram = ram_gb * GB;
        World {
            governor: Governor::new(Limits::for_machine(ram, 1000 * GB), mode, 1),
            ram,
            wired: 2 * GB,
            owner: owner_gb * GB,
            now: 0,
            ends: BTreeMap::new(),
            worst: Color::Green,
            log: Vec::new(),
            told: BTreeSet::new(),
            truths: Vec::new(),
            jobs: BTreeMap::new(),
            of: BTreeMap::new(),
        }
    }

    pub fn add(&mut self, truth: Truth) -> usize {
        self.truths.push(truth);
        self.truths.len() - 1
    }

    pub fn id(&self, truth: usize) -> Option<JobId> {
        self.of.get(&truth).copied()
    }

    pub fn is_running(&self, truth: usize) -> bool {
        self.id(truth).is_some_and(|id| self.jobs.contains_key(&id))
    }

    fn used(&self, live: &Live) -> u64 {
        let truth = &self.truths[live.truth];
        // Wide arithmetic: a peak in bytes times seconds overflows sooner than one would think.
        (u128::from(truth.peak) * u128::from(live.done.min(truth.ramp)) / u128::from(truth.ramp.max(1))) as u64
    }

    /// The level as the kernel counts it: what is neither wired nor compressed. The compressor starts when demand
    /// leaves less than half a gigabyte of file cache, and squeezes 2.5 to 1.
    fn reading(&self) -> Reading {
        let jobs: u64 = self.jobs.values().map(|live| self.used(live)).sum();
        let demand = self.wired + self.owner + jobs;
        let excess = (demand + GB / 2).saturating_sub(self.ram) as f64;
        let squeezed = (excess / 0.6).min((self.owner + jobs) as f64) / 2.5;
        let level = 100.0 * (1.0 - (self.wired as f64 + squeezed) / self.ram as f64);
        Reading {
            ram: self.ram,
            demand,
            level: level.max(0.0) as u8,
            swap: 0,
            disk_free: 500 * GB,
            disk_total: 1000 * GB,
            hot: false,
        }
    }

    pub fn tick(&mut self) {
        let second = self.now / SECOND;
        for index in 0..self.truths.len() {
            let truth = &self.truths[index];
            if truth.arrives == second && truth.request.parent.is_none() && !self.of.contains_key(&index) {
                self.enter(index, 0);
            }
        }
        let used: BTreeMap<JobId, u64> = self.jobs.iter().map(|(id, live)| (*id, self.used(live))).collect();
        self.governor.read(self.now, self.reading(), &used, Vec::new());
        self.worst = self.worst.max(self.governor.color());
        for action in self.governor.decide(self.now) {
            self.carry_out(second, action);
        }
        self.give_up(second);
        self.work(second);
        self.now += SECOND;
    }

    fn enter(&mut self, index: usize, attempt: u32) {
        let request = Request { attempt, ..self.truths[index].request.clone() };
        let id = self.governor.enter(self.now, request);
        self.of.insert(index, id);
    }

    fn truth_of(&self, id: JobId) -> usize {
        *self.of.iter().find(|(_, job)| **job == id).expect("a job of this world").0
    }

    fn carry_out(&mut self, second: u64, action: Action) {
        self.log.push((second, action.clone()));
        match action {
            Action::Start(id) => {
                let truth = self.truth_of(id);
                self.jobs.insert(id, Live { truth, done: 0, frozen: false, ending: None, children: Vec::new() });
                for mut child in self.truths[truth].children.clone() {
                    child.request.parent = Some(id);
                    child.arrives = second;
                    let child = self.add(child);
                    self.enter(child, 0);
                    self.jobs.get_mut(&id).unwrap().children.push(child);
                }
            }
            Action::Refuse(id, block) => {
                let truth = self.truth_of(id);
                self.ends.insert(truth, End::Refused(block));
            }
            Action::Freeze(id) => self.set_frozen(id, true),
            Action::Thaw(id) => self.set_frozen(id, false),
            Action::End { job, again, .. } => {
                for id in self.family(job) {
                    self.jobs.get_mut(&id).unwrap().ending = Some((second + 2, again && id == job));
                }
            }
            Action::Wait { job, .. } => {
                let block = self.governor.job(job).unwrap().block.clone().unwrap();
                self.told.insert(format!("{block:?}"));
            }
            Action::Close(_) | Action::WouldWait(..) | Action::OnlyTheOwnerCanHelp => {}
        }
    }

    fn family(&self, root: JobId) -> Vec<JobId> {
        self.jobs.keys().copied().filter(|id| self.governor.root(*id) == root).collect()
    }

    fn set_frozen(&mut self, root: JobId, frozen: bool) {
        for id in self.family(root) {
            self.jobs.get_mut(&id).unwrap().frozen = frozen;
        }
    }

    fn give_up(&mut self, second: u64) {
        let waiting: Vec<(usize, JobId)> = self.of.iter().map(|(truth, id)| (*truth, *id)).collect();
        for (truth, id) in waiting {
            let tired =
                self.truths[truth].patience.is_some_and(|patience| second >= self.truths[truth].arrives + patience);
            if tired && !self.jobs.contains_key(&id) && !self.ends.contains_key(&truth) {
                self.governor.leave(self.now, id, false);
                self.ends.insert(truth, End::GaveUp);
            }
        }
    }

    fn work(&mut self, second: u64) {
        let mut over = Vec::new();
        for (id, live) in &mut self.jobs {
            let truth = &self.truths[live.truth];
            if let Some((at, again)) = live.ending {
                if second >= at {
                    over.push((*id, Some(again)));
                }
                continue;
            }
            // A parent only goes on once its children are over.
            let alone = live.children.iter().all(|child| self.ends.contains_key(child));
            if !live.frozen && (live.done < truth.ramp || alone) {
                live.done += 1;
            }
            if live.done >= truth.work.max(truth.ramp) && alone {
                over.push((*id, None));
            }
        }
        for (id, ended) in over {
            let live = self.jobs.remove(&id).unwrap();
            self.governor.finish(id);
            match ended {
                Some(true) => {
                    let attempt = self.truths[live.truth].request.attempt + 1;
                    self.truths[live.truth].request.attempt = attempt;
                    self.enter(live.truth, attempt);
                }
                Some(false) => {
                    self.ends.insert(live.truth, End::Ended);
                }
                None => {
                    self.ends.insert(live.truth, End::Finished);
                }
            }
        }
    }

    pub fn run(&mut self, seconds: u64) {
        for _ in 0..seconds {
            self.tick();
        }
    }

    /// Runs until every job has an end. Returns whether they all did.
    pub fn run_to_the_end(&mut self, at_most: u64) -> bool {
        for _ in 0..at_most {
            self.tick();
            if self.ends.len() == self.truths.len() {
                return true;
            }
        }
        false
    }

    pub fn actions(&self, wanted: fn(&Action) -> bool) -> Vec<&Action> {
        self.log.iter().map(|(_, action)| action).filter(|action| wanted(action)).collect()
    }
}
