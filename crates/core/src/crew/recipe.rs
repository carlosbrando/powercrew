//! `powercrew.toml` of a project: what can be run, where, and what has to be fine before something lands.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Range, RangeInclusive};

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
    /// The program and its arguments. See `fill`. A program of the project that knows its tests writes `tests.json` in
    /// `{out}`, and when only some of them have to run, the variable `POWERCREW_TESTS` names a file with one on each line.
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
    /// A program that prints the names of the tests for a change, one per line. Without it, all run, and also when it
    /// fails or names none.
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

/// The `{words}` that Powercrew fills. An argument cannot have one of these names.
const OWN: [&str; 4] = ["out", "request", "from", "to"];

/// The words of a command with their `{words}` filled in. A value fills a part of one word and never makes a new one.
pub fn fill(words: &[String], patterns: &BTreeMap<String, String>, values: &Values) -> Result<Vec<String>, Refused> {
    for (name, value) in &values.args {
        let pattern = patterns.get(name).ok_or_else(|| Refused::Unknown(name.clone()))?;
        if !letters(pattern).is_some_and(|letters| fits_letters(&letters, value)) {
            return Err(Refused::Letters(name.clone()));
        }
    }
    let value = |name: &str| {
        let value = values.own.get(name).or_else(|| values.args.get(name));
        value.cloned().ok_or_else(|| Refused::Missing(name.to_owned()))
    };
    words.iter().map(|word| fill_word(word, value)).collect()
}

/// Braces around anything else than a name, as in `{0}`, are text.
fn fill_word<E>(word: &str, mut value: impl FnMut(&str) -> Result<String, E>) -> Result<String, E> {
    let (mut filled, mut rest) = (String::new(), word);
    while let Some((before, after)) = rest.split_once('{') {
        filled.push_str(before);
        match after.split_once('}').filter(|(name, _)| is_name(name)) {
            Some((name, left)) => {
                filled.push_str(&value(name)?);
                rest = left;
            }
            None => {
                filled.push('{');
                rest = after;
            }
        }
    }
    filled.push_str(rest);
    Ok(filled)
}

fn is_name(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_alphabetic())
        && text.chars().all(|letter| letter.is_ascii_alphanumeric() || "_-".contains(letter))
}

/// The names that have to be filled in these words.
fn names(words: &[String]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for word in words {
        let _ = fill_word::<()>(word, |name| {
            names.insert(name.to_owned());
            Ok(String::new())
        });
    }
    names
}

/// What a pattern such as `[a-z_]+` allows. A `-` at the beginning or at the end is itself.
fn letters(pattern: &str) -> Option<Vec<RangeInclusive<char>>> {
    let class: Vec<char> = pattern.strip_prefix('[')?.strip_suffix("]+")?.chars().collect();
    if class.is_empty() || class[0] == '^' || class.iter().any(|letter| "[]\\".contains(*letter)) {
        return None;
    }
    let (mut ranges, mut rest) = (Vec::new(), &class[..]);
    while let [first, others @ ..] = rest {
        let (last, left) = match others {
            ['-', last, left @ ..] => (last, left),
            _ => (first, others),
        };
        if last < first {
            return None;
        }
        ranges.push(*first..=*last);
        rest = left;
    }
    Some(ranges)
}

