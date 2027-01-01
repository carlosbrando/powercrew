//! The real program with real processes. Only the memory of the computer is made up.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::symlink;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use powercrew_core::governor::{Block, Mode};
use powercrew_core::pressure::Color;
use powercrew_core::proto::{Doing, Enter, JobView, PROTOCOL, Picture, ToClient, ToService};
use powercrew_core::units::GB;

#[path = "end_to_end/connect.rs"]
mod connect;
#[cfg(feature = "crew")]
#[path = "end_to_end/crew.rs"]
mod crew;
#[path = "end_to_end/people.rs"]
mod people;
#[path = "end_to_end/run.rs"]
mod run;
#[path = "end_to_end/service.rs"]
mod service;
#[path = "end_to_end/ship.rs"]
mod ship;
#[path = "end_to_end/trouble.rs"]
mod trouble;

const POWERCREW: &str = env!("CARGO_BIN_EXE_powercrew");
const CALM: &str = "36GB 8GB 80 0";
const SHORT: &str = "36GB 30GB 38 0";
const VERY_SHORT: &str = "36GB 34GB 20 0";

/// A computer of its own for each test.
struct World {
    place: tempfile::TempDir,
    root: PathBuf,
    service: Option<Child>,
}

impl World {
    /// `bench` exists once, and `slow` needs it.
    fn new(settings: &str) -> World {
        // Socket paths are short, and the temporary folder of macOS is not.
        let place = tempfile::Builder::new().prefix("pc").tempdir_in("/tmp").unwrap();
        let root = fs::canonicalize(place.path()).unwrap();
        fs::create_dir_all(root.join("h")).unwrap();
        // The folder of the project ends here, whatever another program puts in `/tmp` in the meantime.
        fs::create_dir_all(root.join("work/.git")).unwrap();
        let settings = format!(
            "{settings}\n[limits]\ndisk_floor = \"1MB\"\nagents = 1\n[waits]\nservice = \"6s\"\n\
             [kinds.slow]\nmemory = \"2GB\"\nneeds = [\"bench\"]\nrepeatable = true\n"
        );
        fs::write(root.join("h/config.toml"), settings).unwrap();
        let world = World { place, root, service: None };
        world.memory(CALM);
        world
    }

    fn started(settings: &str) -> World {
        let mut world = World::new(settings);
        world.start();
        world
    }

    fn memory(&self, text: &str) {
        fs::write(self.root.join("new"), text).unwrap();
        fs::rename(self.root.join("new"), self.root.join("memory")).unwrap();
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join("work").join(name)
    }

    fn command(&self, args: &[&str]) -> Command {
        self.program(Path::new(POWERCREW), args)
    }

    fn program(&self, program: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command.args(args).current_dir(self.root.join("work")).stdin(Stdio::null());
        for name in ["CLAUDECODE", "AI_AGENT", "CODEX_SANDBOX", "CODEX_THREAD_ID", "POWERCREW_JOB"] {
            command.env_remove(name);
        }
        command.env("POWERCREW_HOME", self.root.join("h")).env("POWERCREW_LANG", "en");
        command.env("POWERCREW_PRETEND", self.root.join("memory"));
        // The stand-ins are what these tests mean by `claude` or `dotnet`, also on a computer that has the real ones.
        let path = std::env::var("PATH").unwrap_or_default();
        command.env("PATH", format!("{}:{path}", self.root.join("bin").display()));
        command
    }

    fn start(&mut self) {
        let log = fs::OpenOptions::new().create(true).append(true).open(self.root.join("h/service.log")).unwrap();
        let mut command = self.command(&["service", "run"]);
        self.service = Some(command.stdout(Stdio::null()).stderr(log).spawn().unwrap());
        self.until("the service answers", |world| world.look().is_some());
    }

    fn kill_service(&mut self) {
        let mut service = self.service.take().unwrap();
        service.kill().unwrap();
        service.wait().unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(&[&["run"], args].concat()).output().unwrap()
    }

    /// Starts `run` with a shell script and does not wait for it. What it prints is thrown away: with somebody who reads
    /// it at the other end, it could not be run again.
    fn job(&self, options: &[&str], script: &str) -> Job {
        let mut command = self.command(&[&["run"], options, &["--", "sh", "-c", script]].concat());
        Job(Some(command.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap()))
    }

    /// Work that came first, so that it is not the one to be paused.
    fn older_job(&self) -> Job {
        let job = self.job(&["--priority", "delivery"], "echo $$ > older.pid; exec sleep 90");
        self.until("the older job runs", |world| world.path("older.pid").exists());
        job
    }

    fn look(&self) -> Option<Picture> {
        let out = self.command(&["ps", "--json"]).output().unwrap();
        out.status.success().then(|| serde_json::from_slice(&out.stdout).unwrap())
    }

    fn jobs(&self) -> Vec<JobView> {
        self.look().map(|picture| picture.jobs).unwrap_or_default()
    }

    fn until(&self, what: &str, check: impl Fn(&World) -> bool) {
        self.until_for(what, Duration::from_secs(20), check);
    }

    #[track_caller]
    fn until_for(&self, what: &str, patience: Duration, check: impl Fn(&World) -> bool) {
        let start = Instant::now();
        while !check(self) {
            if start.elapsed() > patience {
                panic!("never happened: {what}\n{:#?}\n{}", self.jobs(), self.log());
            }
            sleep(Duration::from_millis(50));
        }
    }

    fn log(&self) -> String {
        fs::read_to_string(self.root.join("h/service.log")).unwrap_or_default()
    }

    /// Installs a stand-in for a program that runs this script.
    fn fake(&self, path: &str, script: &str) -> PathBuf {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(stand_in(), &path).unwrap();
        fs::write(path.with_extension("sh"), script).unwrap();
        path
    }

