//! `powercrew unity` with a stand-in for the tool and for the Editor, which is a real process.

use powercrew_core::crew::step::Report;

use super::*;

/// A game with nothing open. The service is not there, and nobody waits for it.
fn game() -> World {
    let world = crew_world();
    let settings = world.root.join("h/config.toml");
    let text = fs::read_to_string(&settings).unwrap();
    fs::write(settings, text.replace("mode = \"queue\"", "mode = \"off\"")).unwrap();
    for folder in ["Assets", "ProjectSettings", "Library"] {
        fs::create_dir_all(world.path("game").join(folder)).unwrap();
    }
    fs::write(world.path("game/ProjectSettings/ProjectVersion.txt"), "").unwrap();
    world
}

/// The code of the command and what it said.
fn unity(world: &World, verb: &str, version: &str, more: &[&str]) -> (i32, String) {
    let args = [&["unity", verb, "--project", "game", "--version", version], more].concat();
    let out = crew_command(world, &args).output().unwrap();
    (code(&out), text(&out.stderr))
}

fn test(world: &World, version: &str, more: &[&str]) -> (i32, String) {
    unity(world, "test", version, &[&["--out", "out"], more].concat())
}

fn report(world: &World) -> Option<Report> {
    Some(serde_json::from_slice(&fs::read(world.path("out/tests.json")).ok()?).unwrap())
}

fn failed(world: &World) -> Vec<String> {
    report(world).unwrap().failed.into_iter().map(|one| one.test).collect()
}

fn editor(world: &World) -> Option<i32> {
    pid_in(&world.path("game/Library/editor.pid")).filter(|pid| is_alive(*pid))
}

/// Runs before each command of the tool, with its words in `$*`.
fn does(world: &World, script: &str) {
    fs::write(world.root.join("bin/unity.does"), script).unwrap();
}

fn tests(world: &World, lines: &str) {
    fs::write(world.root.join("bin/unity.tests"), lines).unwrap();
}

#[test]
fn an_editor_opens_once_and_follows_the_versions() {
    let world = game();
    assert_eq!(unity(&world, "ready", "aaa1", &[]), (0, String::new()));
    let open = editor(&world).unwrap();
    assert_eq!(test(&world, "aaa2", &[]), (0, String::new()));
    assert_eq!(report(&world), Some(Report { ran: 1, of: None, failed: vec![] }));
    assert_eq!(editor(&world), Some(open));
    let knows = || fs::read_to_string(world.path("game/Library/editor.version")).unwrap();
    assert_eq!(knows(), "aaa2\n");

    assert_eq!(unity(&world, "ready", "aaa2", &["--reopen"]).0, 0);
    assert!(!is_alive(open) && editor(&world).is_some());
    assert_eq!(fs::read_to_string(world.path("game/Assets/PowercrewStamp/.gitignore")).unwrap(), "*\n");
}

#[test]
fn only_the_tests_of_the_list_run_and_what_fails_has_a_name() {
    let world = game();
    tests(
        &world,
        "Boats.Float Passed\nBoats.Floats Failed\nBoats.Sink(1) Failed\nBoats.Sink(2) Passed\nBoats.Later Skipped\n\
         Boats.Long Failed Slow\n",
    );
    fs::write(world.path("list"), "Boats.Float\nBoats.Sink\n\nBoats.Later\nBoats.Long\n").unwrap();
    for cold in [&[][..], &["--cold"]] {
        let (code, says) = test(&world, "abc", &[&["--tests", "list", "--skip", "Slow"], cold].concat());
        assert_eq!((code, failed(&world)), (1, vec!["Boats.Sink(1)".to_owned()]), "{says}");
        assert!(says.contains("Boats.Sink(1): it "), "{says}");
        let of = cold.is_empty().then_some(6);
        assert_eq!(report(&world).map(|report| (report.ran, report.of)), Some((3, of)));

        assert_eq!(test(&world, "abc", &[&["--mode", "editmode"], cold].concat()).0, 1);
        assert_eq!(failed(&world), ["Boats.Floats", "Boats.Sink(1)", "Boats.Long"]);
        assert_eq!(report(&world).unwrap().of, None);
    }
}

#[test]
fn compiling_without_the_right_version_proves_nothing() {
    let world = game();
    assert_eq!(unity(&world, "ready", "old", &[]).0, 0);
    does(&world, "[ \"$1\" != recompile ] || exit 0");
    let (code, says) = test(&world, "new", &[]);
    assert_eq!((code, report(&world)), (75, None));
    assert!(says.contains("still has the version old"), "{says}");
}