fn fits_letters(letters: &[RangeInclusive<char>], value: &str) -> bool {
    let is_allowed = |letter: char| !letter.is_control() && letters.iter().any(|range| range.contains(&letter));
    !value.is_empty() && !value.starts_with('-') && value.chars().all(is_allowed)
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
    /// What the parser cannot see: every step and place that is named exists, each step has one thing to run, all
    /// patterns can be used, and no place has the folder of something else.
    pub fn check(&self) -> Result<(), Mistake> {
        self.wrong().map_or(Ok(()), |what| Err(Mistake { at: None, what }))
    }

    fn wrong(&self) -> Option<Wrong> {
        if self.version != 1 {
            return Some(Wrong::Version(self.version));
        }
        if let Some(name) = self.places.keys().find(|name| !can_be_a_folder(name)) {
            return Some(Wrong::NoPlace(name.clone()));
        }
        if let Some(wrong) = self.steps.iter().find_map(|(name, step)| self.wrong_step(name, step)) {
            return Some(wrong);
        }
        let named = [&self.request.checks, &self.land.checks, &self.land.after].into_iter().flatten();
        let named = named.chain(self.made.values().map(|made| &made.by)).chain(&self.project.play);
        // Nobody gives arguments to these.
        let wrong = |name: &String| match self.steps.get(name) {
            None => Some(Wrong::NoStep(name.clone())),
            Some(step) => nobody_fills(&step.run),
        };
        named.into_iter().find_map(wrong).or_else(|| nobody_fills(&self.tests.choose))
    }

    fn wrong_step(&self, name: &str, step: &Step) -> Option<Wrong> {
        let place = match &step.place {
            Some(place) => match self.places.get(place) {
                None => return Some(Wrong::NoPlace(place.clone())),
                found => found,
            },
            None => None,
        };
        if step.run.is_empty() != step.tests.is_some() || step.run.first().is_some_and(String::is_empty) {
            return Some(Wrong::NothingToRun(name.to_owned()));
        }
        if step.tests.is_some() && !place.is_some_and(|place| place.unity) {
            return Some(Wrong::NotInUnity(name.to_owned()));
        }
        let used = if step.tests.is_some() { BTreeSet::from(["only".to_owned()]) } else { names(&step.run) };
        let is_wrong = |(name, pattern): &(&String, &String)| {
            OWN.contains(&name.as_str()) || !used.contains(*name) || letters(pattern).is_none()
        };
        if let Some((argument, _)) = step.args.iter().find(is_wrong) {
            return Some(Wrong::Argument(argument.clone()));
        }
        let is_filled = |name: &String| OWN.contains(&name.as_str()) || step.args.contains_key(name);
        names(&step.run).into_iter().find(|name| !is_filled(name)).map(Wrong::Argument)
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

/// A `{word}` that Powercrew does not fill by itself.
fn nobody_fills(words: &[String]) -> Option<Wrong> {
    names(words).into_iter().find(|name| !OWN.contains(&name.as_str())).map(Wrong::Argument)
}

/// A place is a folder next to those of the requests, `r12`, and to `sum` and `chat`, and must never be one of them. The
/// disk of a Mac does not tell capital letters apart.
fn can_be_a_folder(place: &str) -> bool {
    let is_a_request = place.strip_prefix('r').is_some_and(|rest| rest.chars().all(|letter| letter.is_ascii_digit()));
    !place.is_empty()
        && place.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || "_-".contains(letter))
        && !is_a_request
        && !["sum", "chat"].contains(&place)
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

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect()
    }

    #[test]
    fn a_value_fills_a_part_of_one_word_and_nothing_else() {
        let values = Values { own: map(&[("out", "/a folder/{name}")]), args: map(&[("name", "sail{out}")]) };
        let filled = fill(&words("bake --to={out} {name}.png {0} {} {"), &map(&[("name", "[a-z{}]+")]), &values);
        assert_eq!(filled.unwrap(), ["bake", "--to=/a folder/{name}", "sail{out}.png", "{0}", "{}", "{"]);
    }

    #[test]
    fn an_agent_gives_only_what_the_step_allows() {
        let patterns = map(&[("name", "[a-zA-Z0-9_. -]+"), ("odd", "[\n-~]+")]);
        let give = |args: &[(&str, &str)]| {
            fill(&words("test {name}"), &patterns, &Values { own: BTreeMap::new(), args: map(args) })
        };
        assert_eq!(give(&[("name", "a b.C-9")]).unwrap(), ["test", "a b.C-9"]);
        for wrong in ["", "-rf", "--all", "a/b", "a\n", "ã", "$x"] {
            assert_eq!(give(&[("name", wrong)]), Err(Refused::Letters("name".into())), "{wrong:?}");
        }
        assert_eq!(give(&[("name", "a"), ("odd", "a\nb")]), Err(Refused::Letters("odd".into())));
        assert_eq!(give(&[("name", "a"), ("names", "b")]), Err(Refused::Unknown("names".into())));
        assert_eq!(give(&[]), Err(Refused::Missing("name".into())));
    }

    #[test]
    fn a_pattern_is_one_class_of_letters_and_a_plus() {
        for right in ["[a]+", "[a-z]+", "[-a]+", "[a-]+", "[a-zA-Z0-9_.]+"] {
            assert!(letters(right).is_some(), "{right}");
        }
        for wrong in ["", "a", "[a-z]", "[a-z]*", "[]+", "[^a]+", "[z-a]+", "[a]+[b]+", "[\\d]+", "([a])+", ".+"] {
            assert!(letters(wrong).is_none(), "{wrong}");
        }
    }

    #[test]
    fn a_mistake_that_the_parser_cannot_see_is_found() {
        const GOOD: &str = "[places.unity]\nunity = true\n[places.art]\n\
            [steps.a]\nrun = [\"a\", \"{out}\"]\n[steps.b]\nrun = [\"b\", \"{x}\"]\nargs = { x = \"[a-z]+\" }\n\
            [steps.t]\ntests = \"PlayMode\"\nplace = \"unity\"\nargs = { only = \"[a-z]+\" }\n";
        let check = |version: u32, head: &str, more: &str| {
            let text = format!("version = {version}\n[project]\nname = \"x\"\n{head}\n{GOOD}{more}");
            parse(&text).unwrap_or_else(|mistake| panic!("{mistake:?}\n{text}")).check().map_err(|mistake| mistake.what)
        };
        assert_eq!(check(1, "play = \"a\"", "[request]\nchecks = [\"a\", \"t\"]"), Ok(()));
        assert_eq!(check(2, "", ""), Err(Wrong::Version(2)));
        let step = |text: &str| check(1, "", &format!("[steps.new]\n{text}"));
        let (no_step, no_place) = (Wrong::NoStep("z".into()), Wrong::NoPlace("z".into()));
        let (nothing, argument) = (Wrong::NothingToRun("new".into()), |name: &str| Wrong::Argument(name.into()));
        for (found, wrong) in [
            (check(1, "play = \"z\"", ""), no_step.clone()),
            (check(1, "", "[request]\nchecks = [\"z\"]"), no_step.clone()),
            (check(1, "", "[land]\nchecks = [\"z\"]"), no_step.clone()),
            (check(1, "", "[land]\nafter = [\"z\"]"), no_step.clone()),
            (check(1, "", "[made.m]\nfiles = []\nfrom = []\nby = \"z\""), no_step),
            (step("run = [\"a\"]\nplace = \"z\""), no_place),
            (step(""), nothing.clone()),
            (step("run = [\"\"]"), nothing.clone()),
            (step("run = [\"a\"]\ntests = \"EditMode\"\nplace = \"unity\""), nothing),
            (step("tests = \"EditMode\""), Wrong::NotInUnity("new".into())),
            (step("tests = \"EditMode\"\nplace = \"art\""), Wrong::NotInUnity("new".into())),
            (step("run = [\"a\", \"{x}\"]"), argument("x")),
            (step("run = [\"a\", \"{x}\"]\nargs = { x = \".*\" }"), argument("x")),
            (step("run = [\"a\"]\nargs = { x = \"[a-z]+\" }"), argument("x")),
            (step("run = [\"a\", \"{out}\"]\nargs = { out = \"[a-z]+\" }"), argument("out")),
            (step("tests = \"EditMode\"\nplace = \"unity\"\nargs = { x = \"[a-z]+\" }"), argument("x")),
            (check(1, "", "[land]\nchecks = [\"b\"]"), argument("x")),
            (check(1, "", "[tests]\nchoose = [\"a\", \"{x}\"]"), argument("x")),
        ] {
            assert_eq!(found, Err(wrong));
        }
        for name in ["sum", "chat", "r12", "Unity", "\"a/b\"", "\"..\"", "\"\""] {
            let wrong = Wrong::NoPlace(name.trim_matches('"').to_owned());
            assert_eq!(check(1, "", &format!("[places.{name}]")), Err(wrong));
        }
        assert_eq!(check(1, "", "[places.render-2]"), Ok(()));
    }
}
