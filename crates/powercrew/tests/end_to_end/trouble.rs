//! When something goes wrong at the worst moment: the service leaves or comes back, somebody gives up, memory runs out.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;

use powercrew_core::proto::{Enter, PROTOCOL, ToClient, ToService};

use super::service::is_over_in;
use super::*;

/// Runs until nobody is left and says how many were running at the same time.
const MARKED: &str = "echo + >> log; sleep 0.5; echo - >> log";

fn most_at_once(world: &World) -> i32 {
    let (mut now, mut highest) = (0, 0);
    for line in fs::read_to_string(world.path("log")).unwrap().lines() {
        now += if line == "+" { 1 } else { -1 };
        highest = highest.max(now);
    }
    highest
}

fn game(world: &World) -> PathBuf {
    let game = world.path("game");
    fs::create_dir_all(game.join("ProjectSettings")).unwrap();
    fs::write(game.join("ProjectSettings/ProjectVersion.txt"), "").unwrap();
    game
}

#[test]
fn what_ran_without_the_service_gets_in_line_when_it_returns() {
    let mut world = World::new("mode = \"queue\"");
    let jobs: Vec<Job> = (0..5).map(|_| world.job(&["--kind", "slow"], &MARKED.replace("0.5", "1.5"))).collect();
    world.until("one runs", |world| world.path("log").exists());
    world.start();
    for job in jobs {
        let out = job.end();
        assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    }
    assert_eq!(most_at_once(&world), 1);
}

#[test]
fn observing_holds_nothing_without_the_service_either() {
    let world = World::new("mode = \"observe\"");
    let first = world.job(&["--kind", "slow"], "echo $$ > me.pid; exec sleep 60");
    world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some());
    assert_eq!(code(&world.job(&["--kind", "slow"], "true").end()), 0);
    signal(first.id(), libc::SIGTERM);
    first.end();
}

#[test]
fn a_service_that_is_stuck_is_the_same_as_none() {
    let mut world = World::started("mode = \"queue\"");
    let first = world.job(&["--kind", "slow"], "echo $$ > me.pid; exec sleep 60");
    world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some());
    let waiting = world.job(&["--kind", "slow"], "echo > ran");
    world.until("it waits", |world| world.jobs().len() == 2);
    let service = world.service.as_ref().unwrap().id() as i32;
    signal(service, libc::SIGSTOP);
    world.until_for("it goes on alone", Duration::from_secs(60), |world| world.path("ran").exists());
    assert_eq!(code(&waiting.end()), 0);
    world.kill_service();
    signal(first.id(), libc::SIGTERM);
    first.end();
}

/// A client that says exactly what it is told to, whenever.
struct Raw(BufReader<UnixStream>);

impl Raw {
    fn new(world: &World) -> Raw {
        let mut raw = Raw(BufReader::new(UnixStream::connect(world.root.join("h/service.sock")).unwrap()));
        raw.say(&ToService::Hello { protocol: PROTOCOL, version: "test".into() });
        raw
    }

    fn say(&mut self, message: &ToService) {
        writeln!(self.0.get_mut(), "{}", serde_json::to_string(message).unwrap()).unwrap();
    }

    fn hear(&mut self, wanted: impl Fn(&ToClient) -> bool) {
        for line in (&mut self.0).lines() {
            if wanted(&serde_json::from_str(&line.unwrap()).unwrap()) {
                return;
            }
        }
        panic!("it never said that");
    }
}

fn slow() -> ToService {
    ToService::Enter(Enter { kind: "slow".into(), label: "slow".into(), ..Enter::default() })
}

