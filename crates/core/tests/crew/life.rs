//! A made-up world with two projects. What it does between two questions is what the loop has to do, as the comments of `Do`
//! and `How` say. What is really wrong with a content is known here, and the rule only sees results of steps.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::{Debug, Write};

use powercrew_core::crew::account::{Account, Out, Window};
use powercrew_core::crew::card::{CardKind, Choice, choose};
use powercrew_core::crew::next::{Count, Do, Line, Project, Why, World, next};
use powercrew_core::crew::note::Note;
use powercrew_core::crew::recipe::Recipe;
use powercrew_core::crew::request::{Joined, Last, Later, Request, Stage, Sum, Talk, Tries, Trouble, Verdict, Work};
use powercrew_core::crew::round::{How, REST_AFTER_NETWORK, WAIT_FOR_MEMORY, wait_after};
use powercrew_core::crew::step::{StepKey, StepResult, StepState};
use powercrew_core::crew::{AccountId, Brand, Change, Commit, Moment, ProjectId, RequestId, Role, Tree, Version};

use super::promises::{Kept, Rule, must};

/// The steps of each project, and the names of the tests of those that know them.
const TESTS: [(ProjectId, &str, &[&str]); 5] = [
    (1, "rules", &[]),
    (1, "play-tests", &["Boats.Turn", "Boats.Sink", "Pond.Waves"]),
    (1, "pictures", &[]),
    (2, "style", &[]),
    (2, "tests", &["counts_words", "counts_lines"]),
];

struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut roll = self.0;
        roll = (roll ^ (roll >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        roll = (roll ^ (roll >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        roll ^ (roll >> 31)
    }

    fn below(&mut self, most: usize) -> usize {
        (self.roll() % most as u64) as usize
    }

    fn chance(&mut self, chance: f64) -> bool {
        (self.roll() >> 11) as f64 / (1_u64 << 53) as f64 <= chance
    }

    fn one<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())].clone()
    }
}

/// What a part of the content breaks.
#[derive(Clone, Debug)]
struct Flaw {
    step: &'static str,
    /// Empty: the step cannot name what fails.
    test: &'static str,
    /// It only breaks together with this part.
    with: Option<String>,
}

/// What one version of one change brings. A tree is nothing but the names of its parts, so that the same content always has
/// the same name.
#[derive(Clone, Debug, Default)]
struct Part {
    flaws: Vec<Flaw>,
    mends: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Said {
    Owner(u32),
    Service,
}

/// What is true about a request and the rule cannot see.
#[derive(Default)]
pub struct Truth {
    /// How likely its agent breaks something.
    hard: f64,
    /// The part of the newest snapshot.
    pub part: Option<String>,
    versions: u32,
    /// What an undo takes out.
    target: Option<String>,
    unheard: Vec<Said>,
    given: Vec<Said>,
    account: AccountId,
    /// The owner does not want to wait for the end of this round.
    stop: bool,
    /// What the service does for it. All of that is forgotten when the service dies.
    chore: Option<Do>,
    /// The steps that run.
    steps: Vec<StepKey>,
}

pub struct Life {
    dice: Dice,
    rule: Rule,
    pub world: World,
    pub truth: BTreeMap<RequestId, Truth>,
    parts: HashMap<String, Part>,
    /// Every sum that main ever was.
    pub history: HashSet<Commit>,
    /// What landed and can be undone: the project and its part.
    landed: Vec<(RequestId, ProjectId, String)>,
    network_back: Moment,
    numbers: u32,
    /// How often the owner still does something by himself.
    wishes: u32,
    said: u32,
    heard: HashSet<u32>,
    /// What came up at least once.
    seen: BTreeSet<String>,
}

fn tree_of(parts: &BTreeSet<String>) -> Tree {
    Tree(parts.iter().map(String::as_str).collect::<Vec<_>>().join("+"))
}

pub fn parts_of(tree: &Tree) -> BTreeSet<String> {
    tree.0.split('+').map(str::to_owned).collect()
}

/// The name of a variant.
fn name(value: &dyn Debug) -> String {
    struct Head(String);
    impl Write for Head {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            let name: String = text.chars().take_while(|letter| letter.is_alphanumeric()).collect();
            self.0 += &name;
            if name.len() == text.len() { Ok(()) } else { Err(std::fmt::Error) }
        }
    }
    let mut head = Head(String::new());
    // It stops at the first letter that is not part of the name.
    let _ = write!(head, "{value:?}");
    head.0
}