    /// Puts a shim in front of a stand-in, the way `connect` does.
    fn shim(&self, name: &str, script: &str) -> PathBuf {
        let real = self.fake(&format!("bin/{name}"), script);
        fs::create_dir_all(self.root.join("h/shims")).unwrap();
        let shim = self.root.join("h/shims").join(name);
        symlink(POWERCREW, &shim).unwrap();
        let programs = self.root.join("h/programs.toml");
        let text = fs::read_to_string(&programs).unwrap_or_default();
        fs::write(programs, format!("{text}{name} = {real:?}\n")).unwrap();
        shim
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if let Some(mut service) = self.service.take() {
            let _ = service.kill();
            let _ = service.wait();
        }
        // Nothing of a failed test stays behind.
        for file in fs::read_dir(self.root.join("work")).into_iter().flatten().flatten() {
            if file.file_name().to_string_lossy().ends_with(".pid")
                && let Ok(pid) = fs::read_to_string(file.path()).unwrap_or_default().trim().parse::<i32>()
            {
                // SAFETY: a plain signal to a process that this test started.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
        let _ = self.place.path();
    }
}

/// The program that takes the place of the others, compiled once.
fn stand_in() -> &'static Path {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fake-{}", std::process::id()));
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake.rs");
        let built = Command::new("rustc").args(["--edition=2024", "-o"]).arg(&path).arg(source).status().unwrap();
        assert!(built.success());
        path
    })
}

struct Job(Option<Child>);

impl Job {
    fn id(&self) -> i32 {
        self.0.as_ref().unwrap().id() as i32
    }

    fn is_over(&mut self) -> bool {
        self.0.as_mut().unwrap().try_wait().unwrap().is_some()
    }

