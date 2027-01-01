//! `powercrew phone`. What goes through the door is tested next to it, in `web/tests.rs`.

use super::*;

#[test]
fn the_way_for_the_phone_is_opened_and_nobody_says_yes_for_the_owner() {
    let world = crew_world();
    world.fake("bin/tailscale", include_str!("../../support/tailscale.sh"));
    let settings = fs::read_to_string(world.root.join("h/config.toml")).unwrap();
    let port = settings.split_once("port = ").unwrap().1.lines().next().unwrap();
    let routes = || fs::read_to_string(world.root.join("bin/tailscale.routes"));
    let other = settings.replace("mac.example.ts.net", "old.example.ts.net");
    fs::write(world.root.join("h/config.toml"), &other).unwrap();
    let out = crew_command(&world, &["phone"]).output().unwrap();
    assert_eq!((code(&out), routes().is_err()), (1, true), "the name changed, and nobody was there to agree");
    assert!(text(&out.stderr).contains("Somebody has to say yes"), "{}", text(&out.stderr));
    assert_eq!(fs::read_to_string(world.root.join("h/config.toml")).unwrap(), other);

    fs::write(world.root.join("h/config.toml"), &settings).unwrap();
    let out = crew_command(&world, &["phone"]).output().unwrap();
    assert!(routes().unwrap().contains(&format!("\"http://127.0.0.1:{port}\"")));
    assert_eq!(code(&out), 1);
    assert!(text(&out.stderr).contains("powercrew service start"), "without the service there is no code");
}
