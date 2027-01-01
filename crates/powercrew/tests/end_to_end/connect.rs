//! Claude Code and the shell: the hook, the shims behind it and the real processes around both.

use std::os::unix::fs::PermissionsExt;
use std::time::SystemTime;

use serde_json::{Value, json};

use super::*;

const SESSION: &str = "0a1b-2c3d";

/// A computer where Cargo needs `bench`, and where agents are impatient, so that no test waits for long.
fn world() -> World {
    let world = World::new("mode = \"queue\"\n[kinds.cargo]\nneeds = [\"bench\"]");
    let settings = fs::read_to_string(world.root.join("h/config.toml")).unwrap();
    fs::write(world.root.join("h/config.toml"), settings.replace("[waits]", "[waits]\nagent = \"1s\"")).unwrap();
    fs::create_dir(world.root.join("nobody")).unwrap();
    fs::create_dir(world.root.join("h/bin")).unwrap();
    symlink(POWERCREW, world.root.join("h/bin/powercrew")).unwrap();
    world.fake("bin/claude", &format!("exec {POWERCREW} hook claude"));
    world
}

/// What the hook answers about this call to a Claude Code that was started with these words.
fn hook(world: &World, words: &[&str], tool_input: Value, mode: &str) -> Option<Value> {
    let call = json!({
        "session_id": SESSION, "cwd": world.root.join("work"), "permission_mode": mode, "tool_name": "Bash",
        "tool_input": tool_input
    });
    let mut command = world.program(&world.root.join("bin/claude"), words);
    for name in ["CLAUDE_CONFIG_DIR", "CLAUDE_PROJECT_DIR", "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS"] {
        command.env_remove(name);
    }
    let nobody = world.root.join("nobody");
    command.env("HOME", &nobody).env("CLAUDE_CODE_MANAGED_SETTINGS_PATH", &nobody).env("PATH", path(world));
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(call.to_string().as_bytes()).unwrap();
    let said = text(&child.wait_with_output().unwrap().stdout);
    let answer: Value = serde_json::from_str(&said).ok()?;
    Some(answer["hookSpecificOutput"]["updatedInput"].clone())
}

/// Takes `bench` until there is a file called `free`.
fn hold_the_bench(world: &World) -> Job {
    let job = world.job(&["--kind", "slow"], "echo > held; while [ ! -e free ]; do sleep 0.05; done");
    world.until("the bench is taken", |world| world.path("held").exists());
    job
}

/// With the shims first, as in a terminal.
fn path(world: &World) -> String {
    format!("{}:/usr/bin:/bin", world.root.join("h/shims").display())
}

/// What a shell of Claude Code does with a line.
fn shell(world: &World, session: &str, line: &str) -> Command {
    let mut command = world.program(Path::new("/bin/sh"), &["-c", line]);
    command.env("PATH", path(world)).env("CLAUDECODE", "1").env("CLAUDE_CODE_SESSION_ID", session);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command
}

/// Runs it to the end, which has to come soon.
fn soon(mut command: Command) -> Output {
    let mut job = Job(Some(command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()));
    let start = Instant::now();
    while !job.is_over() {
        assert!(start.elapsed() < Duration::from_secs(20), "it does not end: {command:?}");
        sleep(Duration::from_millis(20));
    }
    job.end()
}

/// The person was away when Claude Code asked about the command.
fn three_hours_pass(world: &World) {
    for mark in fs::read_dir(world.root.join("h/sessions")).unwrap() {
        let mark = fs::File::open(mark.unwrap().path()).unwrap();
        mark.set_modified(SystemTime::now() - Duration::from_secs(3 * 60 * 60)).unwrap();
    }
}

#[test]
fn a_command_that_the_hook_moved_waits_for_as_long_as_it_takes() {
    let mut world = world();
    world.shim("cargo", "echo \"real cargo $*\"");
    world.start();
    let _holder = hold_the_bench(&world);
    let input = hook(&world, &[], json!({ "command": "cargo build" }), "default").unwrap();
    assert_eq!(input, json!({ "command": "cargo build", "run_in_background": true, "timeout": 7_200_000 }));

    three_hours_pass(&world);
    let give_up = |session: &str, line: &str| {
        let out = soon(shell(&world, session, line));
        assert_eq!(code(&out), 75, "{line}: {}", text(&out.stderr));
    };
    give_up("another-session", "cargo build");
    give_up(SESSION, "cargo test");
    let mut moved = Job(Some(shell(&world, SESSION, "cargo build").spawn().unwrap()));
    world.until("it took its mark", |world| fs::read_dir(world.root.join("h/sessions")).unwrap().count() == 0);
    give_up(SESSION, "cargo build");
    assert!(!moved.is_over(), "it waits beyond the patience of an agent");
    fs::write(world.path("free"), "").unwrap();
    let moved = moved.end();
    assert_eq!((code(&moved), text(&moved.stdout).as_str()), (0, "real cargo build\n"), "{}", text(&moved.stderr));
}