    fn end(mut self) -> Output {
        self.0.take().unwrap().wait_with_output().unwrap()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn code(output: &Output) -> i32 {
    // Without a watcher in between, a signal arrives as itself.
    output.status.code().or(output.status.signal().map(|number| 128 + number)).unwrap()
}

fn signal(pid: i32, number: i32) {
    // SAFETY: a plain signal to a process that this test started.
    assert_eq!(unsafe { libc::kill(pid, number) }, 0);
}

fn pid_in(path: &Path) -> Option<i32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn is_alive(pid: i32) -> bool {
    powercrew_host::process(pid).is_some_and(|process| !process.zombie)
}

/// A shell that is stopped while it starts a program waits for it, and only the program shows that it is stopped.
fn is_stopped(pid: i32) -> bool {
    powercrew_host::Tree::read().unwrap().family(pid).iter().any(|process| process.stopped)
}

/// Counts slowly to `count` in a file, so that a pause can be seen.
fn counter(count: u32) -> String {
    format!("echo $$ > me.pid; i=0; while [ $i -lt {count} ]; do i=$((i+1)); echo $i >> count; sleep 0.1; done")
}

fn counted(world: &World) -> usize {
    fs::read_to_string(world.path("count")).unwrap_or_default().lines().count()
}

fn check_exit_codes(world: &World) {
    let out = world.run(&["--", "sh", "-c", "echo out; echo err >&2; exit 3"]);
    assert_eq!((code(&out), text(&out.stdout).as_str()), (3, "out\n"));
    assert!(text(&out.stderr).ends_with("err\n"));
    assert_eq!(code(&world.run(&["--", "true"])), 0);
    assert_eq!(code(&world.run(&["--", "there-is-no-such-program"])), 127);
    assert_eq!(code(&world.run(&["--", "/etc/passwd"])), 126);
    assert_eq!(code(&world.run(&["--", "sh", "-c", "kill -9 $$"])), 137);

    let mut child = world.command(&["run", "--", "cat"]);
    let mut child = child.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"through\n").unwrap();
    let mut read = String::new();
    child.stdout.take().unwrap().read_to_string(&mut read).unwrap();
    assert_eq!((read.as_str(), child.wait().unwrap().code()), ("through\n", Some(0)));
}

#[test]
fn a_command_behaves_the_same_with_and_without_the_service() {
    let mut world = World::new("mode = \"full\"");
    check_exit_codes(&world);
    world.start();
    check_exit_codes(&world);
    for mode in ["observe", "off"] {
        assert_eq!(code(&world.command(&["mode", mode]).output().unwrap()), 0);
        check_exit_codes(&world);
    }
    assert!(fs::read_to_string(world.root.join("h/config.toml")).unwrap().contains("mode = \"off\""));
}

#[test]
fn the_second_waits_for_what_the_first_holds() {
    let world = World::started("mode = \"queue\"");
    let first = world.job(&["--kind", "slow"], "echo 1 >> order; sleep 1.5; echo 1 >> order");
    world.until("the first runs", |world| world.path("order").exists());
    let second = world.job(&["--kind", "slow"], "echo 2 >> order");
    world.until("the second waits", |world| world.jobs().iter().any(|job| job.state == Doing::Waiting));
    let why = text(&world.command(&["why"]).output().unwrap().stdout);
    assert!(why.contains("`bench` is in use by job 1"), "{why}");
    let (first, second) = (first.end(), second.end());
    assert_eq!((code(&first), code(&second)), (0, 0));
    assert_eq!(fs::read_to_string(world.path("order")).unwrap(), "1\n1\n2\n");
    assert!(text(&second.stderr).contains("in use by job 1"));
}

#[test]
fn observing_holds_nothing_and_writes_it_down() {
    let world = World::started("mode = \"observe\"");
    let first = world.job(&["--kind", "slow"], "echo > a; while [ ! -e b ]; do sleep 0.05; done");
    let second = world.job(&["--kind", "slow"], "echo > b; while [ ! -e a ]; do sleep 0.05; done");
    assert_eq!((code(&first.end()), code(&second.end())), (0, 0));
    let out = world.command(&["watch", "--summary", "--json"]).output().unwrap();
    let report: powercrew_core::proto::Report = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((report.held.len(), report.held[0].why.as_str(), report.held[0].observed), (1, "resource", true));
    assert_eq!((report.kinds[0].kind.as_str(), report.kinds[0].runs), ("slow", 2));
}

#[test]
fn work_inside_work_uses_the_same_turn() {
    let world = World::started("mode = \"full\"");
    let inner = format!("{POWERCREW} run --kind slow -- sh -c '{POWERCREW} run --kind slow -- echo deep'");
    let out = world.run(&["--kind", "slow", "--", "sh", "-c", &inner]);
    assert_eq!((code(&out), text(&out.stdout).as_str()), (0, "deep\n"), "{}", text(&out.stderr));
}

#[test]
fn a_script_that_starts_everything_at_once_gets_one_turn_after_another() {
    let world = World::started("mode = \"full\"");
    let child = format!("{POWERCREW} run --kind slow -- sh -c 'echo + >> log; sleep 0.3; echo - >> log'");
    let out = world.job(&[], &format!("for i in 1 2 3 4; do {child} & done; wait")).end();
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    assert_eq!(fs::read_to_string(world.path("log")).unwrap(), "+\n-\n".repeat(4));
}

#[test]
fn giving_up_runs_nothing_and_keeps_the_place() {
    let world = World::started("mode = \"queue\"");
    let _first = world.job(&["--kind", "slow"], "echo $$ > me.pid; exec sleep 30");
    world.until("it runs", |world| world.path("me.pid").exists());
    let tired = world.job(&["--kind", "slow", "--wait", "500ms"], "echo > ran").end();
    assert_eq!(code(&tired), 75);
    assert!(text(&tired.stderr).contains("nothing ran"));
    assert!(!world.path("ran").exists());

    let place = world.jobs().iter().map(|job| job.id).max();
    let other = world.job(&["--kind", "slow"], "echo other >> order");
    world.until("the other waits", |world| world.jobs().iter().map(|job| job.id).max() > place);
    // The same command comes back and is ahead of who came in the meantime.
    let back = world.job(&["--kind", "slow", "--wait", "forever"], "echo > ran; cat order > seen; true");
    let again = world.job(&["--kind", "slow", "--wait", "500ms"], "echo > ran");
    assert_eq!(code(&again.end()), 75);
    signal(pid_in(&world.path("me.pid")).unwrap(), libc::SIGTERM);
    assert_eq!((code(&other.end()), code(&back.end())), (0, 0));
}

#[test]
fn what_never_fits_is_refused_at_once() {
    let world = World::started("mode = \"queue\"");
    let start = Instant::now();
    let out = world.run(&["--memory", "90GB", "--", "touch", "ran"]);
    assert_eq!(code(&out), 69);
    assert!(text(&out.stderr).contains("does not fit on this computer"));
    assert!(start.elapsed() < Duration::from_secs(3) && !world.path("ran").exists());
}

#[test]
fn short_memory_pauses_the_work_and_it_goes_on_later() {
    let world = World::started("mode = \"full\"");
    let _older = world.older_job();
    let job = world.job(&["--kind", "slow"], &counter(60));
    world.until("it counts", |world| counted(world) > 3);
    let pid = pid_in(&world.path("me.pid")).unwrap();
    world.memory(SHORT);
    world.until("it is paused", |_| is_stopped(pid));
    let paused_at = counted(&world);
    sleep(Duration::from_millis(500));
    assert_eq!(counted(&world), paused_at);
    assert!(world.jobs().iter().any(|job| job.state == Doing::Paused));
    world.memory(CALM);
    let out = job.end();
    assert_eq!((code(&out), counted(&world)), (0, 60), "{}", text(&out.stderr));
}

#[test]
fn off_lets_everything_go_at_once() {
    let world = World::started("mode = \"full\"");
    let _older = world.older_job();
    let job = world.job(&["--kind", "slow"], &counter(40));
    world.until("it counts", |world| counted(world) > 3);
    world.memory(SHORT);
    let pid = pid_in(&world.path("me.pid")).unwrap();
    world.until("it is paused", |_| is_stopped(pid));
    let waiting = world.job(&["--kind", "slow"], "echo > waited");
    world.until("another waits", |world| world.jobs().iter().any(|job| job.state == Doing::Waiting));
    assert_eq!(code(&world.command(&["off"]).output().unwrap()), 0);
    world.until("both go on", |world| !is_stopped(pid) && world.path("waited").exists());
    assert_eq!((code(&job.end()), code(&waiting.end())), (0, 0));
}

#[test]
fn off_works_whatever_the_settings_file_looks_like() {
    let world = World::started("mode = \"full\"");
    let _older = world.older_job();
    let job = world.job(&["--kind", "slow"], &counter(40));
    world.until("it counts", |world| counted(world) > 3);
    world.memory(SHORT);
    let pid = pid_in(&world.path("me.pid")).unwrap();
    world.until("it is paused", |_| is_stopped(pid));
    let file = world.root.join("h/config.toml");
    fs::write(&file, "mode = \"secret").unwrap();
    let out = world.command(&["off"]).output().unwrap();
    let said = text(&out.stderr);
    assert_eq!(code(&out), 1, "{said}");
    assert!(said.contains("the mode is `off` now. Only the settings file could not be changed"), "{said}");
    assert!(said.contains("config.toml has a mistake in line 1: ") && !said.contains("secret"), "{said}");
    world.until("it goes on", |_| !is_stopped(pid));
    assert_eq!(world.look().unwrap().mode, Mode::Off);
    assert!(said.contains("write `mode = \"off\"` in it too"), "the file counts again once it is corrected: {said}");
    assert_eq!(fs::read_to_string(file).unwrap(), "mode = \"secret", "it is for the owner to correct");
    assert_eq!(code(&job.end()), 0);
}

#[test]
fn an_emergency_ends_the_work_and_runs_it_again() {
    let world = World::started("mode = \"full\"\n[kinds.once]\nmemory = \"1GB\"\nrepeatable = false\n");
    // The grandchild leaves the group and the session, and still ends with the job.
    let script = "echo x >> runs; [ $(wc -l < runs) -gt 1 ] && exit 0; \
                  setsid sleep 60 2>/dev/null & echo $! > child.pid; wait; sleep 60";
    let job = world.job(&["--kind", "slow"], script);
    let once = world.job(&["--kind", "once"], "echo > once; sleep 60");
    world.until("both run", |world| world.path("child.pid").exists() && world.path("once").exists());
    let members = |world: &World| world.jobs().iter().map(|job| job.used).min();
    world.until("they were seen", |world| members(world) > Some(0));
    world.memory(VERY_SHORT);
    let first_out = once.end();
    assert_eq!(code(&first_out), 75, "{}", text(&first_out.stderr));
    let child = pid_in(&world.path("child.pid")).unwrap();
    world.until_for("the grandchild ends", Duration::from_secs(40), |_| !is_alive(child));
    world.memory(CALM);
    let out = job.end();
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    assert_eq!(fs::read_to_string(world.path("runs")).unwrap(), "x\nx\n");
    assert!(text(&out.stderr).contains("goes back in line"));
}

#[test]
fn losing_the_service_changes_nothing_for_running_work() {
    let mut world = World::started("mode = \"queue\"");
    let job = world.job(&["--kind", "slow"], &format!("{}; exit 7", counter(80)));
    world.until("it counts", |world| counted(world) > 3);
    let id = world.jobs()[0].id;
    // One waits in line while the service is away.
    let waiting = world.job(&["--kind", "slow"], "echo > waited");
    world.until("another waits", |world| world.jobs().len() == 2);
    world.kill_service();
    let before = counted(&world);
    sleep(Duration::from_millis(500));
    assert!(counted(&world) > before);
    world.start();
    world.until("the job is known again", |world| {
        world.jobs().iter().any(|job| job.id == id && job.state == Doing::Running && job.ran > 500)
    });
    world.until("the other is in line again", |world| world.jobs().len() == 2);
    assert!(!world.path("waited").exists(), "it still waits for the first");
    assert_eq!((code(&job.end()), counted(&world)), (7, 80));
    assert_eq!(code(&waiting.end()), 0);
}

#[test]
fn a_paused_job_goes_on_by_itself_when_the_service_is_gone() {
    let mut world = World::started("mode = \"full\"");
    let _older = world.older_job();
    let job = world.job(&["--kind", "slow"], &counter(30));
    world.until("it counts", |world| counted(world) > 3);
    let pid = pid_in(&world.path("me.pid")).unwrap();
    world.memory(SHORT);
    world.until("it is paused", |_| is_stopped(pid));
    world.kill_service();
    let since = Instant::now();
    assert_eq!((code(&job.end()), counted(&world)), (0, 30));
    assert!((20..45).contains(&since.elapsed().as_secs()), "after {:?}", since.elapsed());
}

#[test]
fn without_the_service_heavy_work_runs_one_at_a_time() {
    let world = World::new("mode = \"queue\"");
    let script = "[ -e busy ] && echo both > both; echo > busy; sleep 0.4; rm busy";
    let jobs: Vec<Job> = (0..3).map(|_| world.job(&["--kind", "slow"], script)).collect();
    for job in jobs {
        let out = job.end();
        assert_eq!(code(&out), 0);
        assert!(text(&out.stderr).contains("one at a time"));
    }
    assert!(!world.path("both").exists());
}

#[test]
fn a_limit_holds_whatever_the_service_does() {
    let world = World::new("mode = \"queue\"");
    let socket = world.root.join("h/service.sock");
    // It is there, and nobody listens. The settings would wait six seconds for it.
    drop(UnixListener::bind(&socket).unwrap());
    let start = Instant::now();
    assert_eq!(code(&world.run(&["--wait", "500ms", "--", "true"])), 0, "nothing else runs, so it can");
    assert!(start.elapsed() < Duration::from_secs(4), "after {:?}", start.elapsed());

    // It greets everybody and hangs up.
    fs::remove_file(&socket).unwrap();
    let service = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        for stream in service.incoming().map_while(Result::ok) {
            let _ = BufReader::new(&stream).read_line(&mut String::new());
            let welcome = ToClient::Welcome { protocol: PROTOCOL, version: "0.1.0".into(), mode: Mode::Queue };
            let _ = writeln!(&stream, "{}", serde_json::to_string(&welcome).unwrap());
        }
    });
    let mut job = world.job(&["--wait", "1s"], "echo > ran");
    let start = Instant::now();
    while !job.is_over() {
        assert!(start.elapsed() < Duration::from_secs(10), "it never gives up");
        sleep(Duration::from_millis(50));
    }
    let out = job.end();
    assert_eq!(code(&out), 75);
    assert!(text(&out.stderr).contains("nothing ran") && !world.path("ran").exists(), "{}", text(&out.stderr));
}

