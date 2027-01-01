//! The recipes in `examples/` are what people copy, so they have to work.
#![cfg(feature = "crew")]

use powercrew_core::crew::recipe::{Exit, Mode, Recipe, Wrong, parse};
use powercrew_core::units::Span;

const UNITY: &str = include_str!("../../../examples/unity-game/powercrew.toml");
const RUST: &str = include_str!("../../../examples/rust-program/powercrew.toml");

fn recipes() -> [Recipe; 2] {
    [UNITY, RUST].map(|text| parse(text).unwrap_or_else(|mistake| panic!("{mistake:?}")))
}

#[test]
fn the_examples_are_read() {
    let [unity, rust] = recipes();
    assert_eq!((unity.project.name.as_str(), unity.project.play.as_deref()), ("Paper Boats", Some("iphone")));
    assert_eq!(unity.steps["play-tests"].tests, Some(Mode::PlayMode));
    assert_eq!(unity.steps["iphone"].exits[&3], Exit::Owner);
    assert!(unity.places["unity"].unity && unity.made["pond"].by == "pond");
    assert_eq!((rust.project.main.as_str(), rust.places.len()), ("main", 0));
    assert_eq!(rust.steps["tests"].limit, Some(Span(20 * 60 * 1_000)));
}

#[test]
fn a_word_that_nobody_knows_is_a_mistake_with_a_place() {
    let mistake = parse("version = 1\n[project]\nname = \"x\"\nplays = \"y\"").unwrap_err();
    assert!(matches!(mistake.what, Wrong::Toml(_)) && mistake.at.is_some_and(|at| at.start > 20), "no place");
}

/// A step that is written down for its job comes back as it was.
#[test]
fn a_step_survives_the_trip_to_its_job() {
    for recipe in recipes() {
        for (name, step) in &recipe.steps {
            let text = serde_json::to_string(step).unwrap();
            assert_eq!(serde_json::from_str::<powercrew_core::crew::recipe::Step>(&text).unwrap(), *step, "{name}");
        }
    }
}

#[test]
#[ignore = "waits for `Recipe::check`"]
fn every_name_in_the_examples_exists() {
    for recipe in recipes() {
        assert_eq!(recipe.check(), Ok(()));
    }
}