#[test]
fn what_a_moved_command_starts_is_as_patient_as_it() {
    let mut world = world();
    world.shim("cargo", "echo \"real cargo $*\"");
    world.shim("dotnet", "cargo build");
    world.shim("swift", "CLAUDE_CODE_SESSION_ID=inner cargo build");
    world.start();
    let _holder = hold_the_bench(&world);
    for line in ["dotnet test", "swift build"] {
        hook(&world, &[], json!({ "command": line }), "default").unwrap();
    }
    three_hours_pass(&world);
    // The computer may have a real one of both.
    let ours = format!("{}:{}:/usr/bin:/bin", world.root.join("h/shims").display(), world.root.join("bin").display());
    let typed = |line: &str| {
        let mut command = shell(&world, SESSION, line);
        command.env("PATH", &ours);
        command
    };
    assert_eq!(code(&soon(typed("swift build"))), 75, "somebody looks at what another agent starts");
    let mut moved = Job(Some(typed("dotnet test").spawn().unwrap()));
    world.until("the step waits", |world| world.jobs().iter().any(|job| job.state == Doing::Waiting));
    sleep(Duration::from_secs(2));
    assert!(!moved.is_over(), "the step gave up");
    fs::write(world.path("free"), "").unwrap();
    let moved = moved.end();
    assert_eq!((code(&moved), text(&moved.stdout).as_str()), (0, "real cargo build\n"), "{}", text(&moved.stderr));
}

#[test]
fn an_empty_entry_in_path_is_the_current_folder() {
    let mut world = world();
    world.shim("cargo", "echo elsewhere");
    world.fake("work/cargo", "echo \"here $*\"");
    world.start();
    for path in [format!("{}::/usr/bin:/bin", world.root.join("h/shims").display()), format!("{}:", path(&world))] {
        for line in ["cargo --version", "cargo build"] {
            let mut command = shell(&world, SESSION, line);
            command.env("PATH", &path);
            let out = soon(command);
            assert_eq!(text(&out.stdout), format!("here{}\n", &line[5..]), "{path}: {}", text(&out.stderr));
        }
    }
}

/// The disk of a Mac finds the link `blender` when asked for `Blender`. Elsewhere a second link does the same.
#[test]
fn a_link_works_whatever_the_capital_letters() {
    let mut world = world();
    world.shim("cargo", "echo \"real cargo $*\"");
    let real = world.fake("Apps/Blender", "echo \"real $*\"");
    fs::write(world.root.join("h/programs.toml"), format!("blender = {real:?}\n")).unwrap();
    for name in ["blender", "Blender", "CARGO"] {
        let _ = symlink(POWERCREW, world.root.join("h/shims").join(name));
    }
    world.start();
    let apps = format!("{}:{}", path(&world), world.root.join("Apps").display());
    for path in [path(&world), apps] {
        for name in
            ["blender", "Blender", &format!("{POWERCREW} run -- Blender"), &format!("{POWERCREW} run -- blender")]
        {
            let mut command = shell(&world, SESSION, &format!("{name} -b hut.blend -a"));
            command.env("PATH", &path);
            let out = soon(command);
            let said = (code(&out), text(&out.stdout));
            assert_eq!(said, (0, "real -b hut.blend -a\n".to_owned()), "{name}: {}", text(&out.stderr));
        }
    }
    let _holder = hold_the_bench(&world);
    let path = format!("{}:{}", path(&world), world.root.join("bin").display());
    let mut command = shell(&world, SESSION, "CARGO build");
    command.env("PATH", path);
    assert_eq!(code(&soon(command)), 75, "it is as heavy as `cargo build`");
}

#[test]
fn a_declared_command_without_a_path_is_left_to_the_shell() {
    let world = world();
    fs::write(world.path("powercrew.toml"), "[kinds.bake]\ncommands = [\"touch hut\", \"tools/bake\"]\n").unwrap();
    let ask = |line: &str| hook(&world, &[], json!({ "command": line }), "bypassPermissions");
    assert_eq!(ask("touch hut"), None, "it may be an alias or a function");
    let command = ask("tools/bake hut").unwrap()["command"].as_str().unwrap().to_owned();
    assert!(command.ends_with("powercrew run -- tools/bake hut"), "{command}");
}