#[test]
fn work_that_lost_its_watcher_is_ended() {
    let world = World::started("mode = \"queue\"");
    let job = world.job(&["--kind", "slow"], &counter(600));
    world.until("it counts", |world| counted(world) > 3);
    let pid = pid_in(&world.path("me.pid")).unwrap();
    signal(job.id(), libc::SIGKILL);
    world.until("it ends", |world| !is_alive(pid) && world.jobs().is_empty());
}

#[test]
fn work_that_lost_its_watcher_and_the_service_is_ended_too() {
    let mut world = World::started("mode = \"queue\"");
    let job = world.job(&["--kind", "slow"], &counter(600));
    world.until("it counts", |world| counted(world) > 3);
    let pid = pid_in(&world.path("me.pid")).unwrap();
    world.kill_service();
    signal(job.id(), libc::SIGKILL);
    drop(job);
    assert!(is_alive(pid));
    world.start();
    world.until("it ends", |_| !is_alive(pid));
}

#[test]
fn a_signal_to_the_watcher_reaches_the_command() {
    let world = World::started("mode = \"queue\"");
    for (number, script) in
        [(libc::SIGTERM, "sleep 60 & echo $! > me.pid; wait"), (libc::SIGINT, "echo $$ > me.pid; exec sleep 60")]
    {
        let _ = fs::remove_file(world.path("me.pid"));
        let job = world.job(&["--kind", "slow"], script);
        world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some());
        let pid = pid_in(&world.path("me.pid")).unwrap();
        signal(job.id(), number);
        assert_eq!(code(&job.end()), 128 + number);
        world.until("all of it ends", |_| !is_alive(pid));
    }
    // A command may take its time and give its own code.
    let job = world.job(&[], "trap 'echo bye > said; exit 9' TERM; echo > ready; while :; do sleep 0.05; done");
    world.until("it runs", |world| world.path("ready").exists());
    signal(job.id(), libc::SIGTERM);
    assert_eq!(code(&job.end()), 9);
    assert_eq!(fs::read_to_string(world.path("said")).unwrap(), "bye\n");
}