pub fn is_waiting(request: &Request, now: Moment) -> bool {
    request.later.is_some_and(|later| later.until > now)
}

impl Life {
    pub fn new(seed: u64, rule: Rule, recipes: &[Recipe; 2]) -> Life {
        let mut dice = Dice(seed);
        let now = 1_800_000_000;
        let accounts = [(1, Brand::Claude), (2, Brand::Codex), (3, Brand::Claude)]
            .into_iter()
            .map(|(id, brand)| Account {
                id,
                brand,
                name: format!("account {id}"),
                share: dice.chance(0.3),
                windows: Vec::new(),
                rests_until: None,
                out: None,
                rounds: 0,
                began: None,
            })
            .collect();
        let projects = [1, 2].map(|id| {
            let main = Version { commit: Commit(format!("first {id}")), tree: Tree(format!("first{id}")) };
            (id, Project { name: format!("project {id}"), main, recipe: recipes[id as usize - 1].clone() })
        });
        let world = World {
            now,
            rounds: 1 + dice.below(3),
            review: dice.chance(0.8),
            requests: Vec::new(),
            projects: projects.into(),
            accounts,
            lines: BTreeMap::new(),
        };
        let mut life = Life {
            wishes: dice.below(12) as u32,
            dice,
            rule,
            world,
            truth: BTreeMap::new(),
            parts: HashMap::new(),
            history: HashSet::new(),
            landed: Vec::new(),
            network_back: now,
            numbers: 0,
            said: 0,
            heard: HashSet::new(),
            seen: BTreeSet::new(),
        };
        for project in [1, 2] {
            let flaws = if life.dice.chance(0.3) { vec![life.flaw(project, None)] } else { Vec::new() };
            life.parts.insert(format!("first{project}"), Part { flaws, mends: None });
            let chat = life.add(project, Work::Chat);
            if life.dice.chance(0.5) {
                life.say(chat);
            }
        }
        for _ in 0..1 + life.dice.below(5) {
            let project = 1 + life.dice.below(2) as ProjectId;
            life.ask(project);
        }
        life
    }

    fn ids(&self) -> Vec<RequestId> {
        self.world.requests.iter().map(|request| request.id).collect()
    }

    fn number(&mut self) -> u32 {
        self.numbers += 1;
        self.numbers
    }

    fn flaw(&mut self, project: ProjectId, with: Option<String>) -> Flaw {
        let steps: Vec<_> = TESTS.iter().filter(|(of, ..)| *of == project).collect();
        let (_, step, tests) = *self.dice.one(&steps);
        // A test that is named by a flaw is never the one that comes and goes.
        Flaw { step, test: if tests.is_empty() { "" } else { self.dice.one(&tests[..1]) }, with }
    }

    fn request(&mut self, id: RequestId) -> &mut Request {
        self.world.requests.iter_mut().find(|request| request.id == id).expect("it is there")
    }

    fn truth(&mut self, id: RequestId) -> &mut Truth {
        self.truth.get_mut(&id).expect("it is there")
    }

    fn add(&mut self, project: ProjectId, work: Work) -> RequestId {
        let id = RequestId::from(self.number());
        let hard = if matches!(work, Work::Repair(_)) { 0.2 } else { self.dice.below(100) as f64 / 100.0 };
        self.truth.insert(id, Truth { hard, ..Truth::default() });
        let mut request = Request::new(id, project, work);
        request.unheard = false;
        self.world.requests.push(request);
        self.world.requests.sort_by_key(|request| (!matches!(request.work, Work::Repair(_)), request.id));
        id
    }

    /// A new request of the owner.
    fn ask(&mut self, project: ProjectId) {
        let others: Vec<_> =
            self.world.requests.iter().filter(|other| other.work != Work::Chat).map(|other| other.id).collect();
        let after = (!others.is_empty() && self.dice.chance(0.2)).then(|| self.dice.one(&others));
        let id = self.add(project, Work::Change);
        self.request(id).after = after;
        self.say(id);
    }

