//! The examples of what the phone and the service say to each other. The service and the page are both written against
//! them, so each has to mean the same in the types.
#![cfg(feature = "crew")]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use powercrew_core::crew::api::{Act, Done, Kept, News, No, Pair, Push, Subscription};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn folder() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/http"))
}

fn comes_out_the_same<T: Serialize + DeserializeOwned>(name: &str) {
    let text = fs::read_to_string(folder().join(name)).unwrap();
    let typed: T = serde_json::from_str(&text).unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_eq!(serde_json::to_value(typed).unwrap(), serde_json::from_str::<Value>(&text).unwrap(), "{name}");
}

#[test]
fn every_example_comes_out_as_it_went_in() {
    let files = fs::read_dir(folder()).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap());
    let mut acts = BTreeSet::new();
    for name in files {
        match name.trim_end_matches(".json") {
            "news" | "news-first-day" => comes_out_the_same::<News>(&name),
            "done" | "done-new" => comes_out_the_same::<Done>(&name),
            "no" => comes_out_the_same::<No>(&name),
            "pair" => comes_out_the_same::<Pair>(&name),
            "file" => comes_out_the_same::<Kept>(&name),
            "subscription" => comes_out_the_same::<Subscription>(&name),
            "push" => comes_out_the_same::<Push>(&name),
            act if act.starts_with("do-") => {
                comes_out_the_same::<Act>(&name);
                acts.insert(act.to_owned());
            }
            _ => panic!("nobody knows what {name} is"),
        }
    }
    assert_eq!(acts.len(), 10, "each act has an example");
}

#[test]
fn a_phone_cannot_say_more_than_it_may() {
    let once = "00000000-0000-4000-8000-000000000001";
    let reads = |act: Value| serde_json::from_value::<Act>(act).is_ok();
    assert!(
        reads(json!({"do": "say", "once": once, "request": 1, "text": "x"})),
        "the rest has a meaning when left out"
    );
    assert!(!reads(json!({"do": "say", "once": once, "request": 1, "text": "x", "folder": "/"})));
    assert!(!reads(json!({"do": "run", "once": once, "command": "x"})));
    assert!(!reads(json!({"do": "pause", "request": 1})), "without `once` it could be done twice");
}