#[test]
fn a_turn_given_to_somebody_who_just_left_is_given_to_the_next() {
    let world = World::started("mode = \"queue\"");
    for hold in [false, true] {
        let mut raw = Raw::new(&world);
        raw.say(&slow());
        raw.hear(|said| matches!(said, ToClient::Go { .. }));
        raw.say(&ToService::Leave { hold });
        world.until("nothing is left of it", |world| world.jobs().is_empty());
    }
    let mut raw = Raw::new(&world);
    raw.say(&slow());
    raw.say(&slow());
    raw.hear(|said| matches!(said, ToClient::Failed { .. }));
    drop(raw);
    world.until("there was only one", |world| world.jobs().is_empty());
    assert_eq!(code(&world.job(&["--kind", "slow", "--wait", "1s"], "true").end()), 0);
}

/// Work that takes its time to end after it was asked to.
const SLOW_TO_END: &str = "echo x >> runs; trap 'sleep 3; exit 1' TERM; while :; do sleep 0.05; done";

fn runs(world: &World) -> usize {
    fs::read_to_string(world.path("runs")).unwrap_or_default().lines().count()
}

#[test]
fn work_that_was_called_off_does_not_come_back() {
    let world = World::started("mode = \"full\"");
    for emergency_first in [true, false] {
        let _ = fs::remove_file(world.path("runs"));
        world.memory(CALM);
        let job = world.job(&["--kind", "slow"], SLOW_TO_END);
        world.until("it is seen", |world| runs(world) == 1 && world.jobs().iter().any(|job| job.used > 0));
        let is_ending = |world: &World| world.jobs().iter().any(|job| job.state == Doing::Ending);
        if emergency_first {
            world.memory(VERY_SHORT);
            world.until("it is being ended", is_ending);
            signal(job.id(), libc::SIGTERM);
        } else {
            signal(job.id(), libc::SIGTERM);
            world.memory(VERY_SHORT);
        }
        assert!([1, 143].contains(&code(&job.end())));
        assert_eq!(runs(&world), 1);
        world.until("nothing is left", |world| world.jobs().is_empty());
    }
}

#[test]
fn what_the_owner_stops_does_not_come_back_either() {
    let world = World::started("mode = \"full\"");
    let job = world.job(&["--kind", "slow"], SLOW_TO_END);
    world.until("it is seen", |world| runs(world) == 1 && world.jobs().iter().any(|job| job.used > 0));
    world.memory(VERY_SHORT);
    world.until("it is being ended", |world| world.jobs().iter().any(|job| job.state == Doing::Ending));
    let id = world.jobs()[0].id.to_string();
    assert_eq!(code(&world.command(&["stop", &id]).output().unwrap()), 0);
    let out = job.end();
    assert_eq!((code(&out), runs(&world)), (130, 1));
    assert!(text(&out.stderr).contains("Do not run it again unless the owner asks"), "{}", text(&out.stderr));
}

#[test]
fn what_the_owner_stops_while_it_puts_its_work_away_does_not_come_back() {
    let world = World::started("mode = \"full\"");
    // The command leaves at once, and what it started takes its time.
    let saves = "trap \"echo > saving; sleep 3; exit\" TERM; while :; do sleep 0.05; done";
    let job = world.job(&["--kind", "slow"], &format!("echo x >> runs; sh -c '{saves}' & wait"));
    world.until("it is seen", |world| runs(world) == 1 && world.jobs().iter().any(|job| job.used > 0));
    sleep(Duration::from_secs(1));
    world.memory(VERY_SHORT);
    world.until("it puts its work away", |world| world.path("saving").exists());
    sleep(Duration::from_millis(500));
    let id = world.jobs()[0].id.to_string();
    assert_eq!(code(&world.command(&["stop", &id]).output().unwrap()), 0);
    world.memory(CALM);
    let out = is_over_in(15, job);
    assert_eq!((code(&out), runs(&world)), (130, 1), "{}", text(&out.stderr));
}

