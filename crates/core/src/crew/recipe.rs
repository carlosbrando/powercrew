//! `powercrew.toml` of a project: what can be run, where, and what has to be fine before something lands.
#![expect(clippy::todo, unused_variables, reason = "patterns, arguments and checks are still to be written")]

use std::collections::BTreeMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::Change;
use crate::kinds::KindSettings;
use crate::units::Span;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub version: u32,
    pub project: About,
    #[serde(default)]
    pub files: Files,
    #[serde(default)]
    pub places: BTreeMap<String, Place>,
    #[serde(default)]
    pub steps: BTreeMap<String, Step>,
    #[serde(default)]
    pub made: BTreeMap<String, Made>,
    #[serde(default)]
    pub tests: Tests,
    #[serde(default)]
    pub request: InRequest,
    #[serde(default)]
    pub land: Land,
    /// The same as without the crew.
    #[serde(default)]
    pub kinds: BTreeMap<String, KindSettings>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct About {
    pub name: String,
    #[serde(default = "main")]
    pub main: String,
    /// The step behind the button that puts the game on the phone.
    pub play: Option<String>,
}

fn main() -> String {
    "main".to_owned()
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Files {
    /// Patterns. A change to one of them runs nothing before the owner agrees.
    pub guarded: Vec<String>,
}

/// A folder of the project that is kept and moved from version to version.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Place {
    /// Unity is open there, with this version compiled.
    pub unity: bool,
    pub editor: Editor,
    /// Patterns of the large files to fetch. All others stay as small pointers.
    pub large: Vec<String>,
    /// What to leave alone when the version changes.
    pub keep: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Editor {
    /// One Editor stays open from step to step.
    #[default]
    Warm,
    /// Each step opens its own.
    Cold,
}

/// It has either `run` or `tests`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Step {
    /// What it is, in a few words, for the agent and for the owner.
    pub says: String,
    /// The program and its arguments. See `fill`.
    pub run: Vec<String>,
    /// The tests of Unity of this mode.
    pub tests: Option<Mode>,
    /// Without one it runs in the folder of the request, or in a light one with the version that is asked for.
    pub place: Option<String>,
    /// The kind of work for the line. Without it, the program tells.
    pub kind: Option<String>,
    /// Agents may call it.
    pub agents: bool,
    /// The arguments that an agent may give, each with the letters that it can have: one class of letters and a plus, as
    /// in `[A-Za-z0-9_.]+`. Nothing else is a pattern. A step with `tests` has at most `only`, the name of one test.
    pub args: BTreeMap<String, String>,
    pub limit: Option<Span>,
    /// Patterns. It only runs for a change that touches one of them. Empty: always.
    pub when: Vec<String>,
    /// Patterns of names in `{out}` that the owner gets to see.
    pub shows: Vec<String>,
    /// Files of the project that it writes and that have to be saved.
    pub commits: Vec<String>,
    /// What its exit codes mean. Without it, 0 is fine, 75 is the computer and all others are the change.
    pub exits: BTreeMap<i32, Exit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    PlayMode,
    EditMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exit {
    Fix,
    Machine,
    Owner,
}

/// Files that a step writes from others. When two requests change them, they are not joined but written again.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Made {
    pub files: Vec<String>,
    pub from: Vec<String>,
    /// The step that writes them.
    pub by: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tests {
    /// A program that prints the names of the tests for a change, one per line. Without it, all run.
    pub choose: Vec<String>,
    /// Categories that never run.
    pub skip: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InRequest {
    /// Steps that run on the request alone, and again on the sum.
    pub checks: Vec<String>,
    /// Hosts that the commands of an agent may reach.
    pub hosts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Land {
    /// Steps that run on the sum only.
    pub checks: Vec<String>,
    /// Steps that run when it has landed. They stop nothing.
    pub after: Vec<String>,
}

/// A mistake in the file, without the words of the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Mistake {
    /// Where it is, in bytes, if somebody knows.
    pub at: Option<Range<usize>>,
    pub what: Wrong,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Wrong {
    /// What the parser says, in English.
    Toml(String),
    /// The `version` is not 1.
    Version(u32),
    /// Something names a step or a place that is not there.
    NoStep(String),
    NoPlace(String),
    /// This step has neither `run` nor `tests`, or both.
    NothingToRun(String),
    /// A step with `tests` is not in a place of Unity.
    NotInUnity(String),
    /// This is not a pattern of letters for an argument, or `run` has a `{word}` that nobody fills.
    Argument(String),
}

pub fn parse(text: &str) -> Result<Recipe, Mistake> {
    toml::from_str(text).map_err(|error| Mistake { at: error.span(), what: Wrong::Toml(error.message().to_owned()) })
}

/// What goes into the `{words}` of a step.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Values {
    /// `{out}`, `{request}`, `{from}` and `{to}`.
    pub own: BTreeMap<String, String>,
    /// What an agent gave. They have to fit the patterns of the step.
    pub args: BTreeMap<String, String>,
}

/// An argument that was not taken, by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The step has no such argument.
    Unknown(String),
    Missing(String),
    /// It is empty, starts with `-` or has a letter that its pattern does not allow.
    Letters(String),
}

/// The words of a command with their `{words}` filled in. A value fills a part of one word and never makes a new one.
pub fn fill(words: &[String], patterns: &BTreeMap<String, String>, values: &Values) -> Result<Vec<String>, Refused> {
    todo!()
}

/// Whether a path of the project fits a pattern. `*` is any part of one name, `**` any number of folders, and a pattern
/// that ends with `/` is all that is in that folder. Capital letters count.
pub fn matches(pattern: &str, path: &str) -> bool {
    let pattern = if pattern.ends_with('/') { format!("{pattern}**") } else { pattern.to_owned() };
    let (pattern, path): (Vec<&str>, Vec<&str>) = (pattern.split('/').collect(), path.split('/').collect());
    fits_folders(&pattern, &path)
}

fn fits_folders(pattern: &[&str], path: &[&str]) -> bool {
    match pattern {
        [] => path.is_empty(),
        ["**"] => !path.is_empty(),
        ["**", rest @ ..] => (0..=path.len()).any(|skipped| fits_folders(rest, &path[skipped..])),
        [name, rest @ ..] => {
            path.split_first().is_some_and(|(first, inner)| fits(name, first) && fits_folders(rest, inner))
        }
    }
}

fn fits(pattern: &str, name: &str) -> bool {
    let Some((before, after)) = pattern.split_once('*') else { return pattern == name };
    let ends = |left: &str| left.char_indices().map(|(at, _)| at).chain([left.len()]).collect::<Vec<_>>();
    name.strip_prefix(before).is_some_and(|left| ends(left).into_iter().any(|at| fits(after, &left[at..])))
}

impl Recipe {
    /// What the parser cannot see: every step and place that is named exists, each step has one thing to run, and all
    /// patterns can be used.
    pub fn check(&self) -> Result<(), Mistake> {
        todo!()
    }

    /// Those of the steps in `list` that count for a change, in their order.
    pub fn steps_for<'a>(&self, list: &'a [String], changed: &[Change]) -> Vec<&'a str> {
        let counts = |name: &&'a String| {
            self.steps.get(*name).is_some_and(|step| step.when.is_empty() || touches(&step.when, changed))
        };
        list.iter().filter(counts).map(String::as_str).collect()
    }

    /// The guarded files of a change with their content, one per line. `None` when it touches none. The same text means the
    /// same content, so a yes of the owner counts for exactly that.
    pub fn guard(&self, changed: &[Change]) -> Option<String> {
        let guarded = changed.iter().filter(|change| touches(&self.files.guarded, std::slice::from_ref(change)));
        let lines: Vec<String> =
            guarded.map(|change| format!("{} {}", change.blob.as_deref().unwrap_or("-"), change.path)).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// The steps that have to write their files again in a sum: both sides changed what belongs to them.
    pub fn stale(&self, ours: &[Change], theirs: &[Change]) -> Vec<String> {
        let changed = |made: &Made, side: &[Change]| touches(&made.files, side) || touches(&made.from, side);
        let stale = self.made.values().filter(|made| changed(made, ours) && changed(made, theirs));
        stale.map(|made| made.by.clone()).collect()
    }
}

