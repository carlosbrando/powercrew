//! What `powercrew run` does with one command: its input and its output, the signals, and how it ends.

use std::fs::File;
use std::time::SystemTime;

use super::service::is_over_in;
use super::*;

fn lines(world: &World, name: &str) -> usize {
    fs::read_to_string(world.path(name)).unwrap_or_default().lines().count()
}

fn change_settings(world: &World, old: &str, new: &str) {
    let file = world.root.join("h/config.toml");
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains(old), "{text}");
    fs::write(file, text.replace(old, new)).unwrap();
}

fn start_detached(mut command: Command) -> String {
    let out = command.output().unwrap();
    let name = text(&out.stdout).trim().to_owned();
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    assert!(name.starts_with("job-"), "{name}");
    name
}

fn wait_for(world: &World, name: &str) -> Output {
    world.command(&["wait", name, "--for", "30s"]).output().unwrap()
}

/// The process that stays with a detached job.
fn watcher_of(home: &Path, name: &str) -> i32 {
    let record = fs::read_to_string(home.join(format!("jobs/{name}.json"))).unwrap();
    let record: serde_json::Value = serde_json::from_str(&record).unwrap();
    record["watcher"]["pid"].as_i64().unwrap() as i32
}

/// Runs a script of bash in a terminal. In a file, because nobody wants to quote it twice.
fn bash(world: &World, script: &str) -> Terminal {
    fs::write(world.path("script.sh"), script).unwrap();
    Terminal::new(world, "bash script.sh")
}

/// Writes half, and the rest only when it is run again.
const HALF_FIRST: &str =
    "echo x >> runs; echo half; [ $(wc -l < runs) -gt 1 ] && { echo whole; exit 0; }; exec sleep 60";

/// Ends the job that is running for memory, and calms down when it is over or in line again.
fn emergency(world: &World) {
    world.until("it runs", |world| lines(world, "runs") == 1 && world.jobs().iter().any(|job| job.used > 0));
    world.memory(VERY_SHORT);
    world.until("it was ended", |world| world.jobs().iter().all(|job| job.state == Doing::Waiting));
    world.memory(CALM);
}

#[test]
fn a_file_has_the_output_of_one_run_and_not_of_two() {
    let world = World::started("mode = \"full\"");
    let mut file = File::create(world.path("rows")).unwrap();
    writeln!(file, "head").unwrap();
    let mut command = world.command(&["run", "--kind", "slow", "--", "sh", "-c", HALF_FIRST]);
    let job = Job(Some(command.stdout(file).stderr(Stdio::piped()).spawn().unwrap()));
    emergency(&world);
    let out = job.end();
    assert_eq!((code(&out), lines(&world, "runs")), (0, 2), "{}", text(&out.stderr));
    assert_eq!(fs::read_to_string(world.path("rows")).unwrap(), "head\nhalf\nwhole\n");
}

#[test]
fn what_others_wrote_before_it_started_stays_in_the_file() {
    let world = World::started("mode = \"full\"");
    let first = world.job(&["--kind", "slow"], "echo > first; until [ -e over ]; do sleep 0.05; done");
    world.until("the first runs", |world| world.path("first").exists());
    let mut file = File::create(world.path("rows")).unwrap();
    let mut command = world.command(&["run", "--kind", "slow", "--", "sh", "-c", HALF_FIRST]);
    command.stdout(file.try_clone().unwrap()).stderr(Stdio::piped());
    let job = Job(Some(command.spawn().unwrap()));
    world.until("it is in line", |world| world.jobs().iter().any(|job| job.state == Doing::Waiting));
    writeln!(file, "of another").unwrap();
    fs::write(world.path("over"), "").unwrap();
    assert_eq!(code(&is_over_in(10, first)), 0);
    emergency(&world);
    let out = is_over_in(20, job);
    assert_eq!((code(&out), lines(&world, "runs")), (0, 2), "{}", text(&out.stderr));
    assert_eq!(fs::read_to_string(world.path("rows")).unwrap(), "of another\nhalf\nwhole\n");
}

