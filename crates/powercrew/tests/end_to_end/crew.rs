//! The service with the crew on, and stand-ins for the programs that it starts. Each of them does one good thing.

#[path = "crew/rounds.rs"]
mod rounds;
#[path = "crew/setup.rs"]
mod setup;
#[path = "crew/steps.rs"]
mod steps;
#[path = "crew/unity.rs"]
mod unity;
#[path = "crew/web.rs"]
mod web;
#[path = "crew/whole.rs"]
mod whole;

use std::net::TcpListener;

use serde_json::Value;

use super::*;

const SESSION: &str = "00000000-0000-4000-8000-0000000000aa";

/// A computer with the stand-ins, and with the crew on as soon as the service starts.
fn crew_world() -> World {
    let world = World::new("");
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let settings = format!(
        "mode = \"queue\"\n[limits]\ndisk_floor = \"1MB\"\nagents = 8\n\
         [crew]\non = true\nport = {port}\nfolder = {:?}\naddress = \"https://mac.example.ts.net\"\n",
        world.root.join("crew")
    );
    fs::write(world.root.join("h/config.toml"), settings).unwrap();
    fs::create_dir(world.root.join("home")).unwrap();
    fs::create_dir(world.root.join("h/jobs")).unwrap();
    world.fake("bin/claude", include_str!("../support/claude.sh"));
    world.fake("bin/codex", include_str!("../support/codex.sh"));
    world.fake("bin/gh", include_str!("../support/gh.sh"));
    world.fake("bin/unity", include_str!("../support/unity.sh"));
    world
}

/// Like `World::command`, with a home for the programs that look for one.
fn crew_command(world: &World, args: &[&str]) -> Command {
    let mut command = world.command(args);
    command.env("HOME", world.root.join("home"));
    command
}

fn start_crew(world: &mut World) {
    let log = fs::OpenOptions::new().create(true).append(true).open(world.root.join("h/service.log")).unwrap();
    let mut service = crew_command(world, &["service", "run"]);
    world.service = Some(service.stdout(Stdio::null()).stderr(log).spawn().unwrap());
    world.until("the service answers", |world| world.look().is_some());
}

/// One round in the folder `work`, as the crew starts it. What the agent said, one value per line.
fn round(world: &World, name: &str, message: &str, agent: &[&str]) -> Vec<Value> {
    let mut command = crew_command(world, &[&["run", "--record", name, "--kind", "agent", "--"], agent].concat());
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    writeln!(child.stdin.take().unwrap(), "{message}").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    text(&out.stdout).lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

#[test]
fn the_service_starts_with_the_crew_on() {
    let mut world = crew_world();
    start_crew(&mut world);
    assert!(!world.log().contains("mistake"), "{}", world.log());
}

#[test]
fn claude_does_a_round_and_goes_on_with_the_conversation() {
    let mut world = crew_world();
    start_crew(&mut world);
    fs::write(world.root.join("bin/claude.does"), "echo did >> does").unwrap();
    for (name, flag) in [("job-round-1", "--session-id"), ("job-round-2", "--resume")] {
        let said = round(&world, name, "{\"uuid\":\"made-up\"}", &["claude", "-p", flag, SESSION]);
        assert_eq!((&said[0]["session_id"], &said[0]["apiKeySource"]), (&SESSION.into(), &"none".into()));
        let end = said.last().unwrap();
        assert_eq!((&end["type"], &end["is_error"]), (&"result".into(), &false.into()));
    }
    assert_eq!(fs::read_to_string(world.path("boat.txt")).unwrap(), "floats\nfloats\n");
    assert_eq!(fs::read_to_string(world.path("does")).unwrap(), "did\ndid\n");
    let talks = fs::read_dir(world.root.join("home/.claude/projects")).unwrap().next().unwrap().unwrap().path();
    let talk = fs::read_to_string(talks.join(format!("{SESSION}.jsonl"))).unwrap();
    assert_eq!(talk.matches("made-up").count(), 2);
}

#[test]
fn codex_does_a_round_and_goes_on_with_the_conversation() {
    let mut world = crew_world();
    start_crew(&mut world);
    let said = round(&world, "job-round-1", "Make it float", &["codex", "exec", "--json", "-"]);
    let session = said[0]["thread_id"].as_str().unwrap();
    let said = round(&world, "job-round-2", "More", &["codex", "exec", "--json", "resume", session, "-"]);
    assert_eq!((&said[0]["thread_id"], &said.last().unwrap()["type"]), (&session.into(), &"turn.completed".into()));
}

#[test]
fn gh_opens_a_pull_request() {
    let world = crew_world();
    let mut gh = world.program(&world.root.join("bin/gh"), &["pr", "create", "--head", "powercrew/12"]);
    assert!(text(&gh.output().unwrap().stdout).ends_with("/pull/87\n"));
    assert!(fs::read_to_string(world.root.join("bin/gh.asked")).unwrap().contains("powercrew/12"));
}

#[test]
fn unity_tests_the_code_that_it_compiled() {
    let world = crew_world();
    let unity = |args: &[&str]| code(&world.program(&world.root.join("bin/unity"), args).output().unwrap());
    let test = || unity(&["test", ".", "--results", "results.xml"]);
    fs::write(world.path("Boat.cs"), "class Boat {}").unwrap();
    assert_eq!((unity(&["open", "."]), test()), (0, 0));
    assert!(fs::read_to_string(world.path("results.xml")).unwrap().contains("Boats.Float"));
    fs::write(world.path("Boat.cs"), "class Boat { int speed; }").unwrap();
    assert_eq!((test(), unity(&["recompile"]), test()), (17, 0, 0));
}
