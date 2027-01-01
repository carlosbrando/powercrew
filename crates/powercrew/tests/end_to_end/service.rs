//! What the service still knows after it was restarted, which happens with every update, and whom it looks after.

use powercrew_core::proto::Report;

use super::*;

/// A command that asks for a turn of its own, for use inside a script.
fn slow(script: &str) -> String {
    format!("{POWERCREW} run --kind slow -- sh -c '{script}'")
}

fn restart(world: &mut World) {
    world.kill_service();
    world.start();
}

pub fn is_over_in(seconds: u64, mut job: Job) -> Output {
    let start = Instant::now();
    while !job.is_over() {
        assert!(start.elapsed() < Duration::from_secs(seconds), "not over after {seconds} seconds");
        sleep(Duration::from_millis(50));
    }
    job.end()
}

fn is_running(world: &World, label: &str) -> bool {
    world.jobs().iter().any(|job| job.label == label && job.state == Doing::Running)
}

fn waiting(world: &World) -> usize {
    world.jobs().iter().filter(|job| job.state == Doing::Waiting).count()
}

fn lines(world: &World, file: &str) -> Vec<String> {
    fs::read_to_string(world.path(file)).unwrap_or_default().lines().map(str::to_owned).collect()
}

/// The jobs, each with the one it runs inside of.
fn families(world: &World) -> Vec<(u64, Option<u64>)> {
    let mut jobs: Vec<_> = world.jobs().iter().map(|job| (job.id, job.parent)).collect();
    jobs.sort_unstable();
    jobs
}

fn game(world: &World) -> PathBuf {
    let game = world.path("game");
    fs::create_dir_all(game.join("ProjectSettings")).unwrap();
    fs::write(game.join("ProjectSettings/ProjectVersion.txt"), "").unwrap();
    game
}

fn end(pid_file: PathBuf) {
    signal(pid_in(&pid_file).unwrap(), libc::SIGTERM);
}

#[test]
fn a_script_and_the_steps_that_wait_for_it_go_on_after_a_restart() {
    let mut world = World::started("mode = \"queue\"");
    let [first, second, third] = ["sleep 2; echo 1 >> order", "echo 2 >> order", "echo 3 >> order"].map(slow);
    let script = format!(
        "echo $$ > me.pid; {first} & sleep 0.5; {second} & until [ -e back ]; do sleep 0.05; done; {third}; wait"
    );
    let job = world.job(&["--kind", "slow"], &script);
    world.until("the second is in line", |world| waiting(world) == 1);
    restart(&mut world);
    fs::write(world.path("back"), "").unwrap();
    let out = is_over_in(12, job);
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    assert_eq!(lines(&world, "order").len(), 3);
}

#[test]
fn work_that_began_without_the_service_is_one_family_when_it_returns() {
    let mut world = World::new("mode = \"queue\"");
    let job = world.job(&["--kind", "slow"], &format!("sleep 0.5; {}", slow("echo $$ > me.pid; exec sleep 60")));
    world.until("the inner one runs", |world| pid_in(&world.path("me.pid")).is_some());
    // Each looks for the service once per second, and the inner one is the next to look.
    sleep(Duration::from_millis(600));
    world.start();
    world.until("both are known", |world| world.jobs().len() == 2);
    assert_eq!(families(&world), [(1, None), (2, Some(1))]);
    assert_eq!(world.look().unwrap().committed / GB, 2);
    end(world.path("me.pid"));
    job.end();
}

/// Runs this in a script that holds the bench, with the service there all the time, never, or only when the script waits.
/// `CLAUDE` is an agent that needs the bench too, after whoever opened it is gone.
fn check_it_ends(script: &str) {
    for service in ["there", "never", "late"] {
        let mut world = World::new("mode = \"queue\"");
        let claude = world.shim("claude", &format!("echo $$ > claude.pid; sleep 1; {}", slow("echo ran >> ran")));
        if service != "never" {
            world.start();
        }
        if service == "late" {
            world.kill_service();
        }
        let script = script.replace("CLAUDE", &format!("{claude:?} -p x"));
        let job =
            world.job(&["--kind", "slow"], &format!("{script} > name; echo > waits; {POWERCREW} wait $(cat name)"));
        world.until("the script waits", |world| world.path("waits").exists());
        if service == "late" {
            sleep(Duration::from_secs(2));
            world.start();
        }
        let out = is_over_in(30, job);
        assert_eq!((code(&out), lines(&world, "ran").len()), (0, 1), "{service}: {}", text(&out.stderr));
    }
}

