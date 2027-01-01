//! One scene per rule.

mod common;

use common::{End, Truth, World, request};
use powercrew_core::governor::{Action, Block, EndWhy, JobId, Limits, Mode, Request, State};
use powercrew_core::kinds::Priority;
use powercrew_core::pressure::{Color, Reading};
use powercrew_core::units::GB;
use powercrew_core::{MINUTE, Millis, SECOND};

fn unity(work: u64) -> Truth {
    let claims = vec!["unity".to_owned(), "unity@/games/one".to_owned()];
    Truth::new(Request { claims, ..request("unity", 8 * GB) }, work)
}

fn heavy(memory_gb: u64, work: u64) -> Truth {
    Truth::new(request("other", memory_gb * GB), work)
}

fn with(priority: Priority, truth: Truth) -> Truth {
    Truth { request: Request { priority, ..truth.request.clone() }, ..truth }
}

#[test]
fn work_starts_at_once_when_it_fits() {
    let mut world = World::new(32, 6, Mode::Full);
    let job = world.add(unity(30));
    world.tick();
    assert!(world.is_running(job));
}

#[test]
fn work_that_does_not_fit_waits_and_says_why() {
    let mut world = World::new(32, 8, Mode::Full);
    let first = world.add(heavy(10, 60));
    let second = world.add(heavy(10, 60));
    world.run(3);
    assert!(world.is_running(first) && !world.is_running(second));
    let block = world.governor.job(world.id(second).unwrap()).unwrap().block.clone().unwrap();
    assert!(matches!(block, Block::Memory { needs, free } if needs == 10 * GB && free < 10 * GB), "{block:?}");
    assert!(world.run_to_the_end(200));
    assert_eq!(world.actions(|action| matches!(action, Action::Wait { .. })).len(), 1, "a reason is said once");
}

#[test]
fn one_project_is_open_in_one_editor() {
    let mut world = World::new(128, 6, Mode::Full);
    let first = world.add(unity(60));
    let second = world.add(unity(60));
    world.run(3);
    let block = world.governor.job(world.id(second).unwrap()).unwrap().block.clone().unwrap();
    let holder = world.id(first).unwrap();
    assert_eq!(block, Block::Resource { name: "unity@project".into(), jobs: vec![holder], outside: false });
}

#[test]
fn the_editor_the_owner_has_open_counts() {
    let mut world = World::new(64, 6, Mode::Full);
    world.tick();
    let job = world.governor.enter(world.now, unity(1).request);
    let reading = *world.governor.reading();
    world.governor.read(world.now, reading, &Default::default(), vec!["unity@/games/one".into()]);
    world.governor.decide(world.now);
    let block = world.governor.job(job).unwrap().block.clone().unwrap();
    assert_eq!(block, Block::Resource { name: "unity@project".into(), jobs: vec![], outside: true });
}

#[test]
fn the_owner_goes_first() {
    let mut world = World::new(32, 8, Mode::Full);
    world.add(heavy(10, 20));
    let old = world.add(with(Priority::Night, heavy(10, 20)));
    let mine = world.add(Truth { arrives: 10, ..with(Priority::Owner, heavy(10, 20)) });
    world.run(24);
    assert!(world.is_running(mine) && !world.is_running(old));
    assert!(world.run_to_the_end(100));
}

#[test]
fn small_work_slips_past_until_the_large_one_has_waited_long_enough() {
    let mut world = World::new(32, 6, Mode::Full);
    world.add(heavy(8, 400));
    let large = world.add(heavy(14, 20));
    let early = world.add(Truth { arrives: 5, ..heavy(3, 20) });
    let late = world.add(Truth { arrives: 130, ..heavy(3, 20) });
    world.run(10);
    assert!(world.is_running(early));
    world.run(200);
    assert!(!world.is_running(late), "its room is kept for the one that came first");
    world.run(200);
    assert!(world.is_running(large) || world.ends.contains_key(&large));
    assert!(world.run_to_the_end(600));
}

#[test]
fn a_large_job_runs_by_itself_when_that_is_the_only_way() {
    // 16 GB leaves 12 for promises: 5 for the owner and the system, 7 free. The job asks for 8.
    let mut world = World::new(16, 3, Mode::Full);
    let small = world.add(heavy(2, 30));
    let large = world.add(heavy(8, 30));
    let after = world.add(Truth { arrives: 40, ..heavy(2, 5) });
    world.run(10);
    assert!(world.is_running(small) && !world.is_running(large));
    assert!(world.told.iter().any(|block| block.starts_with("Alone")), "{:?}", world.told);
    world.run(33);
    assert!(world.is_running(large));
    assert!(!world.is_running(after), "nothing joins a job that runs by itself");
    assert!(world.run_to_the_end(200));
    assert!(world.worst < Color::Orange);
}