#[test]
fn a_waiting_job_can_be_given_up_and_stopped() {
    let world = World::started("mode = \"queue\"");
    let first = world.job(&["--kind", "slow"], "echo $$ > me.pid; exec sleep 60");
    world.until("it runs", |world| world.path("me.pid").exists());
    let second = world.job(&["--kind", "slow"], "echo > ran");
    world.until("it waits", |world| world.jobs().len() == 2);
    signal(second.id(), libc::SIGINT);
    assert_eq!(code(&second.end()), 130);
    world.until("it left the line", |world| world.jobs().len() == 1);
    let id = world.jobs()[0].id.to_string();
    assert_eq!(code(&world.command(&["stop", &id]).output().unwrap()), 0);
    assert_eq!(code(&first.end()), 130);
    assert!(!world.path("ran").exists());
    assert_eq!(code(&world.command(&["stop", "999"]).output().unwrap()), 1);
}

#[test]
fn a_detached_job_goes_on_alone() {
    let world = World::started("mode = \"queue\"");
    let out = world.run(&["--detach", "--", "sh", "-c", "sleep 0.5; echo done; exit 4"]);
    let name = text(&out.stdout).trim().to_owned();
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    let early = world.command(&["wait", &name, "--for", "1ms"]).output().unwrap();
    assert_eq!(code(&early), 75);
    let out = world.command(&["wait", &name]).output().unwrap();
    assert_eq!((code(&out), text(&out.stdout).as_str()), (4, "done\n"));
    assert_eq!(code(&world.command(&["wait", "job-0"]).output().unwrap()), 1);
}

#[test]
fn a_shim_steps_aside_for_light_work_and_asks_for_heavy_work() {
    let world = World::started("mode = \"queue\"");
    let dotnet = world.shim("dotnet", "echo \"$@\" \"${POWERCREW_JOB:-alone}\" \"$MSBUILDDISABLENODEREUSE\"; exit 5");
    let light = world.program(&dotnet, &["--info"]).output().unwrap();
    assert_eq!((code(&light), text(&light.stdout).as_str()), (5, "--info alone \n"));
    let heavy = world.program(&dotnet, &["test", "a b"]).output().unwrap();
    let said = text(&heavy.stdout);
    assert!(code(&heavy) == 5 && said.starts_with("test a b 1.") && said.ends_with(" 1\n"), "{said}");
    assert_eq!(code(&world.program(&dotnet, &["--info"]).env("PATH", "/nowhere").output().unwrap()), 5);
}

#[test]
fn an_agent_is_answered_at_once_and_followed_after_it_opens() {
    let mut world = World::started("mode = \"queue\"");
    let claude = world.shim("claude", "echo $$ > me.pid; exec sleep 60");
    let mut first = world.program(&claude, &[]).spawn().unwrap();
    world.until("the agent is open", |world| {
        world.path("me.pid").exists() && world.jobs().iter().any(|job| job.agent && job.used > 0)
    });
    let start = Instant::now();
    let second = world.program(&claude, &[]).output().unwrap();
    assert_eq!(code(&second), 75);
    assert!(text(&second.stderr).contains("1 agent open") && start.elapsed() < Duration::from_secs(3));
    // Questions that open nothing always work.
    let _ = fs::remove_file(world.path("me.pid"));
    let version = world.program(&claude, &["--version"]).spawn().unwrap();
    world.until("the version is asked", |world| world.path("me.pid").exists());
    signal(pid_in(&world.path("me.pid")).unwrap(), libc::SIGTERM);
    assert_eq!(version.wait_with_output().unwrap().status.code(), Some(143));

    first.kill().unwrap();
    first.wait().unwrap();
    world.until("its place is free", |world| world.jobs().is_empty());
    world.kill_service();
    let _ = fs::remove_file(world.path("me.pid"));
    let mut alone = world.program(&claude, &[]).spawn().unwrap();
    world.until("it opens without the service", |world| pid_in(&world.path("me.pid")).is_some());
    signal(pid_in(&world.path("me.pid")).unwrap(), libc::SIGTERM);
    assert_eq!(alone.wait().unwrap().code(), Some(143));
}

/// Unity as macOS sees it: a process called `Unity` inside of an application.
const UNITY: &str = "Unity.app/Contents/MacOS/Unity";