#[test]
fn a_script_can_wait_for_a_step_that_it_detached() {
    check_it_ends(&slow("echo ran >> ran").replace(" run ", " run --detach "));
}

#[test]
fn a_script_can_wait_for_an_agent_that_it_detached() {
    check_it_ends(&format!("{POWERCREW} run --detach -- CLAUDE"));
}

#[test]
fn a_script_can_wait_for_what_a_step_left_behind() {
    check_it_ends(&format!("{POWERCREW} run -- sh -c '{POWERCREW} run --detach -- CLAUDE'"));
}

#[test]
fn a_step_that_asks_before_its_script_is_known_belongs_to_it() {
    let mut world = World::new("mode = \"queue\"");
    let script = format!("echo > began; until [ -e go ]; do sleep 0.05; done; {}", slow("echo ran >> ran"));
    let job = world.job(&["--kind", "slow"], &script);
    world.until("the script runs without the service", |world| world.path("began").exists());
    // It looks for the service once per second. Here it does not, until somebody else has the bench.
    signal(job.id(), libc::SIGSTOP);
    world.start();
    let first = world.job(&["--kind", "slow"], "echo > first; until [ -e over ]; do sleep 0.05; done");
    world.until("another has the bench", |world| world.path("first").exists());
    fs::write(world.path("go"), "").unwrap();
    world.until("the step is in line", |world| waiting(world) == 1);
    signal(job.id(), libc::SIGCONT);
    world.until("the script is known", |world| world.jobs().len() == 3 || world.path("ran").exists());
    fs::write(world.path("over"), "").unwrap();
    first.end();
    let out = is_over_in(10, job);
    assert_eq!((code(&out), lines(&world, "ran").len()), (0, 1), "{}", text(&out.stderr));
}

#[test]
fn a_script_that_never_says_that_it_is_there_holds_nobody_back() {
    let mut world = World::new("mode = \"queue\"");
    let script = format!("echo > began; until [ -e go ]; do sleep 0.05; done; {}", slow("echo ran >> ran"));
    let job = world.job(&["--kind", "slow"], &script);
    world.until("the script runs without the service", |world| world.path("began").exists());
    signal(job.id(), libc::SIGSTOP);
    world.start();
    fs::write(world.path("go"), "").unwrap();
    world.until("the step runs", |world| world.path("ran").exists());
    signal(job.id(), libc::SIGCONT);
    assert_eq!(code(&is_over_in(10, job)), 0);
}

#[test]
fn a_place_is_kept_right_after_a_restart_too() {
    let mut world = World::started("mode = \"queue\"");
    let running = world.job(&["--kind", "slow"], "echo > runs; until [ -e over ]; do sleep 0.05; done");
    world.until("one runs", |world| world.path("runs").exists());
    restart(&mut world);
    let first = |wait| world.job(&["--kind", "slow", "--wait", wait], "echo first >> order");
    let out = first("1s").end();
    assert!(code(&out) == 75 && text(&out.stderr).contains("place in line is kept"), "{}", text(&out.stderr));
    let second = world.job(&["--kind", "slow"], "echo second >> order");
    world.until("the second is in line", |world| waiting(world) == 1);
    let first = first("forever");
    world.until("both are in line", |world| waiting(world) == 2);
    fs::write(world.path("over"), "").unwrap();
    assert_eq!([running, first, second].map(|job| code(&is_over_in(10, job))), [0; 3]);
    assert_eq!(lines(&world, "order"), ["first", "second"]);
}