#[test]
fn a_stop_names_the_job_that_really_ends() {
    let world = World::started("mode = \"queue\"");
    let sleeps = |name: &str| format!("{POWERCREW} run -- sh -c 'echo $$ > {name}.pid; exec sleep 60'");
    let claude = world.shim("claude", "echo $$ > claude.pid; exec sleep 60");
    let stop = |label: &str, agents: usize| {
        let name = format!("{label}.pid");
        world.until("all run", |world| {
            pid_in(&world.path(&name)).is_some() && world.jobs().iter().filter(|job| job.agent).count() == agents
        });
        let inner = world.jobs().iter().filter(|job| !job.agent).map(|job| job.id).max().unwrap();
        let out = world.command(&["stop", &inner.to_string()]).output().unwrap();
        assert_eq!(code(&out), 0, "{}", text(&out.stderr));
        (inner, text(&out.stdout))
    };
    let job = world.job(&[], &format!("{}; true", sleeps("step")));
    let (inner, said) = stop("step", 0);
    assert_eq!(said, format!("ending job {} and everything it started, job {inner} included\n", inner - 1));
    assert_eq!(code(&is_over_in(10, job)), 130);
    // A script with an agent in it goes on, because the agent would stop with it.
    let script =
        format!("{claude:?} & until [ -e claude.pid ]; do sleep 0.05; done; {}; echo > went_on", sleeps("render"));
    let job = world.job(&[], &script);
    let (inner, said) = stop("render", 1);
    assert_eq!(said, format!("ending job {inner}\n"));
    world.until("the script goes on", |world| world.path("went_on").exists());
    signal(pid_in(&world.path("claude.pid")).unwrap(), libc::SIGTERM);
    is_over_in(10, job);
}

#[test]
fn the_time_it_was_running_is_not_time_in_line() {
    let world = World::started("mode = \"full\"");
    let job = world.job(&["--kind", "slow", "--wait", "4s"], "echo x >> runs; exec sleep 60");
    world.until("it runs", |world| runs(world) == 1);
    sleep(Duration::from_secs(4));
    world.memory(VERY_SHORT);
    world.until("it is in line again", |world| world.jobs().iter().any(|job| job.state == Doing::Waiting));
    let since = Instant::now();
    assert!(world.jobs()[0].waited < 3_000, "{:?}", world.jobs());
    assert_eq!(code(&job.end()), 75);
    assert!(since.elapsed() > Duration::from_secs(3), "after {:?}", since.elapsed());
}

#[test]
fn whoever_gives_up_after_an_emergency_is_told_that_it_did_run() {
    let world = World::started("mode = \"full\"");
    let job = world.job(&["--kind", "slow", "--wait", "1s"], "echo x >> runs; exec sleep 60");
    world.until("it runs", |world| runs(world) == 1);
    world.memory(VERY_SHORT);
    let out = job.end();
    assert_eq!(code(&out), 75);
    let said = text(&out.stderr);
    assert!(said.contains("ended half way") && !said.contains("nothing ran"), "{said}");
}

#[test]
fn a_pause_is_explained() {
    let world = World::started("mode = \"full\"");
    let _older = world.older_job();
    let job = world.job(&["--kind", "slow"], &counter(40));
    world.until("it counts", |world| counted(world) > 3);
    world.memory(SHORT);
    world.until("it is paused", |world| world.jobs().iter().any(|job| job.state == Doing::Paused));
    let why = text(&world.command(&["why"]).output().unwrap().stdout);
    assert!(why.contains("(sh) paused: for ") && why.contains("goes on by itself"), "{why}");
    world.memory(CALM);
    let out = job.end();
    let said = text(&out.stderr);
    assert!(said.contains("`sh` is paused because") && said.contains("`sh` goes on"), "{said}");
}

#[test]
#[cfg(target_os = "linux")] // macOS has no `setsid` command.
fn what_a_killed_command_left_behind_does_not_stay_paused() {
    let world = World::started("mode = \"full\"");
    let _older = world.older_job();
    let script = "echo $$ > me.pid; setsid sh -c 'echo $$ > child.pid; exec sleep 60' > /dev/null 2>&1 & wait";
    let job = world.job(&["--kind", "slow"], script);
    world.until("both run", |world| pid_in(&world.path("child.pid")).is_some());
    let (pid, child) = (pid_in(&world.path("me.pid")).unwrap(), pid_in(&world.path("child.pid")).unwrap());
    world.memory(SHORT);
    world.until("both are paused", |_| is_stopped(pid) && is_stopped(child));
    signal(pid, libc::SIGKILL);
    assert_eq!(code(&job.end()), 137);
    assert!(is_alive(child) && !is_stopped(child));
}