#[test]
fn what_the_owner_has_open_is_named_as_the_reason() {
    let mut world = World::new(24, 14, Mode::Full);
    let job = world.add(unity(10));
    world.run(5);
    let block = world.governor.job(world.id(job).unwrap()).unwrap().block.clone().unwrap();
    assert!(matches!(block, Block::TooBig { .. }), "{block:?}");
    world.owner = 4 * GB;
    assert!(world.run_to_the_end(60), "it starts as soon as the owner makes room");
}

#[test]
fn what_is_larger_than_the_machine_is_refused_at_once() {
    let mut world = World::new(16, 3, Mode::Full);
    let job = world.add(heavy(20, 10));
    world.tick();
    assert!(matches!(world.ends[&job], End::Refused(Block::NeverFits { .. })));
}

#[test]
fn a_family_uses_the_turn_of_its_parent() {
    let mut world = World::new(32, 6, Mode::Full);
    let phone = Request { claims: vec!["iphone".into()], ..request("iphone", 12 * GB) };
    let parent = world.add(Truth { peak: GB / 10, children: vec![unity(20)], ..Truth::new(phone, 30) });
    world.run(3);
    assert!(world.is_running(parent));
    assert_eq!(world.governor.committed(), 12 * GB, "the child is already in the parent's forecast");
    assert!(world.run_to_the_end(60));
    assert_eq!(world.ends.values().filter(|end| **end == End::Finished).count(), 2);
}

#[test]
fn a_child_asks_only_for_what_the_parent_did_not_foresee() {
    let mut world = World::new(32, 6, Mode::Full);
    world.add(Truth { peak: 0, children: vec![unity(20)], ..heavy(2, 30) });
    world.run(3);
    assert_eq!(world.governor.committed(), 8 * GB);
}

#[test]
fn a_child_of_an_agent_asks_for_its_own_turn() {
    let mut world = World::new(32, 6, Mode::Full);
    let agent = Request { agent: true, repeatable: false, ..request("agent", GB) };
    world.add(Truth { children: vec![unity(20)], ..Truth::new(agent, 30) });
    world.run(3);
    assert_eq!(world.governor.committed(), 9 * GB);
}

#[test]
fn an_agent_is_answered_at_once() {
    let mut world = World::new(32, 6, Mode::Full);
    world.governor.limits.agents = Some(1);
    let agent = Request { agent: true, repeatable: false, ..request("agent", GB) };
    let first = world.add(Truth::new(agent.clone(), 30));
    let second = world.add(Truth::new(agent, 30));
    world.tick();
    assert!(world.is_running(first));
    assert_eq!(world.ends[&second], End::Refused(Block::Agents { limit: 1 }));
}

#[test]
fn a_caller_that_comes_back_keeps_its_place() {
    let mut world = World::new(32, 8, Mode::Full);
    world.add(heavy(12, 1000));
    world.run(2);
    let ask = |ticket: &str| Request { ticket: Some(ticket.into()), ..request("other", 10 * GB) };
    let first = world.governor.enter(world.now, ask("a"));
    let second = world.governor.enter(world.now + 1, ask("b"));
    world.governor.leave(world.now, first, true);
    assert_eq!(world.governor.line(world.now), [second]);
    assert_eq!(world.governor.enter(world.now + 90 * SECOND, ask("a")), first);
    assert_eq!(world.governor.line(world.now), [first, second]);
    world.governor.leave(world.now, first, true);
    world.governor.decide(world.now + 11 * MINUTE);
    assert!(world.governor.job(first).is_none(), "the place is not kept for ever");
}

/// A job whose forecast was wrong, on a machine that gets short because of it.
fn overgrown(priority: Priority, arrives: u64) -> Truth {
    Truth { peak: 27 * GB, ramp: 20, work: 60, arrives, ..with(priority, heavy(7, 60)) }
}

#[test]
fn when_memory_runs_short_the_least_urgent_and_newest_is_paused_first() {
    let mut world = World::new(32, 6, Mode::Full);
    let mine = world.add(overgrown(Priority::Owner, 2));
    world.add(overgrown(Priority::Request, 0));
    let new = world.add(overgrown(Priority::Request, 1));
    world.governor.limits.slack = 2 * GB;
    world.run(5);
    let new = world.id(new).unwrap();
    assert!(world.run_to_the_end(5_000), "{:?}", world.log);
    let first = world.actions(|action| matches!(action, Action::Freeze(_) | Action::End { .. }))[0].clone();
    assert_eq!(first, Action::Freeze(new), "{:?}", world.log);
    assert_eq!(world.ends[&mine], End::Finished);
}