/// Two that cannot run together, and what happens to the service while the first runs.
fn check_one_at_a_time(meanwhile: impl Fn(&mut World)) {
    let mut world = World::started("mode = \"queue\"");
    let first = world.job(&["--kind", "slow"], "echo +1 >> order; sleep 4; echo -1 >> order");
    world.until("the first runs", |world| world.path("order").exists());
    let second = world.job(&["--kind", "slow"], "echo +2 >> order");
    world.until("the second waits", |world| waiting(world) == 1);
    meanwhile(&mut world);
    assert_eq!((code(&first.end()), code(&second.end())), (0, 0));
    assert_eq!(lines(&world, "order"), ["+1", "-1", "+2"], "{}", world.log());
}

fn forget_everything(world: &World) {
    for file in ["powercrew.db", "powercrew.db-wal", "powercrew.db-shm"] {
        let _ = fs::remove_file(world.root.join("h").join(file));
    }
}

#[test]
fn two_restarts_in_a_row_are_as_good_as_one() {
    check_one_at_a_time(|world| {
        restart(world);
        restart(world);
    });
}

#[test]
fn nothing_starts_at_once_when_the_list_of_jobs_was_damaged() {
    check_one_at_a_time(|world| {
        world.kill_service();
        forget_everything(world);
        fs::write(world.root.join("h/powercrew.db"), "not a database ".repeat(500)).unwrap();
        world.start();
        assert!(world.log().contains("starting a new one"), "{}", world.log());
        restart(world);
    });
}

#[test]
fn nothing_starts_at_once_when_the_list_of_jobs_cannot_be_opened() {
    check_one_at_a_time(|world| {
        world.kill_service();
        forget_everything(world);
        fs::create_dir(world.root.join("h/powercrew.db")).unwrap();
        world.start();
        assert!(world.log().contains("nothing is remembered"), "{}", world.log());
    });
}

#[test]
fn whoever_gives_up_right_after_a_restart_does_not_run() {
    let mut world = World::started("mode = \"queue\"");
    let running = world.job(&[], "echo $$ > me.pid; exec sleep 60");
    world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some());
    restart(&mut world);
    let tired = world.job(&["--wait", "1s"], "echo tired >> ran");
    let [interrupted, killed] = ["interrupted", "killed"].map(|who| world.job(&[], &format!("echo {who} >> ran")));
    sleep(Duration::from_secs(1));
    signal(interrupted.id(), libc::SIGINT);
    signal(killed.id(), libc::SIGKILL);
    assert_eq!([tired, interrupted, killed].map(|job| code(&job.end())), [75, 130, 137]);
    let patient = world.job(&[], "echo patient >> ran");
    assert_eq!(code(&patient.end()), 0);
    assert_eq!(lines(&world, "ran"), ["patient"]);
    assert_eq!(world.jobs().len(), 1, "nobody holds a turn that he never used");
    end(world.path("me.pid"));
    running.end();
}

#[test]
fn a_watcher_that_dies_before_it_is_back_is_noticed() {
    let mut world = World::started("mode = \"queue\"");
    let job = world.job(&["--kind", "slow"], "echo $$ > me.pid; exec sleep 60");
    world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some() && is_running(world, "sh"));
    signal(job.id(), libc::SIGSTOP);
    restart(&mut world);
    sleep(Duration::from_millis(500));
    signal(job.id(), libc::SIGKILL);
    let pid = pid_in(&world.path("me.pid")).unwrap();
    world.until("the command ends too", |_| !is_alive(pid));
}

#[test]
fn a_watcher_that_is_killed_while_it_ends_its_command_is_replaced() {
    let world = World::started("mode = \"queue\"");
    let job = world.job(&["--kind", "slow"], "echo $$ > me.pid; trap '' TERM; while :; do sleep 0.2; done");
    world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some() && is_running(world, "sh"));
    assert_eq!(code(&world.command(&["stop", "1"]).output().unwrap()), 0);
    sleep(Duration::from_millis(500));
    signal(job.id(), libc::SIGKILL);
    let pid = pid_in(&world.path("me.pid")).unwrap();
    world.until_for("it ends", Duration::from_secs(10), |world| !is_alive(pid) && world.jobs().is_empty());
}