#[test]
fn heavy_work_started_by_an_agent_without_asking_is_counted_and_never_touched() {
    let world = World::started("mode = \"full\"");
    let game = world.path("game");
    fs::create_dir_all(game.join("ProjectSettings")).unwrap();
    fs::write(game.join("ProjectSettings/ProjectVersion.txt"), "").unwrap();
    let unity = world.fake(UNITY, "echo $$ > unity.pid; exec sleep 60");
    // The name it has when it comes from npm.
    let claude =
        world.fake("bin/claude.exe", &format!("echo $$ > me.pid; {unity:?} -batchmode -projectPath {game:?} & wait"));
    let mut agent = world.program(&claude, &[]).spawn().unwrap();
    world.until("Unity is counted", |world| world.jobs().iter().any(|job| job.adopted && job.kind == "unity"));
    let picture = world.look().unwrap();
    assert_eq!(picture.outside.iter().map(|one| one.kind.as_str()).collect::<Vec<_>>(), ["agent"]);

    // It holds its project, and it is not paused with everything else.
    let late = world.job(&["--kind", "unity", "--wait", "1s"], "true");
    assert!(code(&late.end()) == 0, "another project is free");
    let mut same = world.command(&["run", "--kind", "unity", "--wait", "1s", "--", "true"]);
    assert_eq!(code(&same.current_dir(&game).output().unwrap()), 75);
    world.memory(VERY_SHORT);
    sleep(Duration::from_secs(8));
    let pid = pid_in(&world.path("unity.pid")).unwrap();
    assert!(is_alive(pid) && !is_stopped(pid));
    signal(pid, libc::SIGTERM);
    let _ = agent.kill();
    let _ = agent.wait();
}

#[test]
fn a_swift_build_is_known_by_the_name_it_was_called_by() {
    let world = World::started("mode = \"observe\"");
    let swift = world.fake("bin/swift-package", "echo $$ > swift.pid; exec sleep 60");
    let build = swift.with_file_name("swift-build");
    symlink(&swift, &build).unwrap();
    let claude = world.fake("bin/claude", &format!("echo $$ > me.pid; {build:?} & wait"));
    let mut agent = world.program(&claude, &[]).spawn().unwrap();
    world.until("it is counted", |world| world.jobs().iter().any(|job| job.adopted && job.kind == "swift"));
    signal(pid_in(&world.path("swift.pid")).unwrap(), libc::SIGTERM);
    let _ = agent.kill();
    let _ = agent.wait();
}

#[test]
fn the_owners_editor_holds_its_project_and_is_never_a_job() {
    let world = World::started("mode = \"queue\"");
    let game = world.path("game");
    fs::create_dir_all(game.join("ProjectSettings")).unwrap();
    fs::write(game.join("ProjectSettings/ProjectVersion.txt"), "").unwrap();
    let unity = world.fake(UNITY, "echo $$ > unity.pid; exec sleep 60");
    let mut window = world.program(&unity, &["-projectPath", game.to_str().unwrap()]).spawn().unwrap();
    world.until("the window is seen", |world| world.look().is_some_and(|picture| picture.outside.len() == 1));
    let mut test = world.command(&["run", "--kind", "unity", "--wait", "1500ms", "--", "true"]);
    let out = test.current_dir(&game).output().unwrap();
    assert_eq!(code(&out), 75);
    assert!(text(&out.stderr).contains("in use by a program you opened"), "{}", text(&out.stderr));
    assert!(world.jobs().iter().all(|job| !job.adopted));
    signal(pid_in(&world.path("unity.pid")).unwrap(), libc::SIGTERM);
    window.wait().unwrap();
}

/// Opens a warm Editor: `unity open --batchmode` comes back while the Editor stays. The other commands of the tool say
/// their name, and `job` takes a while.
fn with_warm_editor(detach: &str) -> (World, PathBuf) {
    let world = World::started("mode = \"queue\"");
    let unity = world.fake(UNITY, "echo $$ > unity.pid; exec sleep 60");
    let cli = world.shim(
        "unity",
        &format!(
            "case $1 in
            open) ({detach} {unity:?} -batchmode -projectPath \"$PWD\" >/dev/null 2>&1 &) ; sleep 0.5 ;;
            job) exec sleep 4 ;;
            *) echo \"$1\" ;;
            esac"
        ),
    );
    let out = world.program(&cli, &["open", ".", "--batchmode"]).output().unwrap();
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    world.until("the Editor has the turn", |world| {
        world.jobs().iter().any(|job| job.state == Doing::Warm && job.used > 0)
    });
    (world, cli)
}

#[test]
fn an_open_editor_serves_the_commands_that_go_through_it() {
    let (world, cli) = with_warm_editor("");
    for args in [&["recompile"][..], &["cmd", "x"], &["build", ".", "--target", "iOS"], &["run", ".", "--command", "x"]]
    {
        let out = world.program(&cli, args).env("CLAUDECODE", "1").output().unwrap();
        assert_eq!((code(&out), text(&out.stdout)), (0, format!("{}\n", args[0])), "{}", text(&out.stderr));
    }
    let through_run = world.run(&["--", "unity", "recompile"]);
    assert_eq!(text(&through_run.stdout), "recompile\n");
    let mut elsewhere = world.program(&cli, &["test"]);
    let mut test = elsewhere.current_dir("/").env("UNITY_PROJECT_PATH", world.root.join("work")).spawn().unwrap();
    world.until("a test needs the project for itself", |world| {
        world.jobs().iter().any(|job| job.label == "unity test" && matches!(job.block, Some(Block::Resource { .. })))
    });
    test.kill().unwrap();
    test.wait().unwrap();
    signal(pid_in(&world.path("unity.pid")).unwrap(), libc::SIGTERM);
}

#[test]
fn an_editor_is_in_use_for_as_long_as_a_command_works_in_it() {
    let (world, cli) = with_warm_editor("");
    let idle = |world: &World| world.jobs()[0].state_for;
    sleep(Duration::from_secs(2));
    assert!(idle(&world) >= 2_000);
    let mut wait = world.program(&cli, &["job", "wait", "7"]).spawn().unwrap();
    sleep(Duration::from_secs(3));
    assert!(idle(&world) < 1_500);
    wait.wait().unwrap();
    sleep(Duration::from_secs(3));
    assert!(idle(&world) >= 2_000);
    signal(pid_in(&world.path("unity.pid")).unwrap(), libc::SIGTERM);
}