#[test]
fn a_file_that_grew_behind_its_back_is_not_cut() {
    let world = World::started("mode = \"full\"");
    let _older = world.older_job();
    let first = world.job(&["--kind", "slow"], "echo > first; until [ -e over ]; do sleep 0.05; done");
    world.until("the first runs", |world| world.path("first").exists());
    let mut command = world.command(&["run", "--kind", "slow", "--", "sh", "-c", HALF_FIRST]);
    command.stdout(File::create(world.path("rows")).unwrap()).stderr(Stdio::piped());
    let job = Job(Some(command.spawn().unwrap()));
    world.until("it is in line", |world| world.jobs().iter().any(|job| job.state == Doing::Waiting));
    // Through a door of its own, so that the place where the job will write stays where it was.
    fs::write(world.path("rows"), "0123456789\n").unwrap();
    fs::write(world.path("over"), "").unwrap();
    assert_eq!(code(&is_over_in(10, first)), 0);
    world.until("it runs", |world| lines(world, "runs") == 1 && world.jobs().iter().all(|job| job.used > 0));
    world.memory(VERY_SHORT);
    let out = is_over_in(20, job);
    assert_eq!((code(&out), lines(&world, "runs")), (75, 1), "{}", text(&out.stderr));
    assert_eq!(fs::read_to_string(world.path("rows")).unwrap(), "half\n56789\n");
}

#[test]
fn what_somebody_else_already_read_is_not_written_again() {
    let world = World::started("mode = \"full\"");
    let mut command = world.command(&["run", "--kind", "slow", "--", "sh", "-c", HALF_FIRST]);
    let job = Job(Some(command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()));
    emergency(&world);
    let out = job.end();
    assert_eq!((code(&out), text(&out.stdout).as_str()), (75, "half\n"), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("run the same command again"), "{}", text(&out.stderr));
}

#[test]
fn input_from_a_socket_is_only_there_once() {
    let world = World::started("mode = \"full\"");
    let (ours, theirs) = UnixStream::pair().unwrap();
    writeln!(&ours, "row").unwrap();
    drop(ours);
    let script = "echo x >> runs; wc -l >> read; exec sleep 60";
    let mut command = world.command(&["run", "--kind", "slow", "--", "sh", "-c", script]);
    let stdin = Stdio::from(std::os::fd::OwnedFd::from(theirs));
    let job = Job(Some(command.stdin(stdin).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap()));
    emergency(&world);
    let out = job.end();
    assert_eq!((code(&out), lines(&world, "read")), (75, 1), "{}", text(&out.stderr));
}

#[test]
fn the_program_of_a_project_is_not_run_twice() {
    let world = World::started("mode = \"full\"");
    world.shim("cargo", "echo x >> runs; exec sleep 60");
    let mut command = world.command(&["run", "--", "cargo", "run"]);
    let job = Job(Some(command.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap()));
    emergency(&world);
    let out = job.end();
    assert_eq!((code(&out), lines(&world, "runs")), (75, 1), "{}", text(&out.stderr));
}

/// A script that starts four heavy commands at once.
fn four_at_once() -> String {
    format!("for i in 1 2 3 4; do {POWERCREW} run --kind slow -- sh -c '{MARKED}' & done; wait")
}

const MARKED: &str = "echo + >> log; sleep 0.5; echo - >> log";

fn most_at_once(world: &World) -> i32 {
    let (mut now, mut highest) = (0, 0);
    for line in fs::read_to_string(world.path("log")).unwrap().lines() {
        now += if line == "+" { 1 } else { -1 };
        highest = highest.max(now);
    }
    highest
}

#[test]
fn work_inside_work_waits_for_a_service_that_comes_back() {
    let mut world = World::started("mode = \"queue\"");
    let job = world.job(&[], &four_at_once());
    world.until("one runs", |world| lines(world, "log") == 1);
    world.kill_service();
    sleep(Duration::from_millis(700));
    world.start();
    let out = job.end();
    assert_eq!((code(&out), lines(&world, "log")), (0, 8), "{}", text(&out.stderr));
    assert_eq!(most_at_once(&world), 1);
}

#[test]
fn work_inside_work_takes_turns_without_the_service() {
    let world = World::new("mode = \"queue\"");
    let out = world.job(&["--kind", "slow"], &four_at_once()).end();
    assert_eq!((code(&out), lines(&world, "log")), (0, 8), "{}", text(&out.stderr));
    assert_eq!(most_at_once(&world), 1);
}

