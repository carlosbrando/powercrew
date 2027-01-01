//! Random lives of two made-up projects, to see that no request gets stuck, lands twice or lands untested. The rule gets
//! what really happens: accounts that fill up and come back, a network that goes, a service that dies in the middle of a
//! chore, a computer that restarts, other people who push, and an owner who writes at the worst moment.
#![cfg(feature = "crew")]

#[path = "crew/life.rs"]
mod life;
#[path = "crew/promises.rs"]
mod promises;

use std::collections::BTreeSet;

use life::Life;
use powercrew_core::crew::next::{Do, World, next};
use powercrew_core::crew::note::Note;
use powercrew_core::crew::recipe::parse;
use powercrew_core::crew::request::{Request, Stage, Tries, Work};
use promises::Rule;

const BOATS: &str = r#"
version = 1
[project]
name = "Paper Boats"
[files]
guarded = ["tools/**"]
[places.unity]
unity = true
[steps.rules]
run = ["dotnet", "test"]
[steps.play-tests]
tests = "PlayMode"
place = "unity"
[steps.pictures]
run = ["tools/pictures"]
place = "unity"
when = ["Art/**"]
[steps.pond]
run = ["tools/pond"]
place = "unity"
[steps.film]
run = ["tools/film", "{out}"]
place = "unity"
when = ["Assets/**"]
[made.pond]
files = ["Assets/Pond.unity"]
from = ["Assets/Pond/**"]
by = "pond"
[request]
checks = ["rules"]
[land]
checks = ["play-tests", "pictures"]
after = ["film"]
"#;

const WORDS: &str = r#"
version = 1
[project]
name = "Word Count"
[files]
guarded = ["build.rs"]
[steps.style]
run = ["cargo", "clippy"]
[steps.tests]
run = ["cargo", "test"]
[request]
checks = ["style", "tests"]
"#;

fn lives(seed: u64, count: u64, rule: Rule) -> Result<BTreeSet<String>, String> {
    let recipes = [BOATS, WORDS].map(|text| parse(text).unwrap());
    let mut seen = BTreeSet::new();
    for life in 0..count {
        let number = seed * 1_000_000 + life;
        seen.extend(Life::new(number, rule, &recipes).live().map_err(|broken| format!("life {number}: {broken}"))?);
    }
    Ok(seen)
}

/// Everything that can happen has to happen, or these lives prove nothing.
fn check(seed: u64) {
    let seen = lives(seed, 10_000, next).unwrap_or_else(|broken| panic!("{broken}"));
    let expected = [
        ("Nothing", "Quiet Paused You After Working Rounds Account Memory Network Step Turn"),
        ("Card", "Guarded Fixes Reviews Clashes Cuts Stopped Account Machine Owner"),
        ("Tell", "GoOn SayHowItEnds Silent Overtime StepOver Failed Objections Clash Unsaved"),
        ("Round", "Work Review Chat"),
        ("Stage", "Check Land Done"),
        ("Choice", "Allow Again AsItIs WithoutIt OtherAccount Wait GiveUp"),
        (
            "How",
            "Finished Limit SignedOut Unfit TooLong Gone Network Memory Stopped Silent Overtime Restarted Cut Failed",
        ),
        ("", "Folder Clean Step Sum Make Push"),
    ];
    for (kind, names) in expected {
        for name in names.split(' ') {
            let name = format!("{kind} {name}");
            assert!(seen.contains(name.trim_start()), "{name} never came up");
        }
    }
    for name in ["the computer restarted", "a push that nobody saw", "found in main", "words that came too late"] {
        assert!(seen.contains(name), "{name} never came up");
    }
}

#[test]
fn ten_thousand_lives_keep_every_promise() {
    check(1);
}

#[test]
fn ten_thousand_other_lives_keep_every_promise() {
    check(2);
}

#[test]
fn ten_thousand_more_lives_keep_every_promise() {
    check(3);
}

/// A wrong rule is the right one that sees something else. Each of them has to be caught, and by its own promise.
fn is_caught(rule: Rule, promise: &str) {
    let broken = lives(4, 2_000, rule).err().unwrap_or_else(|| panic!("nobody saw it: {promise}"));
    assert!(broken.contains(promise), "{broken}");
}

#[test]
fn leaving_out_the_steps_of_landing_is_caught() {
    let rule = |request: &Request, world: &World| {
        let mut world = world.clone();
        world.projects.values_mut().for_each(|project| project.recipe.land.checks.clear());
        next(request, &world)
    };
    is_caught(rule, "play-tests never ran on this sum");
}

#[test]
fn hearing_words_only_while_it_works_is_caught() {
    let rule = |request: &Request, world: &World| {
        let unheard = request.unheard && matches!(request.stage, Stage::Line | Stage::Work);
        next(&Request { unheard, ..request.clone() }, world)
    };
    is_caught(rule, "unheard words come first");
}

#[test]
fn two_at_once_in_the_lane_are_caught() {
    let rule = |request: &Request, world: &World| {
        let mut world = world.clone();
        world.requests.retain(|other| other.id == request.id || other.stage != Stage::Land);
        next(request, &world)
    };
    is_caught(rule, "two requests land at the same time");
}

#[test]
fn a_sum_with_an_older_main_is_caught() {
    let rule = |request: &Request, world: &World| {
        let mut request = request.clone();
        if let Some(sum) = &mut request.sum {
            sum.main = world.projects[&request.project].main.commit.clone();
        }
        next(&request, world)
    };
    is_caught(rule, "the sum was made with another main");
}

#[test]
fn a_step_without_the_yes_of_the_owner_is_caught() {
    let rule = |request: &Request, world: &World| {
        let mut world = world.clone();
        world.projects.values_mut().for_each(|project| project.recipe.files.guarded.clear());
        next(request, &world)
    };
    is_caught(rule, "a step ran without the yes of the owner");
}

#[test]
fn a_repair_that_mends_nothing_is_caught() {
    let rule = |request: &Request, world: &World| match (next(request, world), &request.work) {
        (Do::Tell(_, Note::Failed { .. }), Work::Repair(_)) if request.stage == Stage::Land => {
            Do::Push { broken: Vec::new() }
        }
        (what, _) => what,
    };
    is_caught(rule, "a repair that mends nothing");
}

#[test]
fn asking_the_owner_too_early_is_caught() {
    let rule = |request: &Request, world: &World| {
        let tries = Tries { fixes: request.tries.fixes + 1, ..request.tries };
        next(&Request { tries, ..request.clone() }, world)
    };
    is_caught(rule, "the owner was asked too early");
}

#[test]
fn another_account_without_a_yes_is_caught() {
    let rule = |request: &Request, world: &World| next(&Request { any_account: true, ..request.clone() }, world);
    is_caught(rule, "nobody agreed to this account");
}