#[test]
fn night_work_gives_way_instead_of_being_paused() {
    let mut world = World::new(32, 6, Mode::Full);
    world.governor.limits.slack = 2 * GB;
    world.add(overgrown(Priority::Request, 0));
    world.add(overgrown(Priority::Night, 0));
    assert!(world.run_to_the_end(5_000));
    let first = world.actions(|action| matches!(action, Action::Freeze(_) | Action::End { .. }))[0].clone();
    assert_eq!(first, Action::End { job: 2, again: true, why: EndWhy::GaveWay });
}

#[test]
fn the_queue_mode_never_touches_running_work() {
    let mut world = World::new(32, 6, Mode::Queue);
    world.governor.limits.slack = 2 * GB;
    for second in 0..3 {
        world.add(overgrown(Priority::Request, second));
    }
    world.run_to_the_end(1_000);
    let touched = |action: &Action| matches!(action, Action::Freeze(_) | Action::End { .. } | Action::Close(_));
    assert!(world.actions(touched).is_empty());
}

#[test]
fn observing_holds_nothing_and_writes_it_down() {
    let mut world = World::new(32, 8, Mode::Observe);
    let first = world.add(heavy(10, 60));
    let second = world.add(heavy(10, 60));
    world.tick();
    assert!(world.is_running(first) && world.is_running(second));
    assert_eq!(world.actions(|action| matches!(action, Action::WouldWait(2, Block::Memory { .. }))).len(), 1);
}

/// A warm Editor that somebody opened and left there.
fn warm_editor(world: &mut World) -> JobId {
    world.tick();
    let open = Request { project: Some("/games/one".into()), ..unity(1).request };
    let job = world.governor.enter(world.now, open);
    world.governor.decide(world.now);
    world.governor.linger(world.now, job);
    assert_eq!(world.governor.job(job).unwrap().state, State::Resident { used: world.now });
    job
}

fn closes(world: &World) -> usize {
    world.actions(|action| matches!(action, Action::Close(_))).len()
}

#[test]
fn a_warm_editor_closes_when_nobody_uses_it() {
    for mode in [Mode::Queue, Mode::Full] {
        let mut world = World::new(64, 6, mode);
        warm_editor(&mut world);
        world.run(600);
        world.governor.touch(world.now, "/games/one");
        world.run(600);
        assert_eq!(closes(&world), 0, "it was used in between");
        world.run(400);
        assert_eq!(closes(&world), 1);
    }
}

#[test]
fn a_warm_editor_that_somebody_waits_for_closes_sooner() {
    for mode in [Mode::Queue, Mode::Full] {
        let mut world = World::new(64, 6, mode);
        let editor = warm_editor(&mut world);
        let other = world.add(Truth { arrives: 5, ..unity(5) });
        world.run(10);
        assert!(!world.is_running(other), "the project is still open");
        for _ in 0..10 {
            world.governor.touch(world.now, "/games/one");
            world.run(60);
        }
        assert_eq!(closes(&world), 0, "it is in use");
        world.run(90);
        assert_eq!(closes(&world), 1);
        world.governor.finish(editor);
        world.run(3);
        assert!(world.is_running(other));
    }
}

#[test]
fn a_warm_editor_that_started_by_itself_lets_others_in() {
    let mut world = World::new(16, 5, Mode::Queue);
    let editor = warm_editor(&mut world);
    world.owner = GB;
    let small = world.add(Truth { arrives: 20, ..heavy(1, 50) });
    world.run(25);
    assert!(world.governor.job(editor).is_some() && world.is_running(small));
}

#[test]
fn only_the_owner_can_help_when_nothing_is_ours() {
    let mut world = World::new(16, 6, Mode::Full);
    world.run(3);
    world.owner = 26 * GB;
    world.run(60);
    assert!(world.governor.color() >= Color::Orange);
    assert_eq!(world.actions(|action| *action == Action::OnlyTheOwnerCanHelp).len(), 1);
}

#[test]
fn nobody_waits_for_ever_in_yellow() {
    let mut world = World::new(32, 6, Mode::Full);
    world.tick();
    let job = world.governor.enter(world.now, request("other", 2 * GB));
    let mut started = None;
    for second in 0..700 {
        let now = world.now + second * SECOND;
        let reading = Reading { level: 44, demand: 12 * GB, ..*world.governor.reading() };
        world.governor.read(now, reading, &Default::default(), vec![]);
        if world.governor.decide(now).contains(&Action::Start(job)) {
            started = Some(second);
            break;
        }
    }
    assert_eq!(started, Some(600));
}