/// Counts how often it was asked to stop, and takes a moment to do it.
const COUNTS_REQUESTS: &str = "trap 'asked=1; echo asked >> log' TERM; echo > ready; \
    while [ -z \"$asked\" ]; do sleep 0.05; done; for i in 1 2 3 4 5; do sleep 0.1; done; exit 3";

#[test]
fn work_inside_work_is_asked_to_stop_once() {
    let world = World::started("mode = \"queue\"");
    fs::write(world.path("prog.sh"), COUNTS_REQUESTS).unwrap();
    let job = world.job(&[], &format!("{POWERCREW} run -- sh prog.sh; exit $?"));
    world.until("it runs", |world| world.path("ready").exists());
    signal(job.id(), libc::SIGTERM);
    job.end();
    world.until("the inner one is over", |world| world.jobs().is_empty());
    assert_eq!(lines(&world, "log"), 1);
}

#[test]
fn steps_of_different_scripts_take_turns_without_the_service() {
    let script = |n| {
        format!("echo > in.{n}; until [ -e go ]; do sleep 0.05; done; {POWERCREW} run --kind slow -- sh -c '{MARKED}'")
    };
    // Scripts that hold nothing: light ones, and those that had their turn before the service left.
    for (kind, has_service) in [("small", false), ("other", true)] {
        let mut world = World::new("mode = \"queue\"\n[kinds.small]\nheavy = false\n");
        if has_service {
            world.start();
        }
        let jobs: Vec<Job> = (0..3).map(|n| world.job(&["--kind", kind], &script(n))).collect();
        world.until("all three run", |world| (0..3).all(|n| world.path(&format!("in.{n}")).exists()));
        if has_service {
            world.kill_service();
        }
        fs::write(world.path("go"), "").unwrap();
        for job in jobs {
            let out = is_over_in(20, job);
            assert_eq!(code(&out), 0, "{}", text(&out.stderr));
        }
        assert_eq!((lines(&world, "log"), most_at_once(&world)), (6, 1), "{kind}");
    }
}

/// Asks a stopped process to end. The system does not say who it was: macOS never does for somebody who is stopped.
#[allow(unused_variables, reason = "what it needs differs between the systems")]
fn ask_without_a_name(pid: i32) {
    #[cfg(target_os = "macos")]
    signal(pid, libc::SIGTERM);
    #[cfg(target_os = "linux")]
    // SAFETY: an all-zero `siginfo_t` is valid, and the process is one that this test started.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        (info.si_signo, info.si_code) = (libc::SIGTERM, libc::SI_QUEUE);
        assert_eq!(libc::syscall(libc::SYS_rt_sigqueueinfo, pid, libc::SIGTERM, &raw const info), 0);
    }
}

#[test]
fn work_inside_work_that_was_paused_hears_at_once_that_it_has_to_stop() {
    let world = World::new("mode = \"queue\"");
    fs::write(world.path("prog.sh"), COUNTS_REQUESTS).unwrap();
    let inner = format!("sh -c 'echo $$ > inner.pid; exec {POWERCREW} run -- sh prog.sh'; exit $?");
    let job = world.job(&[], &inner);
    world.until("it runs", |world| world.path("ready").exists());
    let inner = pid_in(&world.path("inner.pid")).unwrap();
    signal(inner, libc::SIGSTOP);
    world.until("it is stopped", |_| powercrew_host::process(inner).is_some_and(|process| process.stopped));
    ask_without_a_name(inner);
    signal(inner, libc::SIGCONT);
    let since = Instant::now();
    world.until("it heard it", |world| lines(world, "log") == 1);
    assert!(since.elapsed() < Duration::from_secs(1), "after {:?}", since.elapsed());
    assert_eq!((code(&is_over_in(20, job)), lines(&world, "log")), (3, 1));
}

#[test]
fn a_signal_to_the_whole_group_is_heard_once() {
    let world = World::new("mode = \"queue\"");
    fs::write(world.path("prog.sh"), COUNTS_REQUESTS).unwrap();
    let mut command = world.command(&["run", "--", "sh", "prog.sh"]);
    let mut child = command.process_group(0).stderr(Stdio::null()).spawn().unwrap();
    world.until("it runs", |world| world.path("ready").exists());
    signal(-(child.id() as i32), libc::SIGTERM);
    assert_eq!((child.wait().unwrap().code(), lines(&world, "log")), (Some(3), 1));
}

