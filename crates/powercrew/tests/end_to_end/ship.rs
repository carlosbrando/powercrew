//! How it reaches a computer and leaves it: who may change what belongs to the person.

use std::os::unix::fs::{MetadataExt, chown};

use super::*;

const CHANGES: [&[&str]; 13] = [
    &["mode"],
    &["mode", "queue"],
    &["off"],
    &["connect", "shell"],
    &["disconnect", "shell"],
    &["update", "--check"],
    &["update", "--back"],
    &["uninstall", "--yes"],
    &["service", "run"],
    &["service", "install"],
    &["service", "start"],
    &["service", "stop"],
    &["service", "status"],
];

/// A home that does not belong to whoever runs this. Only root can give one away, and there is always one of root.
fn home_of_somebody_else(world: &World) -> PathBuf {
    let home = world.root.join("home");
    fs::create_dir(&home).unwrap();
    let somebody_else = fs::metadata(&home).unwrap().uid() + 1;
    if chown(&home, Some(somebody_else), None).is_ok() { home } else { "/usr".into() }
}

#[track_caller]
fn assert_refused(mut command: Command) {
    let out = command.output().unwrap();
    let said = text(&out.stderr);
    assert_eq!(code(&out), 1, "{said}");
    assert!(said.contains("Run this as yourself, without sudo"), "{said}");
}

#[test]
fn nobody_changes_the_powercrew_of_somebody_else() {
    let world = World::new("mode = \"full\"");
    let home = home_of_somebody_else(&world);
    let before = fs::read_to_string(world.root.join("h/config.toml")).unwrap();
    for args in CHANGES {
        let mut command = world.command(args);
        command.env("HOME", &home);
        assert_refused(command);
    }
    assert_eq!(fs::read_to_string(world.root.join("h/config.toml")).unwrap(), before);

    for (args, expected) in [(&["run", "--", "true"][..], 0), (&["ps"], 1), (&["why"], 1), (&["doctor"], 1)] {
        let out = world.command(args).env("HOME", &home).output().unwrap();
        let said = text(&out.stderr);
        assert!(code(&out) == expected && !said.contains("without sudo"), "{said}");
    }
}

#[test]
fn root_changes_nothing_in_its_own_home_either() {
    let world = World::new("");
    // Elsewhere there is nobody to try this with.
    if fs::metadata(&world.root).unwrap().uid() != 0 {
        return;
    }
    for args in CHANGES {
        let mut command = world.command(args);
        // Only tests pretend, and some of them run as root.
        command.env("HOME", world.root.join("work")).env_remove("POWERCREW_PRETEND");
        assert_refused(command);
    }
}