#[test]
fn two_families_that_wait_for_each_other_are_untangled() {
    let family = |own: &str, wants: &str| {
        let child = Truth::new(Request { claims: vec![wants.into()], ..request("other", GB) }, 10);
        let parent = Request { claims: vec![own.into()], ..request("other", GB) };
        Truth { children: vec![child], ..Truth::new(parent, 20) }
    };
    let mut world = World::new(64, 6, Mode::Queue);
    world.add(family("iphone", "gpu"));
    world.add(family("gpu", "iphone"));
    assert!(world.run_to_the_end(300), "{:?}", world.log);
    assert_eq!(world.ends.values().filter(|end| **end == End::Refused(Block::Stalled)).count(), 1);
}

#[test]
fn without_readings_nothing_starts() {
    let mut world = World::new(32, 6, Mode::Queue);
    world.run(2);
    let job = world.governor.enter(world.now, request("other", GB));
    world.governor.decide(world.now + 20 * SECOND);
    assert_eq!(world.governor.job(job).unwrap().block, Some(Block::Blind));
}

/// A script that starts everything it needs at the same time.
fn script(memory: u64, children: Vec<Truth>) -> Truth {
    let request = Request { repeatable: false, ..request("other", memory * GB) };
    Truth { peak: GB / 10, children, ..Truth::new(request, 10) }
}

fn holding(claims: &[&str], truth: Truth) -> Truth {
    let claims = claims.iter().map(|claim| (*claim).to_owned()).collect();
    Truth { request: Request { claims, ..truth.request.clone() }, ..truth }
}

fn block(world: &World, truth: usize) -> Option<Block> {
    world.governor.job(world.id(truth)?)?.block.clone()
}

fn state(world: &World, truth: usize) -> State {
    world.governor.job(world.id(truth).unwrap()).unwrap().state
}

fn running(world: &World) -> usize {
    world.governor.jobs().filter(|job| job.state == State::Running).count()
}

/// Lets time pass with one reading, whatever the jobs do.
fn stay_at(world: &mut World, level: u8, seconds: u64) -> Vec<Action> {
    let mut actions = Vec::new();
    for _ in 0..seconds {
        world.now += SECOND;
        let reading = Reading { level, ..*world.governor.reading() };
        world.governor.read(world.now, reading, &Default::default(), vec![]);
        actions.extend(world.governor.decide(world.now));
    }
    actions
}

fn ask(world: &mut World, request: Request) -> JobId {
    world.governor.enter(world.now, request)
}

fn state_of(world: &World, job: JobId) -> State {
    world.governor.job(job).unwrap().state
}

#[test]
fn a_script_that_starts_everything_at_once_gets_one_turn_after_another() {
    let mut world = World::new(24, 4, Mode::Full);
    world.add(script(1, (0..6).map(|_| heavy(6, 20)).collect()));
    world.run(3);
    assert_eq!(running(&world), 3, "the script and the two that fit");
    assert!(world.governor.committed() <= 13 * GB);
    assert!(world.run_to_the_end(300), "{:?}", world.log);
    assert!(world.worst < Color::Orange);
}

#[test]
fn the_children_of_a_script_do_not_share_what_exists_once() {
    let mut world = World::new(64, 6, Mode::Full);
    let render = || holding(&["gpu"], heavy(2, 20));
    let parent = world.add(script(1, vec![render(), render()]));
    world.run(3);
    assert!(world.is_running(parent + 1) && !world.is_running(parent + 2));
    assert!(matches!(block(&world, parent + 2), Some(Block::Resource { .. })));

    // What the script holds itself is lent to one of them at a time.
    let mut world = World::new(64, 6, Mode::Full);
    let parent = world.add(holding(&["gpu"], script(1, vec![render(), render()])));
    world.run(3);
    assert!(world.is_running(parent + 1) && !world.is_running(parent + 2));
    assert!(world.run_to_the_end(100));
}

#[test]
fn whoever_waits_for_a_thing_leaves_the_memory_to_the_others() {
    let mut world = World::new(36, 10, Mode::Full);
    world.add(unity(4000));
    let second = world.add(unity(60));
    world.run(130);
    assert!(matches!(block(&world, second), Some(Block::Resource { .. })));
    let small = world.add(Truth { arrives: 131, ..heavy(4, 20) });
    world.run(5);
    assert!(world.is_running(small));
}