    /// Words of the owner. They answer a card and come in at any moment, also when it is too late for them.
    fn say(&mut self, id: RequestId) {
        let request = self.request(id);
        if request.stage.is_over() {
            let project = request.project;
            return self.ask(project);
        }
        let has_round = request.round.is_some();
        request.unheard = true;
        if request.card.as_ref().is_some_and(CardKind::takes_words) {
            request.card = None;
            request.tries = Tries::default();
        }
        self.said += 1;
        let word = Said::Owner(self.said);
        self.truth(id).unheard.push(word);
        self.truth(id).stop = has_round && self.dice.chance(0.3);
    }

    pub fn live(mut self) -> Result<BTreeSet<String>, String> {
        let is_over =
            |life: &Life| life.world.requests.iter().all(|one| next(one, &life.world) == Do::Nothing(Why::Quiet));
        for _ in 0..20_000 {
            self.time_passes();
            self.disasters();
            self.owner();
            self.accounts();
            for id in self.ids() {
                self.chore_ends(id)?;
                if self.truth.contains_key(&id) {
                    self.round_ends(id);
                    self.steps_end(id);
                }
            }
            for id in self.ids() {
                self.ask_the_rule(id)?;
            }
            if self.wishes == 0 && self.is_idle() && is_over(&self) {
                must(self.heard.len() as u32 == self.said, "a word of the owner was never heard")?;
                return Ok(self.seen);
            }
        }
        let ids: Vec<_> = self.world.requests.iter().filter(|one| one.work != Work::Chat).collect();
        Err(format!(
            "stuck: {:?}",
            ids.iter().map(|one| (one.id, one.stage, next(one, &self.world))).collect::<Vec<_>>()
        ))
    }

    fn is_idle(&self) -> bool {
        self.truth.values().all(|truth| truth.chore.is_none() && truth.steps.is_empty())
            && self.world.requests.iter().all(|request| request.round.is_none())
    }

    fn time_passes(&mut self) {
        let most = if self.is_idle() { 3_600 } else { 20 };
        self.world.now += 1 + self.dice.below(most) as Moment;
    }

    fn disasters(&mut self) {
        if self.dice.chance(0.01) {
            self.service_dies();
        }
        if self.dice.chance(0.003) {
            self.service_dies();
            self.seen.insert("the computer restarted".into());
            self.world.now += 300;
            for id in self.ids() {
                if self.request(id).round.is_some() {
                    let read = self.dice.chance(0.5);
                    self.end_round(id, How::Restarted, read, false);
                }
                for key in std::mem::take(&mut self.truth(id).steps) {
                    self.request(id).results.get_mut(&key).expect("it ran").state = StepState::Machine;
                }
            }
        }
        if self.dice.chance(0.003) {
            self.network_back = self.world.now + 60 * (1 + self.dice.below(60)) as Moment;
        }
        if self.wishes > 0 && self.dice.chance(0.05) {
            self.somebody_pushes();
        }
    }

    /// What it was doing is forgotten. A push may have arrived all the same.
    fn service_dies(&mut self) {
        for id in self.ids() {
            let chore = self.truth(id).chore.take();
            if matches!(chore, Some(Do::Push { .. })) && self.dice.chance(0.5) && self.arrives(id).is_some() {
                self.seen.insert("a push that nobody saw".into());
            }
        }
    }

    fn somebody_pushes(&mut self) {
        let project = 1 + self.dice.below(2) as ProjectId;
        let part = format!("other.{}", self.number());
        let flaws = if self.dice.chance(0.2) { vec![self.flaw(project, None)] } else { Vec::new() };
        self.parts.insert(part.clone(), Part { flaws, mends: None });
        let mut parts = parts_of(&self.world.projects[&project].main.tree);
        parts.insert(part);
        let main = self.version(&parts);
        self.world.projects.get_mut(&project).unwrap().main = main;
    }

    fn version(&mut self, parts: &BTreeSet<String>) -> Version {
        Version { commit: Commit(format!("c{}", self.number())), tree: tree_of(parts) }
    }

