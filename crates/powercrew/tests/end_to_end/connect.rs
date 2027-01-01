//! Claude Code and the shell: the hook, the shims behind it and the real processes around both.

use std::os::unix::fs::PermissionsExt;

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

#[test]
fn a_command_that_the_hook_moved_waits_for_as_long_as_it_takes() {
    let mut world = world();
    world.shim("cargo", "echo \"real cargo $*\"");
    world.start();
    let _holder = hold_the_bench(&world);
    let input = hook(&world, &[], json!({ "command": "cargo build" }), "default").unwrap();
    assert_eq!(input, json!({ "command": "cargo build", "run_in_background": true, "timeout": 7_200_000 }));

    let mut moved = Job(Some(shell(&world, SESSION, "cargo build").spawn().unwrap()));
    let other = shell(&world, "another-session", "cargo build").output().unwrap();
    assert_eq!(code(&other), 75, "{}", text(&other.stderr));
    assert!(!moved.is_over(), "it waits beyond the patience of an agent");
    fs::write(world.path("free"), "").unwrap();
    let moved = moved.end();
    assert_eq!((code(&moved), text(&moved.stdout).as_str()), (0, "real cargo build\n"), "{}", text(&moved.stderr));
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
    assert!(asks(&["--allowedTools", "Bash"], "default").is_some());
    assert!(asks(&[], "default").is_none(), "somebody may be asked about it");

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