fn touches(patterns: &[String], changed: &[Change]) -> bool {
    changed.iter().any(|change| patterns.iter().any(|pattern| matches(pattern, &change.path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_knows_names_and_folders() {
        for (pattern, path, expected) in [
            ("powercrew.toml", "powercrew.toml", true),
            ("powercrew.toml", "a/powercrew.toml", false),
            ("**/powercrew.toml", "powercrew.toml", true),
            ("**/powercrew.toml", "a/b/powercrew.toml", true),
            ("tools/**", "tools/a/b.sh", true),
            ("tools/**", "tools", false),
            ("tools/**", "toolset/a.sh", false),
            ("Library/", "Library/a/b", true),
            ("*.mp4", "pond.mp4", true),
            ("*.mp4", "a/pond.mp4", false),
            ("a/*/c*e", "a/b/cde", true),
            ("a/*/c*e", "a/b/cd", false),
            ("Assets/**", "assets/a", false),
            ("*água*", "a água é", true),
        ] {
            assert_eq!(matches(pattern, path), expected, "{pattern} {path}");
        }
    }

    #[test]
    fn a_yes_counts_for_one_content_only() {
        let recipe = parse("version = 1\n[project]\nname = \"x\"\n[files]\nguarded = [\"tools/**\"]").unwrap();
        let change = |path: &str, blob: &str| Change {
            path: path.to_owned(),
            blob: Some(blob.to_owned()),
            added: None,
            removed: None,
        };
        let guard = |changed: &[Change]| recipe.guard(changed);
        assert_eq!(guard(&[change("a.rs", "1")]), None);
        let one = guard(&[change("tools/a", "1"), change("a.rs", "1")]);
        assert!(one.is_some() && one == guard(&[change("tools/a", "1"), change("a.rs", "2")]));
        assert_ne!(one, guard(&[change("tools/a", "2")]));
    }
}
