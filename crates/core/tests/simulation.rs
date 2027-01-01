//! Random days on random computers. The rules below must hold on all of them.

mod common;

use common::{End, Truth, World, request};
use powercrew_core::SECOND;
use powercrew_core::governor::{Action, Block, Governor, Job, JobId, Limits, Mode, Request, State};
use powercrew_core::kinds::Priority;
use powercrew_core::pressure::{Color, Reading};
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

/// A script that calls an agent, which starts heavy work of its own, and perhaps more work next to it.
fn script_with_an_agent() -> impl Strategy<Value = Truth> {
    let work = || prop::collection::vec(job(), 1..3);
    (job(), work(), work(), 50..300u64).prop_map(|(parent, inner, mut beside, percent)| {
        let agent = Request { agent: true, repeatable: false, ..request("agent", GB) };
        let grown = |job: Truth| Truth { peak: job.peak / 100 * percent, ..job };
        beside = beside.into_iter().map(grown).collect();
        beside.push(Truth { children: inner.into_iter().map(grown).collect(), ..Truth::new(agent, 30) });
        Truth { peak: parent.peak / 10, children: beside, ..parent }
    })
}

fn ram() -> impl Strategy<Value = u64> {
    prop::sample::select(vec![16u64, 24, 32, 36, 48, 64])
}

fn is_inside(world: &World, child: &Job, parent: JobId) -> bool {
    let above = |id: &JobId| world.governor.job(*id).and_then(|job| job.request.parent);
    std::iter::successors(child.request.parent, above).any(|id| id == parent)
}