#[test]
fn a_signal_to_the_watcher_alone_arrives_without_the_service_too() {
    let world = World::new("mode = \"queue\"");
    let job = world.job(&[], "echo $$ > me.pid; exec sleep 60");
    world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some());
    signal(job.id(), libc::SIGTERM);
    assert_eq!(code(&job.end()), 143);
}

#[test]
fn the_keyboard_is_heard_once() {
    let world = World::started("mode = \"queue\"");
    let script = "trap 'echo caught >> log' INT; echo ready; while [ ! -e over ]; do sleep 0.1; done; exit 6";
    fs::write(world.path("prog.sh"), script).unwrap();
    let mut terminal = Terminal::new(&world, &format!("{POWERCREW} run -- sh prog.sh"));
    terminal.until("ready");
    terminal.press_ctrl_c();
    sleep(Duration::from_secs(4));
    fs::write(world.path("over"), "").unwrap();
    assert_eq!((terminal.end().1, lines(&world, "log")), (6, 1));
}

#[test]
fn what_is_called_off_in_a_terminal_does_not_come_back() {
    let world = World::started("mode = \"full\"");
    let script = "trap 'echo asked >> log; sleep 5; exit 1' TERM; echo x >> runs; while :; do sleep 0.05; done";
    fs::write(world.path("prog.sh"), script).unwrap();
    let line = format!("echo $$ > watcher.pid; exec {POWERCREW} run --kind slow -- sh prog.sh");
    let terminal = Terminal::new(&world, &line);
    world.until("it runs", |world| lines(world, "runs") == 1 && world.jobs().iter().any(|job| job.used > 0));
    signal(pid_in(&world.path("watcher.pid")).unwrap(), libc::SIGTERM);
    world.memory(VERY_SHORT);
    world.until("it is over or in line again", |world| world.jobs().iter().all(|job| job.state == Doing::Waiting));
    world.memory(CALM);
    assert!([1, 143].contains(&terminal.end().1));
    assert_eq!((lines(&world, "runs"), lines(&world, "log")), (1, 1));
}

#[test]
fn a_program_in_a_terminal_can_interrupt_the_command() {
    let world = World::started("mode = \"queue\"");
    let script = "trap 'exit 6' INT; echo $$ > me.pid; for i in $(seq 80); do sleep 0.1; done; exit 9";
    fs::write(world.path("prog.sh"), script).unwrap();
    // With `set -m`, what runs in the background does not ignore the signal.
    let script = format!(
        "set -m; {POWERCREW} run -- sh prog.sh & while [ ! -s me.pid ]; do sleep 0.1; done; \
         kill -INT $!; wait $!; echo code=$?"
    );
    let (screen, _) = bash(&world, &script).end();
    assert!(screen.contains("code=6"), "{screen}");
}

#[test]
fn a_stuck_service_delays_neither_the_end_nor_a_signal() {
    let mut world = World::new("mode = \"queue\"\n[kinds.small]\nheavy = false\n");
    change_settings(&world, "service = \"6s\"", "service = \"0s\"");
    world.start();
    signal(world.service.as_ref().unwrap().id() as i32, libc::SIGSTOP);
    let in_line = world.job(&["--kind", "slow"], "true");
    let asked = world.job(&["--kind", "small"], "echo $$ > me.pid; exec sleep 60");
    let script = |n| format!("sleep 1.5; echo > end.{n}");
    let mut jobs: Vec<_> = (0..8).map(|n| Some(world.job(&["--kind", "small"], &script(n)))).collect();

    sleep(Duration::from_millis(500));
    let since = Instant::now();
    signal(in_line.id(), libc::SIGTERM);
    assert_eq!(code(&in_line.end()), 143);
    assert!(since.elapsed() < Duration::from_secs(1), "left the line after {:?}", since.elapsed());

    while jobs.iter().any(Option::is_some) {
        for (n, job) in jobs.iter_mut().enumerate() {
            if job.as_mut().is_some_and(Job::is_over) {
                let ended = fs::metadata(world.path(&format!("end.{n}"))).unwrap().modified().unwrap();
                let late = SystemTime::now().duration_since(ended).unwrap();
                assert!(late < Duration::from_secs(1), "noticed after {late:?}");
                *job = None;
            }
        }
        sleep(Duration::from_millis(20));
    }
    let since = Instant::now();
    signal(asked.id(), libc::SIGTERM);
    assert_eq!(code(&asked.end()), 143);
    assert!(since.elapsed() < Duration::from_secs(4), "stopped after {:?}", since.elapsed());
}