#[test]
fn without_a_test_it_fails() {
    let world = game();
    tests(&world, "Boats.Float Passed\n");
    fs::write(world.path("list"), "Boats.Flaot\n").unwrap();
    fs::write(world.path("empty"), "\n").unwrap();
    for cold in [&[][..], &["--cold"]] {
        let (code, says) = test(&world, "abc", &[&["--tests", "list"], cold].concat());
        assert_eq!((code, report(&world).unwrap().ran), (1, 0), "{says}");
        assert!(says.contains("Not one test ran"), "{says}");
        assert_eq!(test(&world, "abc", &[&["--tests", "empty"], cold].concat()).0, 1);
        assert_eq!(report(&world), None, "an empty list is not all tests");
    }
}

#[test]
fn a_result_from_before_is_not_a_result() {
    let world = game();
    assert_eq!(test(&world, "abc", &["--cold"]).0, 0);
    assert!(world.path("out/unity.xml").exists());
    does(&world, "[ \"$1\" != test ] || exit 0");
    assert_eq!((test(&world, "abc", &["--cold"]).0, report(&world)), (75, None));

    // The same inside the open Editor, when one from before still writes and this one does not begin.
    assert_eq!(unity(&world, "ready", "abc", &[]).0, 0);
    does(
        &world,
        "case \"$*\" in *PowercrewTests.Run*)
            echo '{\"over\": true}' >Library/Powercrew/1.diary
            kill -9 \"$(cat Library/editor.pid)\"; exit 0 ;;
        esac",
    );
    assert_eq!((test(&world, "abc", &[]).0, report(&world)), (75, None));
}

/// Unity dies in the middle of `Boats.Sink`.
const CRASH: &str = "case \"$*\" in *PowercrewTests.Run*)
    {
        echo '{\"began\": \"Boats.Float\"}'; echo '{\"ended\": \"Boats.Float\", \"how\": \"Passed\"}'
        echo '{\"began\": \"Boats.Sink\"}'
    } >\"$(head -n 1 Library/Powercrew/ask)\"
    kill -9 \"$(cat Library/editor.pid)\"
    exit 0 ;;
esac";

#[test]
fn an_editor_that_dies_is_the_computer_and_twice_in_one_test_is_the_test() {
    let world = game();
    does(&world, CRASH);
    let (code, says) = test(&world, "abc", &[]);
    assert_eq!((code, report(&world)), (75, None));
    assert!(says.contains("Unity closed by itself") && says.contains("Boats.Sink"), "{says}");
    assert_eq!(test(&world, "other", &[]).0, 75, "another version is not to blame");
    assert_eq!((test(&world, "other", &["--reopen"]).0, failed(&world)), (1, vec!["Boats.Sink".to_owned()]));
    assert_eq!(report(&world).unwrap().ran, 1);

    fs::remove_file(world.root.join("bin/unity.does")).unwrap();
    assert_eq!(test(&world, "other", &[]).0, 0);
    does(&world, CRASH);
    assert_eq!(test(&world, "other", &[]).0, 75, "a run that was fine in between begins again");
    does(&world, "if [ \"$1\" = recompile ]; then kill -9 \"$(cat Library/editor.pid)\"; exit 6; fi");
    let (code, says) = unity(&world, "ready", "abc", &[]);
    assert!(code == 75 && says.contains("Unity closed by itself"), "{says}");
}

#[test]
fn an_editor_that_is_busy_is_asked_again_and_not_for_ever() {
    let world = game();
    assert_eq!(unity(&world, "ready", "abc", &[]).0, 0);
    let busy = |times: u32| {
        format!(
            "if [ \"$1\" = recompile ] && [ \"$(wc -l <asked)\" -lt {times} ]; then echo >>asked; exit 1$((2 + 5 * ($(wc -l <asked) % 2))); fi"
        )
    };
    for (times, expected) in [(2, 0), (99, 75)] {
        fs::write(world.path("game/asked"), "").unwrap();
        does(&world, &busy(times));
        let (code, says) = test(&world, "abd", &[]);
        assert_eq!((code, report(&world).is_some()), (expected, expected == 0), "{says}");
    }
    assert!(editor(&world).is_some());
}

#[test]
fn a_window_that_waits_for_a_person_has_a_code_of_its_own() {
    let world = game();
    does(&world, "[ \"$1\" != recompile ] || exit 18");
    assert_eq!(unity(&world, "ready", "abc", &[]).0, 18);
    does(
        &world,
        "[ \"$1\" != open ] || { echo '{\"errors\": [{\"code\": \"OPEN_BLOCKED_BY_DIALOG\", \"message\": \"Save?\"}]}'; exit 6; }",
    );
    signal(editor(&world).unwrap(), libc::SIGKILL);
    let (code, says) = unity(&world, "ready", "abc", &[]);
    assert!(code == 18 && says.contains("waits for a click. Save?"), "{says}");
}