    fn owner(&mut self) {
        for account in &mut self.world.accounts {
            if account.out.is_some() && self.dice.chance(0.1) {
                account.out = None;
            }
        }
        for id in self.ids() {
            if self.request(id).card.is_some() && self.dice.chance(0.3) {
                self.answer(id);
            }
            if self.request(id).paused && self.dice.chance(0.2) {
                self.request(id).paused = false;
            }
            // The worst moment is when it is about to land.
            let chance = if self.request(id).stage == Stage::Land { 0.1 } else { 0.03 };
            if self.wishes == 0 || !self.dice.chance(chance) {
                continue;
            }
            self.wishes -= 1;
            let is_chat = self.request(id).work == Work::Chat;
            let is_over = self.request(id).stage.is_over();
            match self.dice.below(8) {
                0 if !is_chat && !is_over => {
                    self.request(id).stage = Stage::Dropped;
                    self.request(id).card = None;
                }
                1 | 2 if !is_over => self.request(id).paused = true,
                3 => {
                    let project = self.request(id).project;
                    self.ask(project);
                }
                4 if !self.landed.is_empty() => {
                    let (landed, project, part) = self.dice.one(&self.landed);
                    self.landed.retain(|(id, ..)| *id != landed);
                    let undo = self.add(project, Work::Undo(landed));
                    self.truth(undo).target = Some(part);
                }
                _ => self.say(id),
            }
        }
    }

    fn answer(&mut self, id: RequestId) {
        let card = self.request(id).card.clone().expect("a card");
        // Who looks at it again finds a part of what is wrong.
        self.truth(id).hard *= 0.3;
        let choices: Vec<_> = card.choices().iter().filter(|_| !card.takes_words() || self.dice.chance(0.7)).collect();
        match choices.as_slice() {
            [] => self.say(id),
            // Who gives up at every second card never sees what comes after it.
            _ => {
                let choice = *self.dice.one(&choices);
                let choice = if choice == Choice::GiveUp && self.dice.chance(0.7) { card.choices()[0] } else { choice };
                self.seen.insert(format!("Choice {choice:?}"));
                choose(self.request(id), &card, choice);
            }
        }
    }

    fn accounts(&mut self) {
        for account in &mut self.world.accounts {
            for window in &mut account.windows {
                if window.until <= self.world.now && self.dice.chance(0.5) {
                    window.until = self.world.now + if window.short { 5 * 3_600 } else { 48 * 3_600 };
                    window.used = self.dice.below(30) as u8;
                    window.full = false;
                }
            }
        }
    }

    /// The content of `onto` with the change of a request.
    fn with_change(&self, id: RequestId, onto: &Tree) -> BTreeSet<String> {
        let truth = &self.truth[&id];
        let own = format!("r{id}.");
        let mut parts = parts_of(onto);
        parts.retain(|part| !part.starts_with(&own) && truth.target.as_ref() != Some(part));
        parts.extend(truth.part.clone());
        parts
    }

    /// What is wrong with a content, by the tests of a step. An empty name is a failure without one.
    pub fn bad(&self, step: &str, tree: &Tree) -> BTreeSet<String> {
        let parts = parts_of(tree);
        let known = || parts.iter().filter_map(|part| self.parts.get(part));
        let flaws = known().flat_map(|part| &part.flaws);
        let breaks = |flaw: &&Flaw| flaw.step == step && flaw.with.as_ref().is_none_or(|with| parts.contains(with));
        let mut bad: BTreeSet<_> = flaws.filter(breaks).map(|flaw| flaw.test.to_owned()).collect();
        for mended in known().filter_map(|part| part.mends.as_ref()) {
            bad.remove(mended);
        }
        bad
    }