#[test]
fn a_ctrl_c_that_was_survived_does_not_hide_why_it_ended_later() {
    let world = World::started("mode = \"queue\"");
    fs::write(world.path("prog.sh"), "trap 'echo caught' INT; echo ready; while :; do sleep 0.1; done").unwrap();
    let mut terminal = bash(&world, &format!("{POWERCREW} run -- sh prog.sh; echo code=$?"));
    terminal.until("ready");
    terminal.press_ctrl_c();
    terminal.until("caught");
    sleep(Duration::from_millis(5_500));
    let id = world.jobs()[0].id.to_string();
    assert_eq!(code(&world.command(&["stop", &id]).output().unwrap()), 0);
    let (rest, _) = terminal.end();
    assert!(rest.contains("ended with `powercrew stop`") && rest.contains("code=130"), "{rest}");
}

#[test]
fn a_detached_job_that_nobody_counts_hears_that_it_has_to_stop() {
    let world = World::new("mode = \"off\"");
    let too_long = world.root.join("h").join("x".repeat(100));
    for home in [world.root.join("h"), too_long] {
        let _ = fs::remove_file(world.path("me.pid"));
        let mut command = world.command(&["run", "--detach", "--", "sh", "-c", "echo $$ > me.pid; exec sleep 60"]);
        command.env("POWERCREW_HOME", &home);
        let name = start_detached(command);
        world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some());
        signal(watcher_of(&home, &name), libc::SIGTERM);
        let mut wait = world.command(&["wait", &name, "--for", "10s"]);
        assert_eq!(code(&wait.env("POWERCREW_HOME", &home).output().unwrap()), 143);
        assert!(!is_alive(pid_in(&world.path("me.pid")).unwrap()));
    }
}

#[test]
fn a_detached_agent_can_be_stopped_by_its_name() {
    let mut world = World::started("mode = \"queue\"");
    let claude = world.shim("claude", "echo $$ > me.pid; exec sleep 60");
    let name = start_detached(world.command(&["run", "--detach", "--", claude.to_str().unwrap(), "-p", "x"]));
    let is_open =
        |world: &World| world.jobs().iter().any(|job| job.agent && job.name.as_ref() == Some(&name) && job.used > 0);
    world.until("the agent is open", is_open);
    world.kill_service();
    world.start();
    world.until("it is still known", is_open);
    let out = world.command(&["stop", &name]).output().unwrap();
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    assert_eq!(code(&wait_for(&world, &name)), 130);
    assert!(!is_alive(pid_in(&world.path("me.pid")).unwrap()));
}

#[test]
fn a_detached_agent_does_not_go_on_without_whoever_writes_its_result() {
    let world = World::started("mode = \"queue\"");
    let claude = world.shim("claude", "echo $$ > me.pid; exec sleep 60");
    let name = start_detached(world.command(&["run", "--detach", "--", claude.to_str().unwrap(), "-p", "x"]));
    world.until("the agent is open", |world| world.jobs().iter().any(|job| job.agent && job.used > 0));
    signal(watcher_of(&world.root.join("h"), &name), libc::SIGKILL);
    assert_eq!(code(&wait_for(&world, &name)), 1);
    let pid = pid_in(&world.path("me.pid")).unwrap();
    world.until("the agent ends too", |_| !is_alive(pid));
}

#[test]
fn an_agent_that_somebody_has_open_is_theirs_to_close() {
    let world = World::started("mode = \"queue\"");
    let claude = world.shim("claude", "echo $$ > me.pid; exec sleep 60");
    let agent = Job(Some(world.program(&claude, &[]).spawn().unwrap()));
    world.until("the agent is open", |world| world.jobs().iter().any(|job| job.agent && job.used > 0));
    let id = world.jobs()[0].id.to_string();
    let out = world.command(&["stop", &id]).output().unwrap();
    assert!(code(&out) == 1 && text(&out.stderr).contains("close it where it is open"), "{}", text(&out.stderr));
    assert!(is_alive(pid_in(&world.path("me.pid")).unwrap()));
    drop(agent);
}

