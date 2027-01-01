//! What each kind of work usually costs and which one-of-a-kind things it needs.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::units::{GB, Size};

/// Who is waiting for the result. The order is the order of service: `Owner` goes first and is the last to be
/// slowed down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    /// The person at the keyboard.
    Owner,
    /// A preview somebody is about to watch.
    Preview,
    /// Finished work on its way in.
    Delivery,
    /// Ordinary work.
    #[default]
    Request,
    /// The nightly round.
    Night,
    /// Whatever fits in the gaps.
    Idle,
}

impl Priority {
    pub const ALL: [Priority; 6] =
        [Priority::Owner, Priority::Preview, Priority::Delivery, Priority::Request, Priority::Night, Priority::Idle];

    pub fn name(self) -> &'static str {
        match self {
            Priority::Owner => "owner",
            Priority::Preview => "preview",
            Priority::Delivery => "delivery",
            Priority::Request => "request",
            Priority::Night => "night",
            Priority::Idle => "idle",
        }
    }

    pub fn from_name(name: &str) -> Option<Priority> {
        Priority::ALL.into_iter().find(|priority| priority.name() == name)
    }

    /// Work that gives way instead of being paused.
    pub fn gives_way(self) -> bool {
        self >= Priority::Night
    }
}

/// Marks a resource that exists once per project, as in `unity@project`.
const PER_PROJECT: &str = "@project";

/// Turns a declared need into the thing that is actually held: `unity@project` becomes `unity@/games/one`, so two
/// projects do not wait for each other.
pub fn claim(need: &str, project: Option<&str>) -> String {
    match need.strip_suffix(PER_PROJECT) {
        Some(name) => format!("{name}@{}", project.unwrap_or("?")),
        None => need.to_owned(),
    }
}

/// The name of a held thing without the project's path, safe to show and to store.
pub fn claim_name(claim: &str) -> String {
    match claim.split_once('@') {
        Some((name, _)) => format!("{name}{PER_PROJECT}"),
        None => claim.to_owned(),
    }
}

/// A kind of work.
#[derive(Clone, Debug, PartialEq)]
pub struct Kind {
    /// The memory to set aside until this machine has seen the work run.
    pub memory: u64,
    /// The disk it usually writes.
    pub disk: u64,
    /// The resources it holds while it runs.
    pub needs: Vec<String>,
    /// Light work never waits.
    pub heavy: bool,
    /// An agent: it starts other work, which asks for its own turn, and it is never paused or ended.
    pub agent: bool,
    /// It can be started again from scratch without harm.
    pub repeatable: bool,
    /// It can leave a process behind that keeps using the memory and the resources, like a warm Unity Editor.
    pub lingers: bool,
    /// Extra commands that belong to this kind, declared in a settings file.
    pub commands: Vec<String>,
}

impl Default for Kind {
    fn default() -> Self {
        Kind {
            memory: GB,
            disk: 0,
            needs: Vec::new(),
            heavy: true,
            agent: false,
            repeatable: false,
            lingers: false,
            commands: Vec::new(),
        }
    }
}

/// The part of a kind that a settings file may change. What is left out keeps its value.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KindSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<Size>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk: Option<Size>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heavy: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeatable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<String>>,
}

/// Every kind this machine knows.
#[derive(Clone, Debug, PartialEq)]
pub struct Kinds {
    map: BTreeMap<String, Kind>,
}

pub const OTHER: &str = "other";
pub const AGENT: &str = "agent";

impl Default for Kinds {
    fn default() -> Self {
        let needs = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        let base = Kind { repeatable: true, ..Kind::default() };
        let mut map = BTreeMap::new();
        let mut add = |name: &str, kind: Kind| map.insert(name.to_owned(), kind);
        add(
            "unity",
            Kind {
                memory: 8 * GB,
                disk: 5 * GB,
                needs: needs(&["unity", "unity@project"]),
                lingers: true,
                ..base.clone()
            },
        );
        add(
            "playmode",
            Kind {
                memory: 8 * GB,
                disk: 5 * GB,
                needs: needs(&["unity", "unity@project", "playmode"]),
                lingers: true,
                ..base.clone()
            },
        );
        add("iphone", Kind { memory: 12 * GB, disk: 15 * GB, needs: needs(&["iphone"]), ..base.clone() });
        add("xcode", Kind { memory: 6 * GB, disk: 10 * GB, ..base.clone() });
        add("blender", Kind { memory: 6 * GB, disk: GB, needs: needs(&["gpu"]), ..base.clone() });
        add("dotnet", Kind { memory: 2 * GB, disk: GB, ..base.clone() });
        add("cargo", Kind { memory: 2 * GB, disk: 2 * GB, ..base.clone() });
        add("swift", Kind { memory: 3 * GB, disk: 2 * GB, ..base });
        add(AGENT, Kind { agent: true, ..Kind::default() });
        add(OTHER, Kind::default());
        Kinds { map }
    }
}

