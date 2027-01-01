//! Random days on random computers. The rules below must hold on all of them.

mod common;

use common::{End, Truth, World, request};
use powercrew_core::governor::{Action, Block, Job, JobId, Mode, Request, State};
use powercrew_core::kinds::Priority;
use powercrew_core::pressure::Color;
use powercrew_core::units::{GB, MB};
use proptest::prelude::*;

const HOUR: u64 = 3_600;

fn priority() -> impl Strategy<Value = Priority> {
    prop::sample::select(Priority::ALL.to_vec())
}

fn job() -> impl Strategy<Value = Truth> {
    let claims = prop::sample::subsequence(vec!["unity", "unity@/one", "gpu", "iphone", "playmode"], 0..=3);
    (500..14_000u64, 1..60u64, 5..300u64, 0..600u64, priority(), claims).prop_map(
        |(memory, ramp, work, arrives, priority, claims)| {
            let claims = claims.into_iter().map(str::to_owned).collect();
            let request = Request { priority, claims, ..request("other", memory * MB) };
            Truth { arrives, ramp, ..Truth::new(request, work) }
        },
    )
}

fn jobs(most: usize) -> impl Strategy<Value = Vec<Truth>> {
    let single = job().boxed();
    // A script uses little by itself. Its forecast covers some of what it starts.
    let family = (job(), prop::collection::vec(job(), 1..4)).prop_map(|(parent, children)| Truth {
        peak: parent.peak / 10,
        children,
        ..parent
    });
    prop::collection::vec(prop_oneof![4 => single, 1 => family], 1..most)
}

fn ram() -> impl Strategy<Value = u64> {
    prop::sample::select(vec![16u64, 24, 32, 36, 48, 64])
}

/// Checks what must be true after every second.
fn check(world: &World) {
    let governor = &world.governor;
    let live: Vec<_> =
        governor.jobs().filter(|job| !matches!(job.state, State::Waiting | State::Held { .. })).collect();
    let is_inside = |child: &Job, parent: &Job| {
        let above = |id: JobId| governor.job(id).and_then(|job| job.request.parent);
        std::iter::successors(child.request.parent, |id| above(*id)).any(|id| id == parent.id)
    };
    let mut held = std::collections::BTreeMap::new();
    for job in &live {
        for claim in &job.request.claims {
            // What a job holds is used by one of those inside of it.
            let lends = live.iter().any(|other| other.request.claims.contains(claim) && is_inside(other, job));
            if !lends {
                held.entry(claim.clone()).or_insert_with(Vec::new).push(job.id);
            }
        }
    }
    for (claim, holders) in held {
        let most = if claim == "unity" { 3 } else { 1 };
        assert!(holders.len() <= most, "{claim} is held by {holders:?}");
    }
}

/// The promises made at the moment something starts.
fn check_promises(world: &World, seen: usize) {
    for (_, action) in &world.log[seen..] {
        let Action::Start(id) = action else { continue };
        // Agents are answered by pressure alone, so their promises may add up to more.
        let Some(job) = world.governor.job(*id).filter(|job| !job.request.agent) else { continue };
        let slack = if job.alone { world.governor.limits.tight_slack } else { world.governor.limits.slack };
        let agents: u64 = world.governor.jobs().filter(|job| job.request.agent).map(|job| job.reserve).sum();
        let promised = world.governor.background() + world.governor.committed() - agents;
        assert!(job.reserve == 0 || promised <= world.ram - slack, "{promised} promised out of {}", world.ram - slack);
    }
}

/// Whatever is left was told that only the owner can make room, or is the parent of a job that was told so.
fn waits_for_the_owner(world: &World) -> bool {
    let jobs: Vec<_> = world.governor.jobs().collect();
    let told = jobs.iter().any(|job| matches!(job.block, Some(Block::TooBig { .. })));
    let has_waiting_child = |id| jobs.iter().any(|job| job.request.parent == Some(id) && job.state == State::Waiting);
    told && jobs.iter().all(|job| job.state == State::Waiting || has_waiting_child(job.id))
}