#[test]
fn a_detached_job_keeps_its_code_when_nobody_counts_it() {
    for mode in ["off", "queue"] {
        let world = World::started(&format!("mode = \"{mode}\""));
        let claude = world.shim("claude", "echo the answer; exit 4");
        for command in [&["sh", "-c", "echo the answer; exit 4"][..], &[claude.to_str().unwrap(), "-p", "x"]] {
            let out = world.run(&[&["--detach", "--"], command].concat());
            let name = text(&out.stdout).trim().to_owned();
            let out = world.command(&["wait", &name]).output().unwrap();
            assert_eq!((code(&out), text(&out.stdout).as_str()), (4, "the answer\n"), "{mode} {command:?}");
        }
    }
}

#[test]
fn a_detached_job_answers_to_its_number_and_to_its_name() {
    let world = World::started("mode = \"queue\"");
    let start = || {
        let out = world.run(&["--detach", "--", "sh", "-c", "while [ ! -e over ]; do sleep 0.1; done; exit 4"]);
        let name = text(&out.stdout).trim().to_owned();
        world.until("it is listed", |world| world.jobs().iter().any(|job| job.name.as_deref() == Some(&name)));
        (world.jobs()[0].id.to_string(), name)
    };
    let (number, name) = start();
    let list = text(&world.command(&["ps"]).output().unwrap().stdout);
    assert!(list.contains(&format!("powercrew wait {name}")), "{list}");
    let wait = world.command(&["wait", &number]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    sleep(Duration::from_millis(300));
    fs::write(world.path("over"), "").unwrap();
    assert_eq!(code(&wait.wait_with_output().unwrap()), 4);
    fs::remove_file(world.path("over")).unwrap();
    let (_, name) = start();
    assert_eq!(code(&world.command(&["stop", &name]).output().unwrap()), 0);
    assert_eq!(code(&world.command(&["wait", &name]).output().unwrap()), 130);
}

#[test]
fn a_mistake_in_the_settings_keeps_nobody_from_working() {
    let world = World::new("mode = \"queue\"");
    let settings = world.root.join("h/config.toml");
    assert_eq!(code(&world.run(&["--kind", "slwo", "--", "true"])), 1, "a wrong name is said");
    let good = fs::read_to_string(&settings).unwrap();
    fs::write(&settings, format!("{good}agentes = 6\n")).unwrap();
    let out = world.run(&["--kind", "slow", "--", "echo", "ran"]);
    assert_eq!((code(&out), text(&out.stdout).as_str()), (0, "ran\n"), "{}", text(&out.stderr));
    fs::write(&settings, good).unwrap();
    fs::write(world.path("powercrew.toml"), "[kinds.bake]\nmemory = \"5 gigas\"\n").unwrap();
    let out = world.run(&["--kind", "bake", "--", "echo", "ran"]);
    assert_eq!((code(&out), text(&out.stdout).as_str()), (0, "ran\n"), "{}", text(&out.stderr));
}

#[test]
fn the_service_takes_up_what_changes_in_the_settings() {
    let world = World::started("mode = \"observe\"");
    let settings = world.root.join("h/config.toml");
    let text = fs::read_to_string(&settings).unwrap();
    fs::write(&settings, text.replace("observe", "full").replace("[limits]", "[limits]\nslack = \"9GB\"")).unwrap();
    world.until("it is in force", |world| {
        world.look().is_some_and(|picture| picture.mode == Mode::Full && picture.limits.slack == 9 * GB)
    });
    fs::write(&settings, "mode = ").unwrap();
    world.until("the mistake is written down", |world| world.log().contains("the settings stay as they were"));
    assert_eq!(world.look().unwrap().mode, Mode::Full);
}

#[test]
#[cfg(target_os = "linux")] // Only Linux has `/dev/full`.
fn a_full_disk_does_not_end_the_service() {
    let mut world = World::new("mode = \"full\"");
    let full = fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
    let mut command = world.command(&["service", "run"]);
    world.service = Some(command.stdout(Stdio::null()).stderr(full).spawn().unwrap());
    world.until("it answers", |world| world.look().is_some());
    world.memory(SHORT);
    world.until("the colour changes", |world| world.look().is_some_and(|picture| picture.color as usize > 0));
    assert_eq!(world.service.as_mut().unwrap().try_wait().unwrap(), None);
}

#[test]
fn what_never_speaks_is_still_known_after_a_restart() {
    let (mut world, cli) = with_warm_editor("");
    let claude = world.shim("claude", "echo $$ > me.pid; exec sleep 60");
    let mut agent = world.program(&claude, &[]).spawn().unwrap();
    world.until("the agent is open", |world| world.jobs().iter().any(|job| job.agent && job.used > 0));
    let summary = |world: &World| {
        let mut jobs: Vec<_> = world.jobs().iter().map(|job| (job.id, job.kind.clone(), job.state)).collect();
        jobs.sort_by_key(|job| job.0);
        jobs
    };
    let before = summary(&world);
    assert_eq!(before.len(), 2);
    for _ in 0..2 {
        world.kill_service();
        world.start();
        assert_eq!(summary(&world), before);
    }
    let second = world.program(&claude, &[]).output().unwrap();
    assert!(code(&second) == 75 && text(&second.stderr).contains("1 agent open"), "{}", text(&second.stderr));
    assert_eq!(code(&world.program(&cli, &["recompile"]).output().unwrap()), 0);
    let editor = before.iter().find(|job| job.1 == "unity").unwrap().0.to_string();
    world.command(&["stop", &editor]).output().unwrap();
    let pid = pid_in(&world.path("unity.pid")).unwrap();
    world.until("the Editor is gone", |_| !is_alive(pid));
    signal(pid_in(&world.path("me.pid")).unwrap(), libc::SIGTERM);
    agent.wait().unwrap();
}

#[test]
fn work_of_an_agent_is_counted_once_after_a_restart() {
    let mut world = World::started("mode = \"queue\"");
    let game = game(&world);
    let unity = world.fake(UNITY, "echo $$ > unity.pid; exec sleep 60");
    let run = format!("{POWERCREW} run --kind unity -- {unity:?} -batchmode -projectPath {game:?}");
    let claude = world.fake("bin/claude", &format!("echo $$ > me.pid; {run} & wait"));
    let mut agent = world.program(&claude, &[]).spawn().unwrap();
    let counted = |world: &World| world.jobs().iter().map(|job| (job.id, job.adopted)).collect::<Vec<_>>();
    world.until("it runs", |world| world.jobs().iter().any(|job| job.used > 0));
    let before = counted(&world);
    world.kill_service();
    world.start();
    for _ in 0..30 {
        assert!([vec![], before.clone()].contains(&counted(&world)), "{:?}", world.jobs());
        sleep(Duration::from_millis(250));
    }
    assert_eq!(counted(&world), before);
    signal(pid_in(&world.path("unity.pid")).unwrap(), libc::SIGTERM);
    let _ = agent.kill();
    let _ = agent.wait();
}

#[test]
fn work_inside_work_stays_together_after_a_restart() {
    let mut world = World::started("mode = \"queue\"");
    let inner = format!("{POWERCREW} run --kind slow -- sh -c 'echo $$ > me.pid; exec sleep 60'");
    let job = world.job(&["--kind", "slow"], &format!("sleep 0.5; {inner}; true"));
    world.until("the inner one runs", |world| pid_in(&world.path("me.pid")).is_some());
    assert_eq!(world.look().unwrap().committed / GB, 2);
    for _ in 0..4 {
        world.kill_service();
        world.start();
        world.until("both are back", |world| world.jobs().len() == 2);
        let parents: Vec<_> = world.jobs().iter().filter_map(|job| job.parent).collect();
        assert_eq!((parents.len(), world.look().unwrap().committed / GB), (1, 2), "{:#?}", world.jobs());
    }
    signal(pid_in(&world.path("me.pid")).unwrap(), libc::SIGTERM);
    assert_eq!(code(&job.end()), 0);
}

#[test]
fn work_that_ignores_the_hang_up_keeps_ignoring_it() {
    let world = World::started("mode = \"queue\"");
    let script = format!("trap '' HUP; exec {POWERCREW} run -- sh -c 'echo $$ > me.pid; exec sleep 60'");
    let mut watcher = world.program(Path::new("/bin/sh"), &["-c", &script]).spawn().unwrap();
    world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some());
    let pid = pid_in(&world.path("me.pid")).unwrap();
    signal(watcher.id() as i32, libc::SIGHUP);
    signal(pid, libc::SIGHUP);
    sleep(Duration::from_millis(500));
    assert!(is_alive(pid) && watcher.try_wait().unwrap().is_none());
    signal(watcher.id() as i32, libc::SIGTERM);
    assert_eq!(watcher.wait().unwrap().code(), Some(143));
}