impl Kinds {
    pub fn get(&self, name: &str) -> &Kind {
        self.map.get(name).unwrap_or_else(|| &self.map[OTHER])
    }

    pub fn contains(&self, name: &str) -> bool {
        self.map.contains_key(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Kind)> {
        self.map.iter().map(|(name, kind)| (name.as_str(), kind))
    }

    /// Applies one entry of a settings file, creating the kind if it is new.
    pub fn apply(&mut self, name: &str, settings: &KindSettings) {
        let kind = self.map.entry(name.to_owned()).or_default();
        if let Some(Size(memory)) = settings.memory {
            kind.memory = memory;
        }
        if let Some(Size(disk)) = settings.disk {
            kind.disk = disk;
        }
        if let Some(needs) = &settings.needs {
            kind.needs.clone_from(needs);
        }
        if let Some(heavy) = settings.heavy {
            kind.heavy = heavy;
        }
        if let Some(repeatable) = settings.repeatable {
            kind.repeatable = repeatable;
        }
        if let Some(commands) = &settings.commands {
            kind.commands.clone_from(commands);
        }
    }
}

/// How many of the latest runs the forecast looks at.
pub const REMEMBERED: usize = 5;

/// The memory to set aside: the largest of the latest peaks plus a tenth, or the starting value of the kind.
pub fn forecast(latest_peaks: &[u64], starting: u64) -> u64 {
    match latest_peaks.iter().take(REMEMBERED).max() {
        Some(&peak) if peak > 0 => peak + peak / 10,
        _ => starting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_do_not_wait_for_each_other() {
        assert_ne!(claim("unity@project", Some("/a")), claim("unity@project", Some("/b")));
        assert_eq!(claim("iphone", Some("/a")), "iphone");
        assert_eq!(claim_name(&claim("unity@project", Some("/secret/game"))), "unity@project");
        assert_eq!(claim_name("gpu"), "gpu");
    }

    #[test]
    fn a_settings_file_changes_only_what_it_says() {
        let mut kinds = Kinds::default();
        kinds.apply("unity", &KindSettings { memory: Some(Size(10 * GB)), ..Default::default() });
        assert_eq!(kinds.get("unity").memory, 10 * GB);
        assert_eq!(kinds.get("unity").needs, Kinds::default().get("unity").needs);
        kinds.apply("bake", &KindSettings { commands: Some(vec!["tools/bake".into()]), ..Default::default() });
        assert!(kinds.contains("bake") && kinds.get("bake").heavy && !kinds.get("bake").repeatable);
        assert_eq!(kinds.get("never heard of it"), kinds.get(OTHER));
    }

    #[test]
    fn a_misspelt_setting_is_an_error() {
        assert!(toml::from_str::<KindSettings>("memroy = \"8GB\"").is_err());
    }

    #[test]
    fn the_forecast_is_the_largest_of_the_last_five_and_a_tenth() {
        assert_eq!(forecast(&[], 8 * GB), 8 * GB);
        assert_eq!(forecast(&[0], 8 * GB), 8 * GB);
        assert_eq!(forecast(&[10, 50, 20], 1), 55);
        assert_eq!(forecast(&[10, 10, 10, 10, 10, 900], 1), 11);
    }

    #[test]
    fn priorities_have_names_and_an_order() {
        for priority in Priority::ALL {
            assert_eq!(Priority::from_name(priority.name()), Some(priority));
        }
        assert!(Priority::Owner < Priority::Preview && Priority::Night < Priority::Idle);
        assert!(!Priority::Request.gives_way() && Priority::Night.gives_way());
    }
}