/// A `unity` whose builds open an Editor of their own, unless one is open. `work` is what the other commands do. It is
/// used in the folder of the game.
fn unity_tool(world: &World, work: &str) -> PathBuf {
    let unity = world.fake(UNITY, "echo $$ > ../unity.pid; exec sleep 60");
    world.shim(
        "unity",
        &format!(
            "case $1 in
            open) {unity:?} -batchmode -projectPath \"$PWD\" >/dev/null 2>&1 & sleep 0.5 ;;
            build) [ -e ../unity.pid ] && {work}; exec {unity:?} -batchmode -projectPath \"$PWD\" ;;
            *) {work} ;;
            esac"
        ),
    )
}

#[test]
fn a_build_that_opened_its_own_editor_still_holds_the_project_after_a_restart() {
    let mut world = World::started("mode = \"queue\"");
    let game = game(&world);
    let cli = unity_tool(&world, "true");
    let build = world.program(&cli, &["build", ".", "--target", "iOS"]).current_dir(&game).spawn().unwrap();
    let build = Job(Some(build));
    world.until("the Editor of the build is open", |_| pid_in(&world.path("unity.pid")).is_some());
    world.until("it is seen", |world| world.jobs().iter().any(|job| job.used > 0));
    for _ in 0..2 {
        restart(&mut world);
        world.until("the build is back", |world| is_running(world, "unity build"));
    }
    assert_eq!(world.jobs()[0].reserve, 8 * GB);
    let test = world.command(&["run", "--", "unity", "test", "."]).current_dir(&game).spawn().unwrap();
    let _test = Job(Some(test));
    world.until("a test of the same project waits for it", |world| {
        let waits = |block: &Block| matches!(block, Block::Resource { jobs, .. } if *jobs == [1]);
        world.jobs().iter().any(|job| job.label == "unity test" && job.block.as_ref().is_some_and(waits))
    });
    end(world.path("unity.pid"));
    build.end();
}

/// How long the warm Editor looks unused.
fn unused(world: &World) -> u64 {
    world.jobs().iter().find(|job| job.state == Doing::Warm).expect("the Editor is there").state_for
}

#[test]
fn a_warm_editor_is_still_in_use_after_a_restart() {
    let mut world = World::started("mode = \"observe\"");
    let game = game(&world);
    let cli = unity_tool(&world, "echo $$ > ../user.pid; exec sleep 60");
    let unity = |world: &World, args: &[&str]| Job(Some(world.program(&cli, args).current_dir(&game).spawn().unwrap()));
    let works = |world: &World| pid_in(&world.path("user.pid")).is_some();
    unity(&world, &["open", ".", "--batchmode"]).end();

    let wait = unity(&world, &["job", "wait", "7"]);
    world.until("a command waits for the Editor", works);
    restart(&mut world);
    sleep(Duration::from_millis(2_500));
    assert!(unused(&world) < 1_500, "the command that waits is forgotten: {}", unused(&world));
    signal(wait.id(), libc::SIGTERM);
    wait.end();
    world.until("nobody uses it any more", |world| unused(world) > 1_500);
    let files = ["powercrew.db", "powercrew.db-wal"].map(|file| fs::read(world.root.join("h").join(file)).unwrap());
    let folder = game.to_str().unwrap().as_bytes();
    assert!(!files.concat().windows(folder.len()).any(|bytes| bytes == folder), "the folder is never written down");

    world.kill_service();
    fs::remove_file(world.path("user.pid")).unwrap();
    let build = unity(&world, &["build", ".", "--target", "iOS"]);
    world.until("a build goes through the Editor", works);
    world.start();
    sleep(Duration::from_millis(2_500));
    assert!(unused(&world) < 1_500, "the build that came back is forgotten: {}", unused(&world));
    signal(build.id(), libc::SIGTERM);
    build.end();
    end(world.path("unity.pid"));
}

#[test]
fn a_run_that_was_seen_in_part_does_not_teach_that_the_work_is_small() {
    let mut world = World::started("mode = \"queue\"");
    let script = "echo > runs; sleep 3";
    let job = world.job(&["--kind", "slow"], script);
    world.until("it runs", |world| world.path("runs").exists());
    restart(&mut world);
    assert_eq!(code(&job.end()), 0);
    let _again = world.job(&["--kind", "slow"], script);
    world.until("it runs again", |world| is_running(world, "sh"));
    assert_eq!(world.jobs()[0].reserve, 2 * GB);
}