#[test]
fn a_window_of_the_owner_is_left_alone() {
    let world = game();
    let window = world.fake(UNITY, "exec sleep 60");
    let folder = world.path("game");
    let open = || world.program(&window, &["-projectPath", folder.to_str().unwrap()]).spawn();
    // A program that another test starts at this moment can still hold the new file.
    let mut window = open().or_else(|_| (sleep(Duration::from_millis(200)), open()).1).unwrap();
    world.until("it is open", |_| powercrew_host::command_line(window.id() as i32).is_some_and(|line| line.len() == 3));
    for more in [&[][..], &["--reopen"], &["--cold"]] {
        let (code, says) = unity(&world, "ready", "abc", more);
        assert!(code == 18 && says.contains("Close it"), "{says}");
    }
    assert!(window.try_wait().unwrap().is_none() && !folder.join("Assets/PowercrewStamp").exists());
    for process in powercrew_host::Tree::read().unwrap().family(window.id() as i32) {
        signal(process.pid, libc::SIGKILL);
    }
    window.wait().unwrap();
}

#[test]
fn code_that_does_not_compile_is_the_change() {
    let world = game();
    assert_eq!(unity(&world, "ready", "abc", &[]).0, 0);
    does(
        &world,
        "[ \"$1\" != recompile ] || { echo '{\"data\": {\"errors\": [{\"file\": \"Assets/Boat.cs\", \"line\": 3, \
         \"code\": \"CS1002\", \"message\": \"; expected\"}]}}'; exit 6; }",
    );
    let (code, says) = unity(&world, "ready", "abd", &[]);
    assert!(code == 1 && says.contains("Assets/Boat.cs(3): error CS1002: ; expected"), "{says}");

    // An Editor that opens with it leaves, and so does one that runs tests by itself.
    does(
        &world,
        "case $1 in open | test)
            mkdir -p Logs; echo 'Assets/Boat.cs(3,1): error CS1002: ; expected' | tee Logs/Editor.log >&2
            echo '{\"errors\": [{\"code\": \"OPEN_EDITOR_EXITED_BEFORE_READY\", \"message\": \"see its log\"}]}'
            exit 6 ;;
        esac",
    );
    for (verb, more) in [("ready", &["--reopen"][..]), ("test", &["--out", "out", "--cold"])] {
        let (code, says) = unity(&world, verb, "abd", more);
        assert!(code == 1 && says.contains("Assets/Boat.cs(3,1)"), "{says}");
    }
    assert_eq!(editor(&world), None);
}

#[test]
fn cold_leaves_no_editor_and_nothing_in_the_project() {
    let world = game();
    assert_eq!(test(&world, "abc", &["--cold"]), (0, String::new()));
    assert!(editor(&world).is_none() && !world.path("game/Assets/PowercrewStamp").exists());

    // One that was left open by somebody who was ended would be in the way.
    assert_eq!(unity(&world, "ready", "abc", &[]).0, 0);
    let open = editor(&world).unwrap();
    assert_eq!(test(&world, "abc", &["--cold"]), (0, String::new()));
    assert!(!is_alive(open));
}

#[test]
fn it_can_be_ended_at_any_moment_and_started_again() {
    let world = game();
    for wait in [20, 150, 300, 450, 600, 800, 1_000] {
        let args = ["unity", "test", "--project", "game", "--version", "abc", "--out", "out"];
        let mut child = crew_command(&world, &args).stderr(Stdio::null()).spawn().unwrap();
        sleep(Duration::from_millis(wait));
        // All of it at once, as the service ends a job. The Editor goes too, unless it found another parent by then.
        let pid = child.id() as i32;
        let start = powercrew_host::process(pid).unwrap().start;
        powercrew_host::signal_family((pid, start), None, &[], libc::SIGKILL);
        child.wait().unwrap();
        let (code, says) = test(&world, "abc", &[]);
        assert_eq!((code, report(&world).unwrap().ran), (0, 1), "{says}");
        signal(editor(&world).unwrap(), libc::SIGKILL);
    }
}

#[test]
fn the_editor_keeps_a_turn_when_the_job_that_opened_it_is_over() {
    let mut world = game();
    let settings = world.root.join("h/config.toml");
    let text = fs::read_to_string(&settings).unwrap();
    fs::write(settings, text.replace("mode = \"off\"", "mode = \"queue\"")).unwrap();
    start_crew(&mut world);
    let step = || {
        let args = ["run", "--kind", "playmode", "--joins", "--", POWERCREW, "unity", "test", "--project", "."];
        let mut command = crew_command(&world, &[&args[..], &["--version", "abc", "--out", "../out"]].concat());
        let out = command.current_dir(world.path("game")).output().unwrap();
        assert_eq!(code(&out), 0, "{}", super::text(&out.stderr));
    };
    step();
    let open = editor(&world);
    let is_warm = |world: &World| {
        let jobs = world.jobs();
        jobs.len() == 1 && jobs[0].state == Doing::Warm && jobs[0].kind == "unity"
    };
    world.until("only the Editor has a turn", is_warm);
    step();
    assert_eq!(editor(&world), open, "the second one works in it");
    world.until("only the Editor has a turn", is_warm);
}