#[test]
fn the_code_is_kept_when_whoever_started_us_ignores_its_children() {
    let world = World::started("mode = \"queue\"");
    let script = format!("trap '' CHLD; exec {POWERCREW} run -- sh -c 'exit 3'");
    assert_eq!(code(&world.program(Path::new("/bin/sh"), &["-c", &script]).output().unwrap()), 3);
}

#[test]
fn without_the_service_the_command_goes_with_its_group() {
    let world = World::new("mode = \"queue\"");
    let mut command = world.command(&["run", "--kind", "slow", "--", "sh", "-c", "echo $$ > me.pid; exec sleep 60"]);
    let mut child = command.process_group(0).stderr(Stdio::null()).spawn().unwrap();
    world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some());
    let pid = pid_in(&world.path("me.pid")).unwrap();
    signal(-(child.id() as i32), libc::SIGKILL);
    child.wait().unwrap();
    world.until("the command ends too", |_| !is_alive(pid));
}

#[test]
fn one_key_ends_the_whole_loop() {
    let world = World::started("mode = \"queue\"");
    let script = format!("for i in 1 2 3; do {POWERCREW} run -- sh -c 'echo ready; exec sleep 30'; echo next; done");
    let mut terminal = Terminal::new(&world, &format!("bash -c {script:?}"));
    terminal.until("ready");
    terminal.press_ctrl_c();
    let (rest, _) = terminal.end();
    assert!(!rest.contains("next") && !rest.contains("ready"), "{rest}");
}

#[test]
fn a_command_in_a_pipe_can_still_ask_at_the_keyboard() {
    let world = World::started("mode = \"queue\"");
    let script = "read a; echo ready; read b < /dev/tty; echo \"got $a $b\"";
    let line = format!("echo piped | {POWERCREW} run -- sh -c '{script}'");
    let mut terminal = Terminal::new(&world, &line);
    terminal.until("ready");
    terminal.write(b"typed\n");
    let (rest, code) = terminal.end();
    assert!(rest.contains("got piped typed") && code == 0, "{rest}");
}

#[test]
fn a_paused_command_hears_the_keyboard() {
    let world = World::started("mode = \"full\"");
    let _older = world.older_job();
    let mut terminal = Terminal::new(&world, &format!("{POWERCREW} run --kind slow -- sh -c '{}'", counter(600)));
    world.until("it counts", |world| counted(world) > 3);
    world.memory(SHORT);
    let pid = pid_in(&world.path("me.pid")).unwrap();
    world.until("it is paused", |_| is_stopped(pid));
    terminal.press_ctrl_c();
    assert_eq!(terminal.end().1, 130);
}