fn check_warm_editor(detach: &str) {
    let (world, _) = with_warm_editor(detach);
    // It is what others wait for, and ending it ends the Editor.
    let other = world.job(&["--kind", "unity", "--wait", "500ms"], "true");
    assert_eq!(code(&other.end()), 75);
    let id = world.jobs()[0].id.to_string();
    world.command(&["stop", &id]).output().unwrap();
    let pid = pid_in(&world.path("unity.pid")).unwrap();
    world.until("the Editor is gone", |world| !is_alive(pid) && world.jobs().is_empty());
}

#[test]
fn a_warm_editor_keeps_the_turn_after_its_command_is_over() {
    check_warm_editor("");
}

#[test]
#[cfg(target_os = "linux")] // macOS has no `setsid` command.
fn a_warm_editor_that_hid_is_found_by_its_project() {
    check_warm_editor("setsid");
}

/// How long a terminal may show nothing new.
const SCREEN_LIMIT: Duration = Duration::from_secs(40);

/// A command line in a terminal, with somebody at the keyboard.
struct Terminal {
    script: Child,
    keys: ChildStdin,
    screen: Receiver<u8>,
}

impl Terminal {
    fn new(world: &World, line: &str) -> Terminal {
        let program = Path::new("/usr/bin/script");
        let mut command = if cfg!(target_os = "macos") {
            // This `script` answers 2 when a program ends by Ctrl-C. A shell that survives the keys answers 130.
            world.program(program, &["-q", "/dev/null", "sh", "-c", &format!("trap : INT QUIT; {line}; exit $?")])
        } else {
            world.program(program, &["-qec", line, "/dev/null"])
        };
        let mut script = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (keys, output) = (script.stdin.take().unwrap(), script.stdout.take().unwrap());
        let (shows, screen) = mpsc::channel();
        let output = BufReader::new(output).bytes();
        thread::spawn(move || output.map_while(Result::ok).try_for_each(|byte| shows.send(byte)));
        Terminal { script, keys, screen }
    }

    fn until(&mut self, wanted: &str) {
        let mut seen = Vec::new();
        while !text(&seen).contains(wanted) {
            match self.screen.recv_timeout(SCREEN_LIMIT) {
                Ok(byte) => seen.push(byte),
                Err(error) => panic!("the terminal never said {wanted:?}: {error}\n{}", text(&seen)),
            }
        }
        sleep(Duration::from_millis(300));
    }

    fn write(&mut self, keys: &[u8]) {
        self.keys.write_all(keys).unwrap();
    }

    /// What the terminal makes of the byte 3 is Ctrl-C.
    fn press_ctrl_c(&mut self) {
        self.write(&[3]);
    }

    /// The rest of the screen, and the exit code.
    fn end(mut self) -> (String, i32) {
        let mut rest = Vec::new();
        loop {
            match self.screen.recv_timeout(SCREEN_LIMIT) {
                Ok(byte) => rest.push(byte),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(error) => panic!("the terminal does not close: {error}\n{}", text(&rest)),
            }
        }
        (text(&rest), self.script.wait().unwrap().code().unwrap())
    }
}

#[test]
fn the_keyboard_works_as_if_nobody_was_in_between() {
    let world = World::started("mode = \"queue\"");
    let script = "trap \"echo caught; exit 6\" INT; echo ready; sleep 5; sleep 5";
    let mut terminal = Terminal::new(&world, &format!("{POWERCREW} run -- sh -c '{script}'"));
    terminal.until("ready");
    terminal.press_ctrl_c();
    let (rest, code) = terminal.end();
    assert!(rest.contains("caught") && code == 6, "{rest} {code}");
}

#[test]
fn an_agent_gives_up_on_time() {
    let world = World::started("mode = \"queue\"\n");
    let settings = fs::read_to_string(world.root.join("h/config.toml")).unwrap();
    fs::write(world.root.join("h/config.toml"), settings.replace("[waits]", "[waits]\nagent = \"1s\"")).unwrap();
    let _first = world.job(&["--kind", "slow"], "echo $$ > me.pid; exec sleep 30");
    world.until("it runs", |world| world.path("me.pid").exists());
    let mut agent = world.command(&["run", "--kind", "slow", "--", "true"]);
    assert_eq!(code(&agent.env("CLAUDECODE", "1").output().unwrap()), 75);
}

#[test]
#[cfg(target_os = "macos")]
fn a_sandbox_that_blocks_the_socket_does_not_stop_the_work() {
    let world = World::started("mode = \"queue\"");
    let _first = world.job(&["--kind", "slow"], "echo $$ > me.pid; exec sleep 30");
    world.until("it runs", |world| world.path("me.pid").exists());
    let rules = "(version 1)(allow default)(deny network-outbound)";
    let args = ["-p", rules, POWERCREW, "run", "--kind", "slow", "--", "echo", "inside"];
    let out = world.program(Path::new("/usr/bin/sandbox-exec"), &args).output().unwrap();
    assert_eq!((code(&out), text(&out.stdout).as_str()), (0, "inside\n"), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("a sandbox keeps this command"));
}

#[test]
fn the_service_of_a_self_test_that_is_killed_leaves_too() {
    let mut selftest = Command::new(POWERCREW).arg("selftest").stdout(Stdio::null()).spawn().unwrap();
    let folder = PathBuf::from(format!("/tmp/powercrew-selftest-{}", selftest.id()));
    let socket = folder.join("home/service.sock");
    let wait_until = |there: bool| {
        let start = Instant::now();
        while socket.exists() != there && start.elapsed() < Duration::from_secs(20) {
            sleep(Duration::from_millis(20));
        }
        socket.exists() == there
    };
    let started = wait_until(true);
    // Nothing of it runs after this, not even what cleans up.
    selftest.kill().unwrap();
    selftest.wait().unwrap();
    let left = wait_until(false);
    let log = fs::read_to_string(folder.join("home/service.log")).unwrap_or_default();
    let _ = fs::remove_dir_all(folder);
    assert!(started && left, "{log}");
}