#[test]
fn what_never_fits_is_refused_even_while_the_thing_it_needs_is_taken() {
    let mut world = World::new(32, 6, Mode::Full);
    world.add(holding(&["gpu"], heavy(4, 60)));
    let large = world.add(holding(&["gpu"], heavy(40, 60)));
    world.tick();
    assert!(matches!(world.ends[&large], End::Refused(Block::NeverFits { .. })));
}

#[test]
fn night_work_that_is_being_served_does_not_pass_the_day() {
    // One at a time, ten minutes each.
    let mut world = World::new(16, 3, Mode::Full);
    for _ in 0..12 {
        world.add(with(Priority::Night, heavy(6, 600)));
    }
    let mine = world.add(Truth { arrives: 90 * 60, ..heavy(6, 60) });
    world.run(90 * 60 + 601);
    assert!(world.is_running(mine) || world.ends.contains_key(&mine));
}

#[test]
fn night_work_still_gets_a_turn_on_a_busy_day() {
    let mut world = World::new(16, 3, Mode::Full);
    let night = world.add(with(Priority::Night, heavy(6, 60)));
    for index in 0..20 {
        world.add(Truth { arrives: index * 290, ..heavy(6, 300) });
    }
    world.run(2 * 3600);
    assert!(world.ends.contains_key(&night));
}

#[test]
fn a_server_that_never_ends_holds_nobody_back() {
    let mut world = World::new(24, 8, Mode::Full);
    world.tick();
    world.governor.take_in(world.now, None, request("dotnet", 2 * GB), true);
    // It would fit by itself, were it not for the server. The owner is told, and smaller work goes on.
    let large = world.add(Truth { arrives: 1, ..heavy(12, 30) });
    let small = world.add(Truth { arrives: 200, ..heavy(2, 30) });
    world.run(210);
    assert!(matches!(block(&world, large), Some(Block::TooBig { .. })), "{:?}", block(&world, large));
    assert!(world.is_running(small));
}

#[test]
fn a_calm_yellow_lets_one_in_next_to_a_server_and_to_scripts_that_wait() {
    let mut world = World::new(36, 8, Mode::Full);
    world.tick();
    world.governor.take_in(world.now, None, request("dotnet", 2 * GB), true);
    let scripts = [ask(&mut world, request("other", GB)), ask(&mut world, request("other", GB))];
    stay_at(&mut world, 80, 1);
    let inside = scripts.map(|parent| Request { parent: Some(parent), ..request("other", 4 * GB) });
    stay_at(&mut world, 44, 1);
    let [first, second] = inside.map(|request| ask(&mut world, request));
    stay_at(&mut world, 47, 590);
    assert_eq!(state_of(&world, first), State::Waiting);
    stay_at(&mut world, 47, 20);
    assert_eq!((state_of(&world, first), state_of(&world, second)), (State::Running, State::Waiting));
    world.governor.finish(first);
    world.governor.finish(scripts[0]);
    stay_at(&mut world, 47, 2);
    assert_eq!(state_of(&world, second), State::Running);
}

#[test]
fn heat_is_a_delay_and_not_a_wall() {
    let mut world = World::new(32, 6, Mode::Full);
    world.tick();
    let job = ask(&mut world, request("other", 2 * GB));
    let mut hot = |seconds: Millis| {
        let now = world.now + seconds * SECOND;
        let reading = Reading { hot: true, ..*world.governor.reading() };
        world.governor.read(now, reading, &Default::default(), vec![]);
        world.governor.decide(now);
        world.governor.job(job).unwrap().state
    };
    assert_eq!((hot(1), hot(590), hot(610)), (State::Waiting, State::Waiting, State::Running));
}

#[test]
fn a_real_knot_is_untied_next_to_a_server() {
    let family = |own: &str, wants: &str| holding(&[own], script(1, vec![holding(&[wants], heavy(1, 10))]));
    let mut world = World::new(64, 6, Mode::Full);
    world.tick();
    world.governor.take_in(world.now, None, request("dotnet", 2 * GB), true);
    world.add(Truth { arrives: 1, ..family("iphone", "gpu") });
    world.add(Truth { arrives: 1, ..family("gpu", "iphone") });
    assert!(world.run_to_the_end(300), "{:?}", world.log);
    assert_eq!(world.ends.values().filter(|end| **end == End::Refused(Block::Stalled)).count(), 1);
}

#[test]
fn scripts_whose_other_children_work_are_not_a_knot() {
    // Each holds what the other wants next, but in children that are working and will end.
    let render = |work| holding(&["gpu"], heavy(4, work));
    let mut world = World::new(64, 6, Mode::Queue);
    world.add(script(1, vec![unity(120), render(20)]));
    world.add(Truth { arrives: 1, ..script(1, vec![unity(20), render(20)]) });
    assert!(world.run_to_the_end(600), "{:?}", world.log);
    assert!(world.ends.values().all(|end| *end == End::Finished), "{:?}", world.ends);
}