    fn chore_ends(&mut self, id: RequestId) -> Kept {
        if !self.dice.chance(0.5) {
            return Ok(());
        }
        let Some(chore) = self.truth(id).chore.take() else { return Ok(()) };
        let project = self.request(id).project;
        let main = self.world.projects[&project].main.clone();
        match chore {
            Do::Folder => {
                let request = self.request(id);
                request.has_folder = true;
                request.base.get_or_insert(main);
            }
            Do::Clean => {
                let truth = self.truth.remove(&id).expect("it is there");
                must(
                    self.request(id).stage == Stage::Dropped || !truth.unheard.iter().any(|one| *one != Said::Service),
                    "a request ended with words that nobody heard",
                )?;
                self.hears(&truth.unheard);
                self.world.requests.retain(|request| request.id != id);
            }
            Do::Sum => self.sum(id, &main),
            Do::Make(step) => {
                let part = format!("{step}.{}", self.number());
                let Some(Sum { joined: Joined::Clean { version, stale }, .. }) = self.request(id).sum.clone() else {
                    return Err("made files for a sum that is not there".into());
                };
                let mut parts = parts_of(&version.tree);
                parts.retain(|old| !old.starts_with(&format!("{step}.")));
                parts.insert(part);
                let version = self.version(&parts);
                let stale = stale.into_iter().filter(|other| *other != step).collect();
                self.request(id).sum.as_mut().unwrap().joined = Joined::Clean { version, stale };
            }
            Do::Push { broken } => match self.arrives(id) {
                Some(version) => self.is_in(id, version, &broken),
                None if self.world.now < self.network_back => {
                    let until = self.world.now + 30;
                    self.request(id).later = Some(Later { until, why: Trouble::Network });
                }
                None => self.request(id).sum = None,
            },
            other => unreachable!("{other:?} is no chore"),
        }
        Ok(())
    }

    fn sum(&mut self, id: RequestId, main: &Version) {
        let parts = parts_of(&main.tree);
        let request = self.request(id);
        let (moved, is_boats) = (request.base.as_ref().is_none_or(|it| it.tree != main.tree), request.project == 1);
        if matches!(request.work, Work::Undo(_)) && request.head.is_none() {
            request.changed = vec![change("Assets/Boat.cs", 1)];
        }
        let pushed = match request.sum.take() {
            Some(Sum { joined: Joined::Clean { version, .. }, .. }) => self.history.contains(&version.commit),
            _ => false,
        };
        if pushed || self.truth(id).part.as_ref().is_some_and(|part| parts.contains(part)) {
            self.seen.insert("found in main".into());
            return self.is_in(id, main.clone(), &[]);
        }
        let joined = if moved && self.dice.chance(0.2) {
            Joined::Clash(vec!["Assets/Boat.cs".into()])
        } else {
            let version = self.version(&self.with_change(id, &main.tree));
            let stale = is_boats && moved && self.dice.chance(0.2);
            Joined::Clean { version, stale: if stale { vec!["pond".into()] } else { vec![] } }
        };
        self.request(id).sum = Some(Sum { main: main.commit.clone(), joined });
    }

    /// The server takes the push when main is still the one that the sum was made with.
    fn arrives(&mut self, id: RequestId) -> Option<Version> {
        let (project, sum) = (self.request(id).project, self.request(id).sum.clone());
        let Some(Sum { main, joined: Joined::Clean { version, .. } }) = sum else { return None };
        let project = self.world.projects.get_mut(&project).unwrap();
        if project.main.commit != main || self.world.now < self.network_back {
            return None;
        }
        project.main = version.clone();
        self.history.insert(version.commit.clone());
        Some(version)
    }

    fn is_in(&mut self, id: RequestId, version: Version, broken: &[String]) {
        let now = self.world.now;
        let request = self.request(id);
        request.stage = Stage::Done;
        request.landed = Some(version);
        request.landed_at = Some(now);
        let project = request.project;
        if let Some(part) = self.truth(id).part.clone() {
            self.landed.push((id, project, part));
        }
        for test in broken {
            let work = Work::Repair(test.clone());
            if !self.world.requests.iter().any(|one| one.project == project && one.work == work) {
                let repair = self.add(project, work);
                self.request(repair).unheard = true;
                self.truth(repair).unheard.push(Said::Service);
            }
        }
        // They came while it went in, so they are about something new.
        let words: Vec<_> = self.truth(id).unheard.drain(..).filter(|word| *word != Said::Service).collect();
        self.request(id).unheard = false;
        if !words.is_empty() {
            self.seen.insert("words that came too late".into());
            let new = self.add(project, Work::Change);
            self.request(new).unheard = true;
            self.truth(new).unheard = words;
        }
    }

    fn hears(&mut self, words: &[Said]) {
        self.heard.extend(words.iter().filter_map(|word| match word {
            Said::Owner(number) => Some(*number),
            Said::Service => None,
        }));
    }

