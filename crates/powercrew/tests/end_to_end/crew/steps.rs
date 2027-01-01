//! Steps of a recipe.

use serde_json::json;

use super::*;

/// Writes a step of the folder `work` down and starts its job, as the crew does.
fn step(world: &World, script: &str, options: &[&str]) -> Job {
    let run = json!({
        "id": 1, "attempt": 1, "request": 12,
        "key": { "name": "bake", "args": {}, "tree": "t1", "tests": [] },
        "step": { "run": ["/bin/sh", "-c", script, "{out}"] },
        "tests": {}, "spot": { "request": world.root.join("work") },
        "from": "c0", "to": { "commit": "c1", "tree": "t1" }, "writes": ["scene"], "priority": "request",
    });
    let file = world.root.join("h/crew/steps/1-1/run.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::create_dir_all(world.root.join("h/jobs")).unwrap();
    fs::write(&file, run.to_string()).unwrap();
    let start = ["run", "--record", "job-step-1-1", "--wait", "forever", "--quiet"];
    let command = ["--", POWERCREW, "step", file.to_str().unwrap()];
    let mut command = crew_command(world, &[&start[..], options, &command].concat());
    Job(Some(command.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap()))
}

fn result(world: &World) -> Value {
    let text = fs::read_to_string(world.root.join("h/crew/steps/1-1/result.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn a_step_that_runs_again_after_an_emergency_has_nothing_of_the_first_time() {
    let world = World::started("mode = \"full\"");
    fs::create_dir(world.root.join("home")).unwrap();
    let script = "echo x >> runs; echo $(wc -l < runs) > \"$0/picture-$(echo $(wc -l < runs))\"; echo $0 > scene; \
                  [ $(wc -l < runs) -gt 1 ] || { echo $$ > me.pid; sleep 60; }";
    let job = step(&world, script, &["--kind", "slow"]);
    world.until("it runs and was seen", |world| {
        world.path("me.pid").exists() && world.jobs().iter().any(|job| job.used > 0)
    });
    assert!(world.root.join("h/crew/steps/1-1/out/picture-1").exists());
    world.memory(VERY_SHORT);
    world.until("it is in line again", |world| world.jobs().iter().any(|job| job.state == Doing::Waiting));
    world.memory(CALM);
    let out = job.end();
    assert_eq!(code(&out), 0, "{}", text(&out.stderr));
    assert_eq!(result(&world)["state"], "ok");
    let pictures = fs::read_dir(world.root.join("h/crew/steps/1-1/out")).unwrap();
    let pictures: Vec<_> = pictures.map(|picture| picture.unwrap().file_name()).collect();
    assert_eq!(pictures, ["picture-2"]);
    assert!(world.root.join("h/crew/steps/1-1/written/scene").exists());
}

#[test]
fn a_step_goes_on_when_the_service_is_killed() {
    let mut world = World::started("mode = \"queue\"");
    fs::create_dir(world.root.join("home")).unwrap();
    let job = step(&world, "echo > begun; until [ -e go ]; do sleep 0.05; done; echo > scene; echo late; exit 4", &[]);
    world.until("it runs", |world| world.path("begun").exists());
    world.kill_service();
    fs::write(world.path("go"), "").unwrap();
    assert_eq!(code(&job.end()), 1);
    let result = result(&world);
    assert_eq!((&result["state"], &result["note"]), (&"fix".into(), &"late".into()));
}