/// Two jobs that run, on a computer that looks fine.
fn two_running(first: Request, second: Request) -> (World, JobId, JobId) {
    let mut world = World::new(36, 8, Mode::Full);
    world.tick();
    let first = ask(&mut world, first);
    stay_at(&mut world, 80, 2);
    let second = ask(&mut world, second);
    stay_at(&mut world, 80, 1);
    (world, first, second)
}

fn precious(priority: Priority) -> Request {
    Request { repeatable: false, priority, ..request("other", 2 * GB) }
}

#[test]
fn paused_work_goes_on_in_a_yellow_that_lasts() {
    let (mut world, _, second) = two_running(request("unity", 8 * GB), precious(Priority::Request));
    assert_eq!(stay_at(&mut world, 39, 1), [Action::Freeze(second)]);
    assert_eq!(stay_at(&mut world, 46, 25), []);
    assert_eq!(stay_at(&mut world, 46, 20), [Action::Thaw(second)]);
}

#[test]
fn the_last_one_is_not_left_paused_in_orange() {
    let (mut world, first, second) = two_running(request("unity", 8 * GB), precious(Priority::Request));
    assert_eq!(stay_at(&mut world, 39, 1), [Action::Freeze(second)]);
    world.governor.finish(first);
    assert_eq!(stay_at(&mut world, 42, 12), [Action::Thaw(second)]);
}

#[test]
fn work_that_cannot_be_repeated_is_paused_for_as_long_as_it_takes() {
    let (mut world, _, second) = two_running(request("unity", 8 * GB), precious(Priority::Night));
    let actions = stay_at(&mut world, 42, 1);
    assert_eq!(actions, [], "yellow pauses nobody");
    let mut actions = stay_at(&mut world, 39, 1);
    actions.extend(stay_at(&mut world, 42, 3600));
    actions.retain(|action| *action != Action::OnlyTheOwnerCanHelp);
    assert_eq!(actions, [Action::Freeze(second)]);
}

#[test]
fn in_red_what_can_be_repeated_goes_first() {
    let (mut world, first, _) = two_running(request("unity", 8 * GB), precious(Priority::Request));
    let actions = stay_at(&mut world, 30, 11);
    let end = actions.iter().find(|action| matches!(action, Action::End { .. }));
    assert_eq!(end, Some(&Action::End { job: first, again: true, why: EndWhy::Memory }));
}

#[test]
fn a_child_that_comes_back_belongs_to_the_script_that_was_run_again() {
    let mut world = World::new(36, 10, Mode::Full);
    world.tick();
    let render = |parent| Request {
        parent: Some(parent),
        claims: vec!["gpu".into()],
        ticket: Some("t".into()),
        ..request("blender", 6 * GB)
    };
    let hog = ask(&mut world, Request { claims: vec!["gpu".into()], ..request("blender", 2 * GB) });
    let script = ask(&mut world, request("other", 8 * GB));
    stay_at(&mut world, 80, 1);
    let child = ask(&mut world, render(script));
    stay_at(&mut world, 80, 1);
    let second = ask(&mut world, Request { claims: vec!["gpu".into()], ..request("blender", 2 * GB) });
    stay_at(&mut world, 80, 1);
    world.governor.leave(world.now, child, true);
    world.governor.finish(script);

    let script = ask(&mut world, request("other", 8 * GB));
    stay_at(&mut world, 80, 1);
    let child = ask(&mut world, render(script));
    assert_eq!(world.governor.line(world.now), [child, second], "it kept its place");
    world.governor.finish(hog);
    stay_at(&mut world, 80, 1);
    assert_eq!((state_of(&world, child), world.governor.root(child)), (State::Running, script));
    assert_eq!(world.governor.committed(), 8 * GB);
}

#[test]
fn a_family_that_presents_itself_again_counts_once_in_any_order() {
    let parent = request("iphone", 12 * GB);
    let child = Request { parent: Some(1), ..request("unity", 8 * GB) };
    for child_first in [true, false] {
        let mut world = World::new(36, 6, Mode::Full);
        world.tick();
        let mut family = vec![(1, parent.clone()), (2, child.clone())];
        if child_first {
            family.reverse();
        }
        for (id, request) in family {
            assert_eq!(world.governor.take_in(world.now, Some(id), request, false), id);
        }
        assert_eq!((world.governor.committed(), world.governor.root(2)), (12 * GB, 1));
    }
}