#[test]
fn an_agent_and_an_editor_stay_in_the_script_that_opened_them() {
    let mut world = World::started("mode = \"queue\"");
    let claude = world.shim(
        "claude",
        &format!("echo $$ > claude.pid; until [ -e back ]; do sleep 0.1; done; {}", slow("echo ran > ran")),
    );
    let unity = world.fake(UNITY, "echo $$ > unity.pid; exec sleep 60");
    world.shim("unity", &format!("{unity:?} -batchmode -projectPath \"$PWD\" >/dev/null 2>&1 & sleep 0.5"));
    let script = format!("{POWERCREW} run -- unity open . --batchmode; {claude:?} -p x; exit 3");
    let job = world.job(&["--kind", "slow"], &script);
    world.until("the agent and the Editor are open", |world| {
        let jobs = world.jobs();
        jobs.iter().any(|job| job.agent && job.used > 0) && jobs.iter().any(|job| job.state == Doing::Warm)
    });
    let before = families(&world);
    assert_eq!(before, [(1, None), (2, Some(1)), (3, Some(1))]);
    for _ in 0..2 {
        restart(&mut world);
        world.until("the script is back", |world| is_running(world, "sh"));
        assert_eq!(families(&world), before);
    }
    fs::write(world.path("back"), "").unwrap();
    let out = is_over_in(10, job);
    assert!(code(&out) == 3 && world.path("ran").exists(), "{}", text(&out.stderr));
    end(world.path("unity.pid"));
}

#[test]
fn a_detached_agent_is_still_a_job_after_a_restart() {
    let mut world = World::started("mode = \"queue\"");
    let claude = world.shim("claude", "echo $$ > me.pid; exec sleep 60");
    let out = world.run(&["--detach", "--", claude.to_str().unwrap(), "-p", "x"]);
    let name = text(&out.stdout).trim().to_owned();
    world.until("it is open", |world| world.jobs().iter().any(|job| job.agent && job.used > 0));
    for _ in 0..2 {
        restart(&mut world);
        world.until("the agent is back", |world| !world.jobs().is_empty());
        let jobs: Vec<_> = world.jobs().iter().map(|job| (job.id, job.label.clone(), job.name.clone())).collect();
        assert_eq!(jobs, [(1, "claude".to_owned(), Some(name.clone()))]);
    }
    // Until everybody had time to come back, an agent gets no answer and just opens.
    sleep(Duration::from_secs(5));
    let second = world.program(&claude, &[]).output().unwrap();
    assert!(text(&second.stderr).contains("1 agent open"), "{}", text(&second.stderr));
    end(world.path("me.pid"));
    world.until("it is over", |world| world.jobs().is_empty());
    assert_eq!(code(&world.command(&["wait", &name]).output().unwrap()), 143);
}

#[test]
fn what_the_owner_stops_is_not_counted_as_ended_for_memory() {
    let world = World::started("mode = \"queue\"");
    let job = world.job(&["--kind", "slow"], "exec sleep 60");
    world.until("it runs", |world| is_running(world, "sh"));
    assert_eq!(code(&world.command(&["stop", "1"]).output().unwrap()), 0);
    assert_eq!(code(&job.end()), 130);
    let out = world.command(&["watch", "--summary", "--json"]).output().unwrap();
    let report: Report = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((report.kinds[0].runs, report.ended), (1, 0));
}

#[test]
fn an_agent_is_shown_with_what_it_started() {
    let world = World::started("mode = \"observe\"");
    let hold = "head -c 50000000 /dev/zero | tail -c 50000000 | (sleep 30; cat > /dev/null)";
    let claude = world.fake("bin/claude", &format!("echo $$ > me.pid; {hold} & {} & wait", slow(hold)));
    let mut agent = world.program(&claude, &[]).process_group(0).spawn().unwrap();
    let used = |world: &World| {
        let picture = world.look()?;
        Some((picture.outside.first()?.used >> 20, picture.jobs.first()?.used >> 20))
    };
    world.until("both hold it", |world| used(world).is_some_and(|(agent, job)| agent >= 48 && job >= 48));
    let (agent_uses, _) = used(&world).unwrap();
    assert!(agent_uses < 90, "{agent_uses} MB: what a job uses is not counted twice");
    signal(-(agent.id() as i32), libc::SIGKILL);
    agent.wait().unwrap();
}