    fn round_ends(&mut self, id: RequestId) {
        let Some(role) = self.request(id).round else { return };
        let (paused, is_over) = (self.request(id).paused, self.request(id).stage.is_over());
        if paused || is_over || self.truth(id).stop {
            if self.dice.chance(0.5) {
                self.writes(id, role);
                self.end_round(id, How::Stopped, true, false);
            }
            return;
        }
        if !self.dice.chance(0.3) {
            return;
        }
        if self.world.now < self.network_back {
            let read = self.dice.chance(0.5);
            return self.end_round(id, How::Network, read, false);
        }
        if self.dice.chance(0.15) {
            let until = self.dice.chance(0.5).then_some(self.world.now + 3_600);
            let how = self.dice.one(&[
                How::Limit { until },
                How::SignedOut,
                How::Unfit,
                How::TooLong,
                How::Gone,
                How::Memory,
                How::Silent,
                How::Overtime,
                How::Cut,
                How::Cut,
                How::Failed,
                How::Failed,
            ]);
            let read = how != How::Memory && self.dice.chance(0.8);
            if read {
                self.writes(id, role);
            }
            return self.end_round(id, how, read, false);
        }
        self.writes(id, role);
        match role {
            Role::Chat => self.end_round(id, How::Finished, true, false),
            Role::Review => {
                let ok = self.dice.chance(0.75);
                let problems = if ok { vec![] } else { vec!["The boats sink.".to_owned()] };
                let tree = self.request(id).head.clone().expect("something to read").tree;
                self.request(id).verdicts.insert(tree, Verdict { ok, problems });
                self.end_round(id, How::Finished, true, false);
            }
            Role::Work => {
                let end = self.dice.below(20);
                match end {
                    0 => {
                        let question = CardKind::Question { text: "Which boat?".into(), options: vec![], best: None };
                        self.request(id).card = Some(question);
                    }
                    1 | 2 => {
                        let project = self.request(id).project;
                        let step = if project == 1 { "rules" } else { "tests" };
                        let tree = self.request(id).head.as_ref().map(|head| head.tree.clone());
                        self.request(id).asked = tree.map(|tree| StepKey::new(step, &tree));
                    }
                    _ => {}
                }
                self.end_round(id, How::Finished, true, end > 3);
            }
        }
    }

    /// What an agent leaves in the folder, as the next snapshot finds it. That of a reviewer is thrown away.
    fn writes(&mut self, id: RequestId, role: Role) {
        if role != Role::Work || self.dice.chance(0.1) {
            return;
        }
        let request = self.request(id);
        let (project, base, work) = (request.project, request.base.clone(), request.work.clone());
        let (hard, versions) = (self.truth(id).hard, self.truth(id).versions + 1);
        let part = format!("r{id}.{versions}");
        let main = parts_of(&self.world.projects[&project].main.tree);
        let base = base.expect("it has a folder");
        let mut flaws = Vec::new();
        if self.dice.chance(0.5 * hard) {
            flaws.push(self.flaw(project, None));
        }
        if let Some(other) = main.difference(&parts_of(&base.tree)).next()
            && self.dice.chance(0.2)
        {
            flaws.push(self.flaw(project, Some(other.clone())));
        }
        let mends = match work {
            Work::Repair(test) if self.dice.chance(0.8) => Some(test),
            _ => None,
        };
        self.parts.insert(part.clone(), Part { flaws, mends });
        (self.truth(id).part, self.truth(id).versions) = (Some(part), versions);
        let paths = ["Assets/Boat.cs", "Assets/Pond/Water.cs", "Art/boat.png", "README.md"];
        let mut changed = vec![change(self.dice.one(&paths), versions)];
        if self.dice.chance(0.05) {
            let path = if project == 1 { "tools/pictures" } else { "build.rs" };
            changed.push(change(path, versions / 2));
        }
        self.request(id).changed = changed;
        if self.dice.chance(0.03) {
            self.request(id).unsaved = vec!["a film of 200 MB".into()];
        }
        self.snapshot(id);
    }

    fn snapshot(&mut self, id: RequestId) {
        let base = self.request(id).base.clone().expect("it has a folder");
        if self.truth(id).part.is_some() {
            let head = self.version(&self.with_change(id, &base.tree));
            self.request(id).head = Some(head);
        }
    }