fn live_through(world: &mut World, seconds: u64) -> bool {
    for _ in 0..seconds {
        let seen = world.log.len();
        let done = world.run_to_the_end(1);
        check(world);
        check_promises(world, seen);
        if done {
            return true;
        }
    }
    false
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 300, failure_persistence: None, ..ProptestConfig::default() })]

    /// With honest forecasts, nothing that was let in makes the machine short, whatever its size.
    #[test]
    fn work_that_was_let_in_never_makes_the_machine_short(ram in ram(), owner in 2..12u64, jobs in jobs(12)) {
        let mut world = World::new(ram, owner.min(ram / 3), Mode::Full);
        for job in jobs {
            world.add(job);
        }
        let done = live_through(&mut world, 12 * HOUR);
        prop_assert!(world.worst < Color::Orange, "{:?}", world.log);
        prop_assert!(done || waits_for_the_owner(&world), "{:?}", world.governor.jobs().collect::<Vec<_>>());
    }

    /// Whatever the jobs really do, each of them ends, or is refused or told why.
    #[test]
    fn everything_ends_or_is_told_why(
        ram in ram(),
        owner in 2..10u64,
        jobs in prop::collection::vec((job(), 50..300u64), 1..10),
    ) {
        let mut world = World::new(ram, owner.min(ram / 3), Mode::Full);
        for (mut job, percent) in jobs {
            job.peak = job.peak / 100 * percent;
            world.add(job);
        }
        let done = live_through(&mut world, 12 * HOUR);
        prop_assert!(done || waits_for_the_owner(&world), "{:?}", world.log);
    }

    /// Agents that all want Unity while they fill the memory themselves.
    #[test]
    fn agents_that_wait_for_unity_never_lock_each_other(ram in ram(), agents in 1..12usize, gb in 1..4u64) {
        let mut world = World::new(ram, 4, Mode::Full);
        for index in 0..agents {
            let claims = vec!["unity".to_owned(), "unity@/one".to_owned()];
            let child = Truth::new(Request { claims, ..request("unity", 8 * GB) }, 60);
            let agent = Request { agent: true, repeatable: false, ..request("agent", gb * GB) };
            world.add(Truth {
                arrives: index as u64,
                children: vec![Truth { patience: Some(90), ..child }],
                ..Truth::new(agent, 30)
            });
        }
        prop_assert!(live_through(&mut world, HOUR), "{:?}", world.log);
    }

    /// The owner's work is never paused while something less urgent runs.
    #[test]
    fn the_owner_is_the_last_to_be_paused(jobs in prop::collection::vec((job(), 100..400u64), 2..8)) {
        let mut world = World::new(32, 6, Mode::Full);
        for (mut job, percent) in jobs {
            job.peak = job.peak / 100 * percent;
            world.add(job);
        }
        for _ in 0..HOUR {
            let seen = world.log.len();
            let done = world.run_to_the_end(1);
            for (_, action) in &world.log[seen..] {
                if let Action::Freeze(id) = action {
                    let frozen = world.governor.job(*id).unwrap().request.priority;
                    let worse = world.governor.jobs().any(|job| {
                        job.state == State::Running && job.request.parent.is_none() && job.request.priority > frozen
                    });
                    prop_assert!(!worse, "{:?}", world.log);
                }
            }
            if done {
                break;
            }
        }
    }
}

/// The same day twice gives the same decisions, so a recorded day can be replayed.
#[test]
fn decisions_repeat() {
    let day = || {
        let mut world = World::new(32, 6, Mode::Full);
        for second in 0..20 {
            world.add(Truth { arrives: second * 7, ..Truth::new(request("other", (second % 9 + 1) * GB), 40) });
        }
        world.run_to_the_end(HOUR);
        assert!(world.ends.values().all(|end| *end == End::Finished));
        world.log
    };
    assert_eq!(day(), day());
}