#[test]
fn a_step_that_is_known_before_its_script_belongs_to_it_afterwards() {
    for has_number in [false, true] {
        let mut world = World::new(36, 6, Mode::Queue);
        world.tick();
        let bench = |request| needs(&["bench"], request);
        let first = start_all(&mut world, [bench(request("other", GB))])[0];
        let script = world.governor.reserve();
        let step = inside(script, bench(request("other", GB)));
        let step = if has_number {
            // From before, and smaller than the one of the script.
            world.governor.take_in(world.now, Some(0), step, false)
        } else {
            ask(&mut world, step)
        };
        assert!(step > script, "{step} {script}");
        stay_at(&mut world, 80, 1);
        let script_bench = bench(request("other", GB));
        assert_eq!(world.governor.take_in(world.now, Some(script), script_bench, false), script);
        world.governor.finish(first);
        stay_at(&mut world, 80, 1);
        assert_eq!((state_of(&world, step), world.governor.root(step)), (State::Running, script));
    }
}

#[test]
fn what_a_job_leaves_running_belongs_to_the_one_around_it() {
    let mut world = World::new(36, 6, Mode::Queue);
    world.tick();
    let script = start_all(&mut world, [needs(&["bench"], request("other", GB))])[0];
    let step = start_all(&mut world, [inside(script, request("other", GB))])[0];
    let left = start_all(&mut world, [inside(step, agent())])[0];
    world.governor.finish(step);
    let work = ask(&mut world, inside(left, needs(&["bench"], request("other", GB))));
    stay_at(&mut world, 80, 1);
    assert_eq!(state_of(&world, work), State::Running, "the script lends it the bench");
    world.governor.finish(script);
    assert_eq!(world.governor.job(left).unwrap().request.parent, None);
}

#[test]
fn observing_judges_the_others_as_if_the_held_one_were_not_there() {
    let mut world = World::new(32, 8, Mode::Observe);
    world.add(heavy(10, 60));
    let held = world.add(script(10, vec![heavy(12, 10)]));
    let small = world.add(Truth { arrives: 5, ..heavy(2, 10) });
    world.run(10);
    let would = world.actions(|action| matches!(action, Action::WouldWait(..)));
    assert!(matches!(would[..], [Action::WouldWait(job, _)] if Some(*job) == world.id(held)), "{would:?}");
    assert!(world.is_running(small));
}

#[test]
fn a_wait_is_counted_once_however_often_its_reason_changes() {
    let mut world = World::new(36, 10, Mode::Queue);
    world.add(heavy(17, 9000));
    let job = world.add(heavy(6, 60));
    world.run(2);
    let mut waits = vec![];
    for round in 0..10 {
        waits.extend(stay_at(&mut world, if round % 2 == 0 { 44 } else { 55 }, 30));
    }
    assert!(waits.len() > 5 && waits.iter().all(|wait| matches!(wait, Action::Wait { first: false, .. })));
    let first = world.actions(|action| matches!(action, Action::Wait { first: true, .. }));
    assert_eq!(first.len(), 1);
    assert_eq!(state(&world, job), State::Waiting);
}

#[test]
fn a_large_disk_needs_no_larger_reserve() {
    let floor = |total: u64| Limits::for_machine(36 * GB, total * GB).disk_floor / GB;
    assert_eq!((floor(250), floor(300), floor(1000), floor(8000)), (20, 24, 30, 30));
}

fn needs(claims: &[&str], request: Request) -> Request {
    Request { claims: claims.iter().map(|claim| (*claim).to_owned()).collect(), ..request }
}

fn inside(parent: JobId, request: Request) -> Request {
    Request { parent: Some(parent), ..request }
}

fn agent() -> Request {
    Request { agent: true, repeatable: false, ..request("agent", GB) }
}

/// Asks for a turn for each of them, one after the other, and sees them start.
fn start_all(world: &mut World, requests: impl IntoIterator<Item = Request>) -> Vec<JobId> {
    let mut jobs = Vec::new();
    for request in requests {
        let job = ask(world, request);
        stay_at(world, 80, 1);
        assert_eq!(state_of(world, job), State::Running);
        jobs.push(job);
    }
    jobs
}

/// Whom the brake touched.
fn slowed(actions: Vec<Action>) -> Vec<Action> {
    actions.into_iter().filter(|action| *action != Action::OnlyTheOwnerCanHelp).collect()
}