#[test]
fn whoever_does_not_want_to_wait_still_runs_when_there_is_room() {
    let mut world = World::new("mode = \"queue\"");
    change_settings(&world, "[waits]", "[waits]\nagent = \"0s\"");
    world.start();
    assert_eq!(code(&world.run(&["--wait", "0s", "--", "true"])), 0);
    assert_eq!(code(&world.command(&["run", "--", "true"]).env("AI_AGENT", "1").output().unwrap()), 0);
    let _first = world.job(&["--kind", "slow"], "echo $$ > me.pid; exec sleep 60");
    world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some());
    let since = Instant::now();
    assert_eq!(code(&world.run(&["--kind", "slow", "--wait", "0s", "--", "true"])), 75);
    assert!(since.elapsed() < Duration::from_secs(2), "after {:?}", since.elapsed());
}

#[test]
fn a_detached_job_of_last_week_is_still_known() {
    let world = World::started("mode = \"queue\"");
    let script = "echo $$ > me.pid; while [ ! -e over ]; do sleep 0.1; done; echo result";
    let name = start_detached(world.command(&["run", "--detach", "--", "sh", "-c", script]));
    let early = world.command(&["wait", &name, "--for", "1ms"]).output().unwrap();
    assert!(code(&early) == 75 && text(&early.stderr).contains("not over yet"), "{}", text(&early.stderr));
    let jobs = world.root.join("h/jobs");
    let last_week = SystemTime::now() - Duration::from_secs(8 * 24 * 3600);
    for file in fs::read_dir(&jobs).unwrap() {
        File::options().write(true).open(file.unwrap().path()).unwrap().set_modified(last_week).unwrap();
    }
    fs::write(jobs.join("job-1-1.log"), "").unwrap();
    start_detached(world.command(&["run", "--detach", "--", "true"]));
    fs::write(world.path("over"), "").unwrap();
    let out = wait_for(&world, &name);
    assert_eq!((code(&out), text(&out.stdout).as_str()), (0, "result\n"), "{}", text(&out.stderr));
    // Only its output is left, so nobody will ever write how it ended.
    let out = wait_for(&world, "job-1-1");
    assert!(code(&out) == 1 && text(&out.stderr).contains("cut short"), "{}", text(&out.stderr));
}

#[test]
fn signals_that_do_not_ask_to_stop_reach_the_command() {
    let world = World::started("mode = \"queue\"");
    let script = "for name in QUIT USR1 USR2; do trap \"echo $name >> log\" $name; done; echo > ready; \
                  while [ ! -e over ]; do sleep 0.1; done; exit 3";
    let job = world.job(&[], script);
    world.until("it runs", |world| world.path("ready").exists());
    for (before, number) in [libc::SIGQUIT, libc::SIGUSR1, libc::SIGUSR2].into_iter().enumerate() {
        signal(job.id(), number);
        world.until("it is heard", |world| lines(world, "log") > before);
    }
    fs::write(world.path("over"), "").unwrap();
    assert_eq!(code(&job.end()), 3);
    assert_eq!(fs::read_to_string(world.path("log")).unwrap(), "QUIT\nUSR1\nUSR2\n");
}

#[test]
fn ctrl_backslash_does_not_end_what_survives_it() {
    let world = World::started("mode = \"queue\"");
    let script = "trap 'echo dump >> log' QUIT; echo ready; while [ ! -e over ]; do sleep 0.1; done; exit 3";
    fs::write(world.path("prog.sh"), script).unwrap();
    let mut terminal = Terminal::new(&world, &format!("{POWERCREW} run -- sh prog.sh"));
    terminal.until("ready");
    terminal.write(&[28]);
    sleep(Duration::from_secs(3));
    fs::write(world.path("over"), "").unwrap();
    assert_eq!((terminal.end().1, lines(&world, "log")), (3, 1));
}

