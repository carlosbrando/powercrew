//! Looks at the processes of the machine: which belong to which job, and what heavy work runs without a job.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use powercrew_core::classify::{self, Sighting};
use powercrew_core::governor::JobId;
use powercrew_core::kinds::AGENT;
use powercrew_core::proto::ProcId;
use powercrew_host::{Process, Tree};

/// What is known about the processes of a job.
#[derive(Clone, Debug)]
pub struct Anchor {
    pub job: JobId,
    pub root: ProcId,
    /// Everything ever seen under it, which stays its own even after it moves away.
    pub members: HashMap<i32, u64>,
}

/// The job of each process: the nearest root above it, or the job it was seen under before, or the one whose process
/// group it is in.
pub fn owners(tree: &Tree, anchors: &[Anchor]) -> HashMap<i32, JobId> {
    let mut roots: HashMap<i32, JobId> = HashMap::new();
    let mut known: HashMap<i32, JobId> = HashMap::new();
    let mut groups: HashMap<i32, JobId> = HashMap::new();
    for anchor in anchors {
        // The number is somebody else's now, and so is the group.
        if tree.get(anchor.root.pid).is_none_or(|process| process.start == anchor.root.start) {
            groups.insert(anchor.root.pid, anchor.job);
        }
        if tree.is_alive(anchor.root.pid, anchor.root.start) {
            roots.insert(anchor.root.pid, anchor.job);
        }
        for (&pid, &start) in &anchor.members {
            if tree.is_alive(pid, start) {
                known.insert(pid, anchor.job);
            }
        }
    }
    let mut owners = HashMap::new();
    for process in tree.iter().filter(|process| !process.zombie) {
        let line = || std::iter::once(process.pid).chain(tree.ancestors(process.pid).map(|above| above.pid));
        let nearest = |map: &HashMap<i32, JobId>| line().find_map(|pid| map.get(&pid).copied());
        // A number stays taken while its group has somebody in it, even after the first of them is gone.
        let group = || groups.get(&process.group).copied();
        if let Some(job) = nearest(&roots).or_else(|| nearest(&known)).or_else(group) {
            owners.insert(process.pid, job);
        }
    }
    owners
}

/// Heavy work or an agent that is running without a job.
#[derive(Clone, Debug, PartialEq)]
pub struct Loose {
    pub process: Process,
    pub sighting: Sighting,
    /// It was started by an agent, so it is work and not the owner's own window.
    pub under_agent: bool,
    /// The agent's job, when the agent has one.
    pub agent_job: Option<JobId>,
}

/// Remembers what each process is, because finding out costs system calls.
#[derive(Default)]
pub struct Watcher {
    /// Programs outside this folder are ignored, when there is one.
    only: Option<PathBuf>,
    seen: HashMap<(i32, u64), (Option<PathBuf>, Option<Sighting>)>,
}

impl Watcher {
    pub fn new(only: Option<PathBuf>) -> Watcher {
        Watcher { only, ..Watcher::default() }
    }

    /// Recognises every process of this user, asking only about what is new or became another program.
    pub fn look(&mut self, tree: &Tree) -> HashMap<i32, Sighting> {
        let me = powercrew_host::user();
        let mut seen = HashMap::with_capacity(self.seen.len());
        let mut sightings = HashMap::new();
        for process in tree.iter().filter(|process| process.user == me && !process.zombie) {
            let id = (process.pid, process.start);
            let exe = powercrew_host::executable(process.pid)
                .filter(|exe| self.only.as_ref().is_none_or(|folder| exe.starts_with(folder)));
            let entry = match self.seen.remove(&id) {
                Some((old, sighting)) if old == exe => (old, sighting),
                _ => match exe.as_ref().map(|exe| identify(process.pid, &exe.to_string_lossy())) {
                    Some(Look::TooEarly) => continue,
                    Some(Look::Known(sighting)) => (exe, Some(sighting)),
                    Some(Look::Nothing) | None => (exe, None),
                },
            };
            if let Some(sighting) = &entry.1 {
                sightings.insert(process.pid, sighting.clone());
            }
            seen.insert(id, entry);
        }
        self.seen = seen;
        sightings
    }
}

pub enum Look {
    Known(Sighting),
    Nothing,
    /// It is becoming this program right now and has no command line yet.
    TooEarly,
}

pub fn identify(pid: i32, exe: &str) -> Look {
    if !classify::worth_reading(exe) {
        return Look::Nothing;
    }
    let Some(line) = powercrew_host::command_line(pid).filter(|line| !line.is_empty()) else { return Look::TooEarly };
    let line: Vec<&str> = line.iter().map(String::as_str).collect();
    classify::process(exe, &line).map_or(Look::Nothing, Look::Known)
}