#[test]
fn work_behind_an_ampersand_never_gives_up_in_silence() {
    let mut world = world();
    world.shim("cargo", "echo \"real cargo $*\"");
    world.start();
    let _holder = hold_the_bench(&world);
    let line = "(cargo build > build.log 2>&1 && echo built > done.txt) & echo started; wait";
    assert_eq!(hook(&world, &[], json!({ "command": line }), "default"), None, "the line stays as it is");
    let mut started = Job(Some(shell(&world, SESSION, line).spawn().unwrap()));
    sleep(Duration::from_secs(2));
    assert!(!started.is_over(), "{}", fs::read_to_string(world.path("build.log")).unwrap_or_default());
    fs::write(world.path("free"), "").unwrap();
    assert_eq!(text(&started.end().stdout), "started\n");
    assert!(world.path("done.txt").exists());
}

#[test]
fn a_program_called_by_its_path_goes_through_the_line_unless_a_rule_speaks_of_it() {
    let world = world();
    let blender = world.root.join("Blender.app/Contents/MacOS/Blender").display().to_string();
    let render = format!("{blender} -b hut.blend -a");
    let asks = |words: &[&str], mode: &str| {
        let input = hook(&world, words, json!({ "command": render }), mode)?;
        input["command"].as_str().unwrap().contains(" run -- ").then_some(())
    };
    assert!(asks(&["--dangerously-skip-permissions"], "bypassPermissions").is_some());
    assert!(asks(&[], "default").is_none(), "somebody may be asked about it");
    assert!(asks(&["--allowedTools", "Bash"], "default").is_none());

    let rule = format!("Bash({blender}:*)");
    let settings = json!({ "permissions": { "deny": [rule] } }).to_string();
    let file = world.root.join("nobody/mine.json").display().to_string();
    fs::write(&file, &settings).unwrap();
    for words in [
        vec!["--disallowedTools".to_owned(), rule.clone()],
        vec!["--disallowed-tools".to_owned(), "Edit".to_owned(), format!("Read,{rule}")],
        vec![format!("--disallowedTools={rule}")],
        vec!["--allowed-tools".to_owned(), rule.clone()],
        vec!["--settings".to_owned(), settings.clone()],
        vec![format!("--managed-settings={settings}")],
        vec!["--settings".to_owned(), file],
        vec!["--settings".to_owned(), "missing.json".to_owned()],
        vec!["--bg-spare".to_owned(), "x.sock".to_owned()],
    ] {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        assert!(asks(&words, "bypassPermissions").is_none(), "{words:?}");
    }
}

#[test]
fn work_that_the_owner_called_light_never_waits() {
    let mut world = world();
    let settings = fs::read_to_string(world.root.join("h/config.toml")).unwrap();
    let light = format!("{settings}[kinds.bake]\nheavy = false\ncommands = [\"./bake\"]\n");
    fs::write(world.root.join("h/config.toml"), light).unwrap();
    world.memory(VERY_SHORT);
    world.start();
    fs::write(world.path("bake"), "#!/bin/sh\necho baked\n").unwrap();
    fs::set_permissions(world.path("bake"), fs::Permissions::from_mode(0o755)).unwrap();
    let out = world.run(&["--wait", "1s", "--", "./bake"]);
    assert_eq!((code(&out), text(&out.stdout).as_str()), (0, "baked\n"), "{}", text(&out.stderr));
}

#[test]
fn what_is_said_about_waiting_is_what_happens() {
    let mut world = world();
    world.start();
    let user = world.root.join("user");
    fs::create_dir_all(user.join(".claude")).unwrap();
    let cargo = world.fake("tools/cargo", "true");
    let paths = format!("export PATH=\"{}:$PATH\"\n", cargo.parent().unwrap().display());
    fs::write(user.join(".bash_profile"), paths).unwrap();
    let ask = |args: &[&str]| {
        let mut command = world.command(args);
        command.env("HOME", &user).env("SHELL", "/bin/bash").env_remove("CLAUDE_CONFIG_DIR");
        text(&command.output().unwrap().stdout)
    };
    fs::write(world.root.join("h/config.toml"), "mode = \"quoue\"").unwrap();
    let said = ask(&["connect", "claude"]);
    assert!(world.root.join("h/shims/cargo").exists() && !said.contains("nothing waits"), "{said}");
    assert!(ask(&["doctor"]).contains("Claude Code sends heavy commands through Powercrew"));
    ask(&["disconnect", "shell"]);
    let said = ask(&["doctor"]);
    assert!(said.contains("no command has a link, so its heavy work does not wait"), "{said}");
}