#[test]
fn a_warm_editor_that_a_script_left_open_makes_room_for_its_next_step() {
    let mut world = World::new(36, 8, Mode::Queue);
    world.tick();
    let script = start_all(&mut world, [request("other", GB)])[0];
    let in_project = || inside(script, Request { project: Some("/games/one".into()), ..unity(1).request });
    let editor = start_all(&mut world, [in_project()])[0];
    world.governor.linger(world.now, editor);
    let test = ask(&mut world, in_project());
    assert_eq!(slowed(stay_at(&mut world, 80, 110)).len(), 1, "it waits, and the Editor was used a moment ago");
    assert_eq!(stay_at(&mut world, 80, 20), [Action::Close(editor)]);
    world.governor.finish(editor);
    stay_at(&mut world, 80, 1);
    assert_eq!(state_of(&world, test), State::Running);
}

#[test]
fn a_script_that_only_waits_does_not_count_as_somebody_who_runs() {
    let mut world = World::new(36, 8, Mode::Full);
    world.tick();
    let bake = needs(&["gpu"], precious(Priority::Request));
    let jobs = start_all(&mut world, [request("other", GB), bake]);
    let child = ask(&mut world, inside(jobs[0], needs(&["gpu"], request("blender", GB))));
    stay_at(&mut world, 80, 1);
    assert_eq!(slowed(stay_at(&mut world, 38, 600)), [], "the script waits for the bake");
    world.governor.finish(jobs[1]);
    stay_at(&mut world, 80, 1);
    assert_eq!(state_of(&world, child), State::Running);
}

#[test]
fn the_last_one_goes_on_although_a_script_waits_for_it() {
    let mut world = World::new(36, 8, Mode::Full);
    world.tick();
    let bake = needs(&["gpu"], precious(Priority::Request));
    let jobs = start_all(&mut world, [request("other", GB), request("unity", 8 * GB), bake]);
    ask(&mut world, inside(jobs[0], needs(&["gpu"], request("blender", GB))));
    stay_at(&mut world, 80, 1);
    assert_eq!(stay_at(&mut world, 39, 1), [Action::Freeze(jobs[2])]);
    world.governor.finish(jobs[1]);
    assert_eq!(slowed(stay_at(&mut world, 42, 12)), [Action::Thaw(jobs[2])]);
}

#[test]
fn a_script_lends_what_it_holds_through_the_agent_it_calls() {
    let mut world = World::new(36, 8, Mode::Full);
    world.tick();
    let script = start_all(&mut world, [needs(&["gpu"], request("other", 8 * GB))])[0];
    let agent = start_all(&mut world, [inside(script, agent())])[0];
    let render = || inside(agent, needs(&["gpu"], request("blender", 6 * GB)));
    start_all(&mut world, [render()]);
    assert_eq!(world.governor.committed(), 8 * GB, "the forecast of the script covers all of it");
    let second = ask(&mut world, render());
    stay_at(&mut world, 80, 1);
    assert_eq!(state_of(&world, second), State::Waiting, "it is lent to one at a time");
}

#[test]
fn an_agent_inside_a_script_is_never_slowed_down_and_its_work_is() {
    let mut world = World::new(64, 8, Mode::Full);
    world.tick();
    let older = start_all(&mut world, [request("unity", GB)])[0];
    let script = start_all(&mut world, [request("other", GB)])[0];
    let agent = start_all(&mut world, [inside(script, agent())])[0];
    let own = start_all(&mut world, [inside(agent, request("blender", GB))])[0];
    let beside = start_all(&mut world, [inside(script, request("blender", GB))])[0];
    let paused = slowed(stay_at(&mut world, 38, 300));
    assert_eq!(paused, [Action::Freeze(beside), Action::Freeze(own)], "the oldest goes on");
    let mut ended = Vec::new();
    for _ in 0..60 {
        for action in slowed(stay_at(&mut world, 20, 1)) {
            let Action::End { job, .. } = action else { panic!("{action:?}") };
            world.governor.finish(job);
            ended.push(job);
        }
    }
    ended.sort_unstable();
    assert_eq!(ended, [older, own, beside], "neither the agent nor the script around it");
    world.governor.finish(agent);
    assert_eq!(
        world.governor.stop(world.now, script),
        Some(Action::End { job: script, again: false, why: EndWhy::Asked })
    );
}

#[test]
fn what_is_missing_is_said_in_full() {
    let mut world = World::new(36, 32, Mode::Queue);
    let job = world.add(heavy(8, 10));
    world.run(3);
    let Some(Block::TooBig { needs, missing }) = block(&world, job) else { panic!("{:?}", block(&world, job)) };
    assert_eq!(needs, 8 * GB);
    assert!(missing > needs, "{missing} are missing");
    world.owner -= missing - GB / 100;
    world.run(15);
    assert!(!world.is_running(job));
    world.owner -= GB / 100;
    world.run(15);
    assert!(world.is_running(job));
}