/// Finds the heavy work and the agents without a job. Only the top of each family counts: the workers of an Editor are
/// part of that Editor.
pub fn loose(
    tree: &Tree,
    sightings: &HashMap<i32, Sighting>,
    owners: &HashMap<i32, JobId>,
    agent_jobs: &HashSet<JobId>,
) -> Vec<Loose> {
    let is_agent = |pid: i32| sightings.get(&pid).is_some_and(|sighting| sighting.kind == AGENT);
    // What an agent starts belongs to the agent's job on paper, and still needs a turn of its own.
    let has_job = |pid: i32| owners.get(&pid).is_some_and(|job| !agent_jobs.contains(job));
    let mut found: Vec<Loose> = Vec::new();
    for (&pid, sighting) in sightings {
        let Some(process) = tree.get(pid) else { continue };
        if has_job(pid) {
            continue;
        }
        let agent = sighting.kind == AGENT;
        let agent_job = owners.get(&pid).copied();
        if agent && agent_job.is_some() {
            continue;
        }
        let part_of_another = tree.ancestors(pid).any(|above| {
            sightings.get(&above.pid).is_some_and(|other| if agent { other.kind == AGENT } else { other.kind != AGENT })
        });
        if part_of_another {
            continue;
        }
        let under_agent = agent_job.is_some() || tree.ancestors(pid).any(|above| is_agent(above.pid));
        found.push(Loose { process: *process, sighting: sighting.clone(), under_agent, agent_job });
    }
    found.sort_by_key(|loose| loose.process.pid);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: i32, parent: i32) -> Process {
        Process { pid, parent, group: 0, user: 0, start: 1, stopped: false, zombie: false }
    }

    fn sighting(kind: &str) -> Sighting {
        Sighting { kind: kind.into(), project: None, window: false }
    }

    fn anchor(job: JobId, root: i32, members: &[i32]) -> Anchor {
        Anchor { job, root: ProcId { pid: root, start: 1 }, members: members.iter().map(|pid| (*pid, 1)).collect() }
    }

    #[test]
    fn a_process_belongs_to_the_nearest_job_above_it() {
        // 10 is a job, 12 a job inside it, and 13 was first seen as part of the outer one.
        let tree = Tree::new(vec![process(1, 0), process(10, 1), process(11, 10), process(12, 11), process(13, 12)]);
        let owners = owners(&tree, &[anchor(1, 10, &[10, 11, 12, 13]), anchor(2, 12, &[])]);
        assert_eq!([10, 11, 12, 13].map(|pid| owners[&pid]), [1, 1, 2, 2]);
        assert!(!owners.contains_key(&1));
    }

    #[test]
    fn who_moved_away_still_belongs_to_its_job() {
        let tree = Tree::new(vec![process(1, 0), process(20, 1), process(21, 20)]);
        let owners = owners(&tree, &[anchor(1, 10, &[10, 20])]);
        assert_eq!((owners[&20], owners[&21]), (1, 1));
    }

    #[test]
    fn who_moved_away_before_anybody_looked_is_known_by_its_group() {
        let tree = Tree::new(vec![process(1, 0), Process { group: 10, ..process(20, 1) }]);
        assert_eq!(owners(&tree, &[anchor(1, 10, &[])]), HashMap::from([(20, 1)]));
    }

    #[test]
    fn a_reused_number_belongs_to_nobody() {
        let tree = Tree::new(vec![process(1, 0), Process { start: 9, group: 10, ..process(10, 1) }]);
        assert!(owners(&tree, &[anchor(1, 10, &[10])]).is_empty());
    }

    #[test]
    fn heavy_work_under_an_agent_is_told_from_the_owners_own() {
        // An agent (10) runs a shell (11) that runs an Editor (12) with a worker (13). The owner opened 20.
        let tree = Tree::new(
            [(1, 0), (10, 1), (11, 10), (12, 11), (13, 12), (20, 1)].map(|(pid, parent)| process(pid, parent)).into(),
        );
        let sightings: HashMap<i32, Sighting> =
            [(10, AGENT), (12, "unity"), (13, "unity"), (20, "unity")].map(|(pid, kind)| (pid, sighting(kind))).into();
        let found = loose(&tree, &sightings, &HashMap::new(), &HashSet::new());
        let short: Vec<_> = found.iter().map(|loose| (loose.process.pid, loose.under_agent)).collect();
        assert_eq!(short, [(10, false), (12, true), (20, false)]);
    }

    #[test]
    fn work_with_a_job_is_not_loose_and_work_of_an_agents_job_is() {
        let tree = Tree::new([(1, 0), (10, 1), (12, 10), (30, 10)].map(|(pid, parent)| process(pid, parent)).into());
        let sightings: HashMap<i32, Sighting> =
            [(10, AGENT), (12, "unity"), (30, "blender")].map(|(pid, kind)| (pid, sighting(kind))).into();
        let owners = HashMap::from([(10, 1), (12, 1), (30, 2)]);
        let found = loose(&tree, &sightings, &owners, &HashSet::from([1]));
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].process.pid, found[0].agent_job, found[0].under_agent), (12, Some(1), true));
    }

    #[test]
    fn this_very_machine_can_be_looked_at_twice() {
        let mut watcher = Watcher::default();
        let first = watcher.look(&Tree::read().unwrap());
        let known = watcher.seen.len();
        assert!(known > 0);
        let _ = (first, watcher.look(&Tree::read().unwrap()));
    }
}