/// What a shell does for `command < /dev/null &`, `fg`, Ctrl-Z and `fg` again. Every shell has its own way with jobs in a
/// script, and this one is the same everywhere.
const FRONT_AND_BACK: &str = r#"
use POSIX qw(setpgid tcsetpgrp getpgrp WNOHANG WUNTRACED);
$| = 1;
$SIG{TTOU} = "IGNORE";
my $command = fork;
if (!$command) {
    setpgid(0, 0);
    open STDIN, "<", "/dev/null";
    $SIG{TTOU} = "DEFAULT";
    exec @ARGV;
}
setpgid($command, $command);
select undef, undef, undef, 0.1 until -s "me.pid";
tcsetpgrp(2, $command);
print "front\n";
waitpid $command, WUNTRACED;
tcsetpgrp(2, getpgrp);
print waitpid($command, WNOHANG) == 0 ? "stopped\n" : "over\n";
select undef, undef, undef, 0.1 until -e "back";
tcsetpgrp(2, $command);
kill "CONT", -$command;
waitpid $command, 0;
"#;

#[test]
fn ctrl_z_stops_what_was_brought_to_the_front() {
    let world = World::started("mode = \"queue\"");
    fs::write(world.path("prog.sh"), counter(600)).unwrap();
    fs::write(world.path("shell.pl"), FRONT_AND_BACK).unwrap();
    let mut terminal = Terminal::new(&world, &format!("perl shell.pl {POWERCREW} run -- sh prog.sh"));
    terminal.until("front");
    terminal.write(&[26]);
    terminal.until("stopped");
    let pid = pid_in(&world.path("me.pid")).unwrap();
    let stopped = is_stopped(pid);
    fs::write(world.path("back"), "").unwrap();
    world.until("it goes on", |_| !is_stopped(pid));
    sleep(Duration::from_millis(500));
    terminal.press_ctrl_c();
    terminal.end();
    assert!(stopped && !is_alive(pid));
}

#[test]
fn a_quiet_detached_job_has_only_its_own_output() {
    let world = World::started("mode = \"queue\"");
    let first = world.job(&["--kind", "slow"], "while [ ! -e over ]; do sleep 0.1; done");
    world.until("it runs", |world| world.jobs().iter().any(|job| job.state == Doing::Running));
    let args = ["run", "--quiet", "--detach", "--kind", "slow", "--", "echo", "done"];
    let name = start_detached(world.command(&args));
    world.until("it waits", |world| world.jobs().iter().any(|job| job.state == Doing::Waiting));
    fs::write(world.path("over"), "").unwrap();
    assert_eq!(code(&first.end()), 0);
    assert_eq!(text(&wait_for(&world, &name).stdout), "done\n");
}

#[test]
fn any_program_can_be_an_agent_when_it_is_said() {
    let world = World::started("mode = \"queue\"");
    fs::create_dir(world.root.join("h/jobs")).unwrap();
    let record = |name: &str, script: &str| {
        let args = ["run", "--record", name, "--kind", "agent", "--", "sh", "-c", script];
        world.command(&args).stderr(Stdio::piped()).spawn().unwrap()
    };
    let first = record("job-1", "while [ ! -e over ]; do sleep 0.05; done; exit 3");
    world.until("it runs as an agent", |world| world.jobs().iter().any(|job| job.agent && job.label == "sh"));
    let second = record("job-2", "true").wait_with_output().unwrap();
    assert_eq!(code(&second), 75, "one agent is open and no more may be: {}", text(&second.stderr));
    fs::write(world.path("over"), "").unwrap();
    assert_eq!(code(&first.wait_with_output().unwrap()), 3);
}

#[test]
fn a_script_that_says_so_works_in_the_open_editor() {
    let (world, _) = with_warm_editor("");
    let run = |more: &[&str]| {
        let args = [&["--kind", "unity", "--wait", "500ms"], more, &["--", "sh", "-c", "echo ran"]].concat();
        let out = world.run(&args);
        (code(&out), text(&out.stdout))
    };
    assert_eq!(run(&[]).0, 75, "another one would need the project for itself");
    assert_eq!(run(&["--joins"]), (0, "ran\n".to_owned()));
    signal(pid_in(&world.path("unity.pid")).unwrap(), libc::SIGTERM);
}