/// Text for a terminal that gives it no orders and does not say where things are.
#[track_caller]
fn assert_harmless(world: &World, said: &str) {
    assert!(!said.contains(|c: char| c.is_control() && c != '\n'), "{said:?}");
    assert!(!said.contains(world.root.to_str().unwrap()), "{said}");
}

#[test]
fn a_repository_gives_no_orders_to_the_terminal() {
    let world = World::started("mode = \"queue\"");
    let game = world.path("ga\u{1b}[2Jme");
    fs::create_dir_all(game.join(".git")).unwrap();
    fs::write(game.join("powercrew.toml"), "[kinds.x]\nmemory = \"\u{1b}]0;hello").unwrap();
    world.fake("work/ga\u{1b}[2Jme/ba\u{1b}[31mke", "exec sleep 60");
    let mut first = world.command(&["run", "--kind", "slow", "--", "./ba\u{1b}[31mke"]);
    let first = Job(Some(first.current_dir(&game).stderr(Stdio::piped()).spawn().unwrap()));
    world.until("it runs", |world| world.jobs().iter().any(|job| job.state == Doing::Running));

    // Other programs can talk to the service too.
    let mut stream = UnixStream::connect(world.root.join("h/service.sock")).unwrap();
    let enter = Enter {
        kind: "k\u{1b}[2J".into(),
        label: "l\u{1b}[2J".into(),
        needs: Some(vec!["bench".into()]),
        ..Enter::default()
    };
    for message in [ToService::Hello { protocol: PROTOCOL, version: "0.1.0".into() }, ToService::Enter(enter)] {
        writeln!(stream, "{}", serde_json::to_string(&message).unwrap()).unwrap();
    }
    world.until("it waits", |world| world.jobs().iter().any(|job| job.state == Doing::Waiting));
    for (question, answer) in [("ps", "ba?[31mke  ga?[2Jme"), ("why", "(l?[2J) waiting: `bench` is in use")] {
        let said = text(&world.command(&[question]).output().unwrap().stdout);
        assert!(said.contains(answer), "{said:?}");
        assert_harmless(&world, &said);
    }
    for file in ["powercrew.db", "powercrew.db-wal"] {
        let bytes = fs::read(world.root.join("h").join(file)).unwrap_or_default();
        assert!(!bytes.windows(2).any(|pair| pair == b"\x1b["), "{file}");
    }
    signal(first.id(), libc::SIGTERM);
    let said = text(&first.end().stderr);
    assert!(said.contains("powercrew.toml has a mistake in line 2: "), "{said:?}");
    assert_harmless(&world, &said);
}

#[test]
fn nothing_says_where_things_are() {
    let world = World::started("mode = \"secret");
    let mistake = "config.toml has a mistake in line 1: ";
    assert!(world.log().contains(mistake), "{}", world.log());
    assert!(!world.log().contains("secret"), "{}", world.log());
    fs::create_dir(world.path("secret")).unwrap();
    let missing = world.path("secret/nothing");
    for mode in ["observe", "off"] {
        fs::write(world.root.join("h/config.toml"), format!("mode = {mode:?}")).unwrap();
        let out = world.run(&["--", missing.to_str().unwrap()]);
        assert_eq!(
            (code(&out), text(&out.stderr).as_str()),
            (127, "powercrew: nothing: No such file or directory (os error 2)\n")
        );
    }
    assert_harmless(&world, &world.log());
}

#[test]
fn two_services_do_not_share_a_folder() {
    let world = World::started("mode = \"queue\"");
    let second = world.command(&["service", "run"]).output().unwrap();
    assert_eq!(code(&second), 1);
    assert!(text(&second.stderr).contains("already running"));
    assert_eq!(world.look().unwrap().mode, Mode::Queue);
}

#[test]
fn many_at_once_all_run_and_never_exceed_the_limit() {
    let world = World::started("mode = \"full\"\n[kinds.big]\nmemory = \"9GB\"\n");
    let script = "echo + >> log; sleep 0.3; echo - >> log";
    let jobs: Vec<Job> = (0..12).map(|_| world.job(&["--kind", "big"], script)).collect();
    let mut most = 0;
    let mut jobs = jobs;
    while !jobs.iter_mut().all(Job::is_over) {
        if let Some(picture) = world.look() {
            most = most.max(picture.background + picture.committed);
        }
    }
    assert!(jobs.into_iter().all(|job| job.end().status.success()));
    assert!(most <= 36 * GB, "{}", most / GB);
    let (mut now, mut highest) = (0, 0);
    for line in fs::read_to_string(world.path("log")).unwrap().lines() {
        now += if line == "+" { 1 } else { -1 };
        highest = highest.max(now);
    }
    assert!((1..=2).contains(&highest), "{highest} at the same time");
}

#[test]
fn the_group_of_the_command_is_its_own() {
    // Whoever kills the group of the watcher must not leave the command behind.
    let world = World::started("mode = \"queue\"");
    let mut command = world.command(&["run", "--kind", "slow", "--", "sh", "-c", "echo $$ > me.pid; exec sleep 60"]);
    let mut child = command.process_group(0).stderr(Stdio::null()).spawn().unwrap();
    world.until("it runs", |world| pid_in(&world.path("me.pid")).is_some());
    let pid = pid_in(&world.path("me.pid")).unwrap();
    signal(-(child.id() as i32), libc::SIGKILL);
    child.wait().unwrap();
    world.until("the command ends too", |_| !is_alive(pid));
}