    fn end_round(&mut self, id: RequestId, how: How, read: bool, done: bool) {
        self.seen.insert(format!("How {}", name(&how)));
        let now = self.world.now;
        let truth = self.truth(id);
        truth.stop = false;
        let (given, number) = (std::mem::take(&mut truth.given), truth.account);
        if read {
            self.hears(&given);
        } else {
            self.truth(id).unheard.splice(0..0, given);
        }
        let unheard = !self.truth(id).unheard.is_empty();
        let request = self.request(id);
        let role = request.round.take().expect("a round");
        // A reviewer without a verdict has failed, whatever else happened to it.
        let is_silent = matches!(how, How::Finished | How::Silent | How::Overtime);
        let has_verdict = request.head.as_ref().is_some_and(|head| request.verdicts.contains_key(&head.tree));
        let how = if role == Role::Review && is_silent && !has_verdict { How::Failed } else { how };
        request.unheard = unheard;
        request.last = Some(Last { role, how, done });
        request.tries.cuts = how.cuts_after(request.tries.cuts, role, 100);
        request.setbacks = if how == How::Network { request.setbacks + 1 } else { 0 };
        if matches!(how, How::TooLong | How::Gone) && role != Role::Review {
            request.talk = None;
        }
        let wait = match how {
            How::Memory => Some((WAIT_FOR_MEMORY, Trouble::Memory)),
            How::Network => wait_after(request.setbacks).map(|wait| (wait, Trouble::Network)),
            _ => None,
        };
        request.later = wait.map(|(wait, why)| Later { until: now + wait, why });
        let (short, long) = (self.dice.below(25) as u8, self.dice.below(8) as u8);
        let account = self.world.accounts.iter_mut().find(|account| account.id == number).expect("its account");
        account.rounds -= 1;
        for (name, used) in [("short", short), ("long", long)] {
            let is_short = name == "short";
            match account.windows.iter_mut().find(|window| window.name == name) {
                Some(window) => window.used = (window.used + used).min(100),
                None => {
                    let until = now + if is_short { 5 * 3_600 } else { 48 * 3_600 };
                    account.windows.push(Window { name: name.into(), short: is_short, used, until, full: false });
                }
            }
        }
        match how {
            How::Limit { until: Some(until) } => account.rests_until = Some(until),
            How::Limit { until: None } => account.windows[0].full = true,
            How::SignedOut => account.out = Some(Out::SignedOut),
            How::Unfit => account.out = Some(Out::Unfit),
            How::Network if wait.is_none() => account.rests_until = Some(now + REST_AFTER_NETWORK),
            _ => {}
        }
    }

    fn steps_end(&mut self, id: RequestId) {
        for key in std::mem::take(&mut self.truth(id).steps) {
            if self.dice.chance(0.5) {
                self.world.lines.remove(&id);
                let (state, failed) = self.run(&key);
                let result = self.request(id).results.get_mut(&key).expect("it ran");
                (result.state, result.failed) = (state, failed);
            } else {
                self.truth(id).steps.push(key);
            }
        }
    }

    fn run(&mut self, key: &StepKey) -> (StepState, Vec<String>) {
        if self.dice.chance(0.06) {
            return (StepState::Machine, vec![]);
        }
        if self.dice.chance(0.01) {
            return (StepState::Owner, vec![]);
        }
        let mut bad = self.bad(&key.name, &key.tree);
        // A test that brings its program down takes the list of names with it.
        if bad.contains("") || (!bad.is_empty() && self.dice.chance(0.05)) {
            return (StepState::Fix, vec![]);
        }
        let comes_and_goes = TESTS.iter().find(|(_, step, tests)| *step == key.name && tests.len() > 1);
        if let Some((.., tests)) = comes_and_goes
            && self.dice.chance(0.1)
        {
            bad.insert(tests[1].to_owned());
        }
        bad.retain(|test| key.tests.is_empty() || key.tests.contains(test));
        if bad.is_empty() { (StepState::Ok, vec![]) } else { (StepState::Fix, bad.into_iter().collect()) }
    }