/// Random numbers that come again with the same seed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % sides
    }
}

/// Scripts that call each other, one file for each.
struct Play<'a> {
    world: &'a World,
    dice: Dice,
    claude: PathBuf,
    written: u32,
    leaves: Vec<String>,
}

impl Play<'_> {
    /// Writes a script and returns the line that runs it. What does not call others uses the bench, if it asked for it.
    fn script(&mut self, depth: u32) -> String {
        self.written += 1;
        let me = self.written;
        let kind = if self.dice.roll(4) == 0 { "plain" } else { "slow" };
        let is_leaf = depth == 0 || self.dice.roll(4) == 0;
        let script = if is_leaf {
            self.leaves.push(me.to_string());
            let work = format!("sleep 0.{}; echo {me} >> ran", 2 + self.dice.roll(4));
            let uses_bench = "job=${POWERCREW_JOB%%.*}; echo \"+ $job\" >> bench";
            if kind == "slow" { format!("{uses_bench}; {work}; echo \"- $job\" >> bench") } else { work }
        } else {
            let calls: Vec<String> = (0..1 + self.dice.roll(3)).map(|_| self.script(depth - 1)).collect();
            calls.join([" &\n", " &\n", "\n"][self.dice.roll(3) as usize]) + "\nwait\n"
        };
        fs::write(self.world.path(&format!("{me}.sh")), script).unwrap();
        if !is_leaf && self.dice.roll(3) == 0 {
            format!("{:?} -p {me}.sh", self.claude)
        } else {
            format!("{POWERCREW} run --kind {kind} -- sh {me}.sh")
        }
    }
}

#[test]
fn scripts_inside_scripts_all_end_whenever_the_service_restarts() {
    let seed = std::env::var("POWERCREW_SEED").ok().and_then(|seed| seed.parse().ok());
    let seed = seed.unwrap_or_else(|| std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos() as u64);
    println!("the same again with POWERCREW_SEED={seed}");
    let mut world = World::new("mode = \"full\"\n[kinds.plain]\nmemory = \"1GB\"\n");
    let settings = fs::read_to_string(world.root.join("h/config.toml")).unwrap();
    fs::write(world.root.join("h/config.toml"), settings.replace("agents = 1", "agents = 99")).unwrap();
    world.start();
    let claude = world.shim("claude", "sh \"$2\"");
    let mut play = Play { world: &world, dice: Dice(seed), claude, written: 0, leaves: Vec::new() };
    let mut jobs: Vec<Job> = Vec::new();
    for _ in 0..5 {
        let line = play.script(2);
        let job = world.program(Path::new("/bin/sh"), &["-c", &line]).stderr(Stdio::piped()).spawn().unwrap();
        jobs.push(Job(Some(job)));
    }
    let Play { mut dice, mut leaves, .. } = play;
    let first_long = dice.roll(2);
    for round in 0..4 {
        // Before and after everybody had the time to come back.
        let pause = if round % 2 == first_long { 5_500 + dice.roll(1_500) } else { 300 + dice.roll(1_200) };
        sleep(Duration::from_millis(pause));
        world.kill_service();
        sleep(Duration::from_millis(dice.roll(300)));
        world.start();
    }
    let start = Instant::now();
    while !jobs.iter_mut().all(Job::is_over) {
        assert!(start.elapsed() < Duration::from_secs(40), "stuck:\n{:#?}\n{}", world.jobs(), world.log());
        sleep(Duration::from_millis(100));
    }
    for job in jobs {
        let out = job.end();
        assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    }
    let mut ran = lines(&world, "ran");
    ran.sort_unstable();
    leaves.sort_unstable();
    assert_eq!(ran, leaves, "each ran once");
    let mut in_use = 0;
    for line in lines(&world, "bench") {
        // With the service away, a step of a script runs at once, as a part of it, and its number is 0.
        assert!(in_use == 0 || line.starts_with('-') || line == "+ 0", "{line} did not wait");
        in_use += if line.starts_with('+') { 1 } else { -1 };
    }
}