/// Checks what must be true after every second.
fn check(world: &World) {
    let governor = &world.governor;
    let live: Vec<_> =
        governor.jobs().filter(|job| !matches!(job.state, State::Waiting | State::Held { .. })).collect();
    let mut held = std::collections::BTreeMap::new();
    for job in &live {
        for claim in &job.request.claims {
            // What a job holds is used by one of those inside of it.
            let lends =
                live.iter().any(|other| other.request.claims.contains(claim) && is_inside(world, other, job.id));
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

/// Whatever is left was told that only the owner can make room, or waits for a job that was told so.
fn waits_for_the_owner(world: &World) -> bool {
    let jobs: Vec<_> = world.governor.jobs().collect();
    let told = jobs.iter().any(|job| matches!(job.block, Some(Block::TooBig { .. })));
    let waits_inside = |id| jobs.iter().any(|job| job.state == State::Waiting && is_inside(world, job, id));
    told && jobs.iter().all(|job| job.state == State::Waiting || waits_inside(job.id))
}

/// Whether somebody runs who does not only wait for those it started.
fn somebody_works(world: &World) -> bool {
    let jobs: Vec<_> = world.governor.jobs().collect();
    let stands = |job: &&&Job| matches!(job.state, State::Waiting | State::Frozen { .. });
    let waits = |id| jobs.iter().filter(stands).any(|job| is_inside(world, job, id));
    jobs.iter().any(|job| job.state == State::Running && !job.request.agent && !waits(job.id))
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

    /// An agent and the script around it are never paused or ended, and they do not wait for each other for ever.
    #[test]
    fn a_script_and_the_agent_it_calls_are_left_alone(
        ram in ram(),
        scripts in prop::collection::vec(script_with_an_agent(), 1..4),
        others in jobs(4),
    ) {
        let mut world = World::new(ram, 4, Mode::Full);
        for truth in scripts.into_iter().chain(others) {
            world.add(truth);
        }
        let mut done = false;
        for _ in 0..12 * HOUR {
            let seen = world.log.len();
            done = live_through(&mut world, 1);
            for (_, action) in &world.log[seen..] {
                if let Action::Freeze(id) | Action::End { job: id, .. } = action {
                    let has_agent = world.governor.family(*id).any(|id| world.governor.job(id).unwrap().request.agent);
                    prop_assert!(!has_agent, "{:?}", world.log);
                }
            }
            if done {
                break;
            }
        }
        prop_assert!(done || waits_for_the_owner(&world), "{:?}", world.log);
    }

    /// While somebody is paused, somebody else gets somewhere. Otherwise nobody would give memory back.
    #[test]
    fn nobody_is_paused_for_the_sake_of_those_who_only_wait(
        jobs in prop::collection::vec((any::<prop::sample::Index>(), any::<bool>(), any::<bool>()), 2..8),
    ) {
        let mut world = World::new(64, 6, Mode::Full);
        world.tick();
        let stay_at = |world: &mut World, level: u8| {
            world.now += SECOND;
            let reading = Reading { level, ..*world.governor.reading() };
            world.governor.read(world.now, reading, &Default::default(), Vec::new());
            world.governor.decide(world.now);
        };
        let mut ids = Vec::new();
        for (parent, is_inside, needs_gpu) in jobs {
            let parent = (is_inside && !ids.is_empty()).then(|| *parent.get(&ids));
            let claims = if needs_gpu { vec!["gpu".to_owned()] } else { Vec::new() };
            ids.push(world.governor.enter(world.now, Request { parent, claims, ..request("other", GB) }));
            stay_at(&mut world, 80);
        }
        let mut stuck = 0;
        for _ in 0..600 {
            stay_at(&mut world, 38);
            let paused = world.governor.jobs().filter(|job| matches!(job.state, State::Frozen { .. })).count();
            stuck = if paused > 0 && !somebody_works(&world) { stuck + 1 } else { 0 };
            // One of them goes on every ten seconds.
            prop_assert!(stuck <= 11 * paused, "{:?}", world.governor.jobs().collect::<Vec<_>>());
        }
    }

    /// Jobs present themselves in any order after a restart, and lend the same things to each other.
    #[test]
    fn a_family_is_the_same_in_whatever_order_it_comes_back(
        family in prop::collection::vec((any::<prop::sample::Index>(), 1..9u64, prop::bool::weighted(0.3)), 1..8),
        order in any::<prop::sample::Selector>(),
    ) {
        let members: Vec<(JobId, Request)> = (1..).zip(&family).map(|(id, (parent, gb, agent))| {
            let parent = (id > 1).then(|| parent.index(id as usize - 1) as JobId + 1);
            (id, Request { parent, agent: *agent, ..request("other", gb * GB) })
        }).collect();
        let mut shuffled = Vec::new();
        let mut left = members.clone();
        while !left.is_empty() {
            let index = order.select(0..left.len());
            shuffled.push(left.remove(index));
        }
        let come_back = |members: Vec<(JobId, Request)>| {
            let mut governor = Governor::new(Limits::for_machine(64 * GB, 1000 * GB), Mode::Full, 1);
            for (id, request) in members {
                governor.take_in(0, Some(id), request, false);
            }
            let roots: Vec<JobId> = governor.jobs().map(|job| governor.root(job.id)).collect();
            (governor.committed(), roots)
        };
        prop_assert_eq!(come_back(members), come_back(shuffled));
    }

    /// What the owner is told to free is enough, and not more than that.
    #[test]
    fn what_is_missing_is_exactly_what_is_missing(ram in ram(), used in 1..70_000u64, memory in 500..14_000u64) {
        let ask = |demand: u64| {
            let mut governor = Governor::new(Limits::for_machine(ram * GB, 1000 * GB), Mode::Queue, 1);
            let reading = Reading { ram: ram * GB, demand, level: 100, disk_free: 500 * GB, ..Reading::default() };
            governor.read(0, reading, &Default::default(), Vec::new());
            governor.would_wait(0, &request("other", memory * MB))
        };
        if let Some(Block::TooBig { missing, .. }) = ask(used * MB) {
            prop_assert_eq!(ask((used * MB).saturating_sub(missing)), None);
            let almost = ask((used * MB).saturating_sub(missing - 1));
            prop_assert_eq!(almost, Some(Block::TooBig { needs: memory * MB, missing: 1 }));
        }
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