    fn ask_the_rule(&mut self, id: RequestId) -> Kept {
        for _ in 0..10 {
            let Some(request) = self.world.requests.iter().find(|request| request.id == id) else { return Ok(()) };
            if self.truth[&id].chore.is_some() {
                return Ok(());
            }
            let what = (self.rule)(request, &self.world);
            let told = |promise| format!("{promise}: {what:?} for {request:?}");
            self.promises(request, &what).map_err(told)?;
            if let Do::Nothing(why) = what {
                // To name them all takes longer than the rule itself.
                if self.dice.chance(0.05) {
                    self.seen.insert(format!("Nothing {}", name(&why)));
                }
                return Ok(());
            }
            let (kind, inner) = match &what {
                Do::Card(card) => ("Card ", name(card)),
                Do::Tell(_, note) => ("Tell ", name(note)),
                Do::Round { role, .. } => ("Round ", name(role)),
                Do::Stage(stage) => ("Stage ", name(stage)),
                other => ("", name(other)),
            };
            self.seen.insert(kind.to_owned() + &inner);
            self.carry_out(id, what);
        }
        Err("it goes round in circles".into())
    }

    fn carry_out(&mut self, id: RequestId, what: Do) {
        let now = self.world.now;
        let project = self.request(id).project;
        let main = self.world.projects[&project].main.clone();
        match what {
            Do::Nothing(_) => {}
            Do::Folder | Do::Clean | Do::Sum | Do::Make(_) | Do::Push { .. } => self.truth(id).chore = Some(what),
            Do::Round { role, account } => self.begin_round(id, role, account),
            Do::Stage(stage) => {
                let request = self.request(id);
                request.stage = stage;
                if stage == Stage::Land {
                    request.land_at = Some(now);
                }
            }
            Do::Tell(count, note) => {
                let request = self.request(id);
                match count {
                    Some(Count::Fixes) => request.tries.fixes += 1,
                    Some(Count::Reviews) => request.tries.reviews += 1,
                    Some(Count::Clashes) => request.tries.clashes += 1,
                    Some(Count::Nudges) => request.tries.nudges += 1,
                    None => {}
                }
                request.stage = Stage::Work;
                request.unheard = true;
                match note {
                    Note::StepOver { .. } => request.asked = None,
                    Note::Unsaved(_) => request.unsaved.clear(),
                    Note::Clash(_) => {
                        request.sum = None;
                        request.base = Some(main);
                        self.snapshot(id);
                    }
                    _ => {}
                }
                self.truth(id).unheard.push(Said::Service);
            }
            Do::Card(card) => self.request(id).card = Some(card),
            Do::Step(key) => {
                if self.dice.chance(0.2) {
                    self.world.lines.insert(id, Line::Memory);
                }
                let results = &mut self.request(id).results;
                let tries = results.get(&key).map_or(0, |result| result.tries) + 1;
                let note = String::new();
                let result = StepResult { state: StepState::Running, failed: vec![], note, tries, ran: None, of: None };
                results.insert(key.clone(), result);
                self.truth(id).steps.push(key);
            }
        }
    }

    fn begin_round(&mut self, id: RequestId, role: Role, number: AccountId) {
        let now = self.world.now;
        let account = self.world.accounts.iter_mut().find(|account| account.id == number).expect("an account");
        account.rounds += 1;
        account.began = Some(now);
        let brand = account.brand;
        let project = self.request(id).project;
        let request = self.request(id);
        request.round = Some(role);
        request.card = None;
        request.later = None;
        if role == Role::Review {
            return self.truth(id).account = number;
        }
        if role == Role::Work {
            request.stage = Stage::Work;
        }
        request.last = None;
        request.sum = None;
        request.unheard = false;
        request.talk = Some(Talk { account: number, brand, session: "a conversation".into() });
        let truth = self.truth(id);
        truth.account = number;
        truth.given = std::mem::take(&mut truth.unheard);
        // What runs in the folder that the agent is about to change would say something about another content.
        for key in std::mem::take(&mut self.truth(id).steps) {
            if self.world.projects[&project].recipe.steps[&key.name].place.is_some() {
                self.truth(id).steps.push(key);
            } else {
                self.request(id).results.remove(&key);
            }
        }
    }
}

fn change(path: &str, version: u32) -> Change {
    Change { path: path.to_owned(), blob: Some(format!("blob {version}")), added: Some(1), removed: Some(1) }
}
