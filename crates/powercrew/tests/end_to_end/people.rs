//! What people read has to be true, and what it tells them to do has to help.

use super::*;

/// The folder of a person, where the program is in its usual place.
fn with_person(world: &World) -> PathBuf {
    let user = world.root.join("user");
    fs::create_dir_all(user.join(".powercrew/bin")).unwrap();
    symlink(POWERCREW, user.join(".powercrew/bin/powercrew")).unwrap();
    user
}

fn doctor(world: &World, user: &Path, lang: &str) -> String {
    let mut doctor = world.command(&["doctor"]);
    let out = doctor.env("HOME", user).env("SHELL", "/bin/bash").env("POWERCREW_LANG", lang).output().unwrap();
    text(&out.stdout)
}

/// Takes the memory for the test of the brake in `docs/aceite.md`, with a counter in the place of the memory. Says how
/// many times it would have taken 1 GB.
fn fill(world: &World, user: &Path) -> usize {
    const TAKES_MEMORY: &str = "for (1..4) { my $x; read R, $x, 1<<28; push @m, $x }";
    let guide = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/aceite.md")).unwrap();
    let start = guide.find("perl -e '").expect("the guide has the command");
    let command = guide[start..].split("\n```").next().unwrap();
    assert!(command.contains(TAKES_MEMORY), "{command}");
    let command =
        command.replace(TAKES_MEMORY, "print \"1 GB\\n\";").replace("sleep 120", "1").replace("sleep 1 ", "1 ");
    assert!(!command.contains("<<") && !command.contains("sleep"), "{command}");
    // A terminal that does not find `powercrew` by its name, as after a normal installation.
    let mut shell = world.program(Path::new("/bin/sh"), &["-c", &command]);
    let out = shell.env("HOME", user).env("PATH", "/usr/bin:/bin").output().unwrap();
    text(&out.stdout).lines().count()
}

#[test]
fn filling_the_memory_stops_by_itself_whatever_happens() {
    let mut world = World::started("mode = \"queue\"");
    let user = with_person(&world);
    assert_eq!(fill(&world, &user), 64, "while it is green");
    world.memory(VERY_SHORT);
    world.until("it is orange", |world| world.look().unwrap().color >= Color::Orange);
    assert_eq!(fill(&world, &user), 0);
    world.memory(CALM);
    world.kill_service();
    assert_eq!(fill(&world, &user), 0, "nobody says how the memory is");
    fs::remove_file(user.join(".powercrew/bin/powercrew")).unwrap();
    assert_eq!(fill(&world, &user), 0, "there is nobody to ask");
}

#[test]
fn a_mistake_in_the_settings_does_not_change_what_is_said_about_the_service() {
    let world = World::started("mode = \"full\"");
    let user = with_person(&world);
    let file = world.root.join("h/config.toml");
    let text_of_file = fs::read_to_string(&file).unwrap();
    fs::write(&file, text_of_file.replace("disk_floor", "disk_flor")).unwrap();
    world.until("the service noticed", |world| world.log().contains("the settings stay as they were"));
    let out = world.command(&["ps"]).output().unwrap();
    assert!(text(&out.stdout).contains("full: heavy work waits"), "{}", text(&out.stdout));
    assert!(text(&out.stderr).contains("a service that is running keeps what it had"), "{}", text(&out.stderr));
    let said = doctor(&world, &user, "en");
    assert!(said.contains("Mode `full`: heavy work waits its turn"), "{said}");
    assert!(!said.contains("mode observe") && !said.contains("starting settings are in use"), "{said}");
}

#[test]
fn doctor_and_ps_say_the_same_about_what_is_free() {
    let world = World::started("mode = \"queue\"");
    let user = with_person(&world);
    world.memory("24GB 10GB 80 0");
    let claude = world.shim("claude", "echo $$ > claude.pid; exec sleep 60");
    let mut agent = world.program(&claude, &[]).spawn().unwrap();
    world.until("the agent is counted", |world| world.jobs().iter().any(|job| job.agent && job.used > 0));
    let _job = world.job(&["--kind", "slow"], "echo $$ > me.pid; exec sleep 60");
    world.until("a job runs", |world| world.jobs().len() == 2);
    world.until("the background settles", |world| world.look().unwrap().background > 9 * GB);
    let (ps, doctor) = (text(&world.command(&["ps"]).output().unwrap().stdout), doctor(&world, &user, "en"));
    let free = ps.split(" for jobs").next().unwrap().rsplit("· ").next().unwrap();
    assert!(doctor.contains(&format!("{free} are free now")), "{ps}\n{doctor}");
    signal(agent.id() as i32, libc::SIGKILL);
    agent.wait().unwrap();
}

#[test]
fn a_service_that_is_stuck_is_not_called_stopped() {
    let world = World::started("mode = \"full\"");
    let service = world.service.as_ref().unwrap().id() as i32;
    signal(service, libc::SIGSTOP);
    let out = world.command(&["mode"]).output().unwrap();
    signal(service, libc::SIGCONT);
    assert!(text(&out.stdout).starts_with("full: "));
    assert!(text(&out.stderr).contains("the service does not answer"), "{}", text(&out.stderr));
}

#[test]
fn stopping_a_step_says_that_the_whole_script_ends() {
    let world = World::started("mode = \"queue\"");
    let script = format!("{POWERCREW} run --kind slow -- sh -c 'echo $$ > me.pid; exec sleep 60'; echo > rest");
    let job = world.job(&[], &script);
    world.until("the step runs", |world| world.path("me.pid").exists() && world.jobs().len() == 2);
    let out = world.command(&["stop", "2"]).output().unwrap();
    assert_eq!(text(&out.stdout), "ending job 1 and everything it started, job 2 included\n");
    assert_eq!(code(&job.end()), 130);
    assert!(!world.path("rest").exists());
}

#[test]
fn what_was_typed_wrong_is_said_in_the_language_of_the_owner() {
    let world = World::new("language = \"pt\"");
    let long = world.root.join("x".repeat(100));
    let wrong = |args: &[&str], home: &Path| {
        let mut command = world.command(args);
        let out = command.env("POWERCREW_HOME", home).env("POWERCREW_LANG", "").env("LANG", "pt_BR.UTF-8").output();
        text(&out.unwrap().stderr)
    };
    let home = world.root.join("h");
    for (args, home, said) in [
        (&["run", "--memory", "8 gigas", "--", "true"][..], &*home, "isto não é um tamanho; escreva como \"8GB\""),
        (&["run", "--wait", "logo", "--", "true"], &home, "isto não é um tempo; escreva como \"90s\""),
        (&["run", "--priority", "alta", "--", "true"], &home, "use um destes: owner, preview"),
        (&["wait", "job 5"], &home, "`job 5` não é o nome de um trabalho"),
        (&["ps"], Path::new("h"), "precisa ser um caminho completo"),
        (&["ps"], &long, "é longo demais; ponha um mais curto em POWERCREW_HOME"),
    ] {
        let out = wrong(args, home);
        assert!(out.contains(said), "{args:?}: {out}");
    }
}

#[test]
fn an_editor_is_in_use_while_somebody_works_in_it() {
    let (world, cli) = with_warm_editor("");
    let says = |what: &str| text(&world.command(&["ps"]).output().unwrap().stdout).contains(what);
    world.until("nobody works in it", |_| says("idle for") && says("closes by itself"));
    world.command(&["mode", "observe"]).output().unwrap();
    assert!(says("idle for") && !says("closes by itself"), "nothing is closed in this mode");
    let mut wait = world.program(&cli, &["job", "wait", "7"]).spawn().unwrap();
    world.until("somebody works in it", |_| says("in use"));
    while wait.try_wait().unwrap().is_none() {
        assert!(says("in use") || wait.try_wait().unwrap().is_some());
        sleep(Duration::from_millis(200));
    }
    signal(pid_in(&world.path("unity.pid")).unwrap(), libc::SIGTERM);
}
