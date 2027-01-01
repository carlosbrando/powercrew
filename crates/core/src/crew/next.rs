//! The one rule: what to do next with a request, from all that is known. Nobody writes down what comes next, so nothing
//! can be lost between two steps.

use std::collections::BTreeMap;

use super::account::{Account, Pick, Wish, pick};
use super::card::CardKind;
use super::note::Note;
use super::recipe::Recipe;
use super::request::{Joined, Limits, Request, Stage, Trouble, Work};
use super::round::How;
use super::step::{StepKey, StepResult, StepState};
use super::{AccountId, Moment, ProjectId, RequestId, Role, Tree, Version};

/// Everything that the rule looks at besides the request.
#[derive(Clone, Debug)]
pub struct World {
    pub now: Moment,
    /// How many agents may work at once. The conversation with the owner does not count and is never held for it.
    pub rounds: usize,
    /// Whether another agent reads each change.
    pub review: bool,
    /// Every request for which there is something left to do, repairs first and then by number. One that is not here is
    /// over.
    pub requests: Vec<Request>,
    pub projects: BTreeMap<ProjectId, Project>,
    pub accounts: Vec<Account>,
    /// Steps of these requests stand in line.
    pub lines: BTreeMap<RequestId, Line>,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub name: String,
    pub main: Version,
    /// The one on main. While that one has a mistake, the last one without.
    pub recipe: Recipe,
}

/// What a step in line waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Memory,
    /// A thing that exists once, such as `unity`.
    Thing {
        name: String,
        /// `None`: something that is not the crew's has it.
        with: Option<RequestId>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Nothing(Why),
    /// Make its folder, from `base` or from what was taken over.
    Folder,
    /// Save and remove its folder, and have nothing more to do with it.
    Clean,
    /// Begin a round with all unheard words. Without any, the agent goes on with what was cut. Begins `Stage::Work` if
    /// the role is `Work`, and closes an open card about an account.
    Round {
        role: Role,
        account: AccountId,
    },
    Stage(Stage),
    /// Leave a word of the service for the agent and go back to `Stage::Work`. Uses up one try, if one is named. What is
    /// told is forgotten: `asked` for `Note::StepOver`, `unsaved` for `Note::Unsaved`, the sum for a clash.
    Tell(Option<Count>, Note),
    Card(CardKind),
    /// Run it, or run it again if it has a result.
    Step(StepKey),
    /// Join it with main. First look whether main has it already, and then it is done. An undo without a `head` is taken
    /// out of main instead.
    Sum,
    /// Put the files that this step wrote into the sum. The step ran on the sum and was fine.
    Make(String),
    /// Push the sum. Each of the `broken` tests fails on main too and gets a repair, unless it has one.
    Push {
        broken: Vec<String>,
    },
}

/// What is counted in `Tries`. Cuts are counted when a round ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Count {
    Fixes,
    Reviews,
    Clashes,
    Nudges,
}

/// Why nothing is done. Each of them is a sentence for the owner.
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// There is nothing left to do.
    Over,
    /// A conversation in which it is the owner's turn.
    Quiet,
    Paused,
    /// A card is open.
    You,
    After(RequestId),
    Working(Role),
    /// As many agents work as may.
    Rounds,
    /// `None`: until the owner does something about the accounts.
    Account(Option<Moment>),
    Memory,
    Network,
    Step {
        name: String,
        /// `None` while it runs.
        line: Option<Line>,
    },
    /// These land first.
    Turn(Vec<RequestId>),
}

/// What the results of a step on one content mean.
#[derive(Clone, Debug, PartialEq)]
pub enum Judged {
    /// It does not stop this request. The `broken` tests fail on main too.
    Ok { broken: Vec<String> },
    /// This has to run before anybody can say.
    Run(StepKey),
    /// This is running.
    Wait(StepKey),
    /// The change is wrong. `failed` is empty when nobody knows which tests.
    Fix { key: StepKey, failed: Vec<String> },
    /// The computer is wrong.
    Machine(StepKey),
    /// Only the owner can go on.
    Owner(StepKey),
}

/// What to do next with a request.
///
/// It asks in this order: does a round run? is it over? is it paused? is a card open? does it wait by the clock? is it
/// still in line? are there unheard words? was a step asked for? how did the last round end? and then `Check` and `Land`.
/// What it promises:
///
/// - Unheard words come before checking and landing, so nothing lands over a message of the owner.
/// - Every request that is not over gets something to do, or a reason whose end somebody can name.
/// - Nothing is pushed unless every step of `[request] checks` and `[land] checks` whose `when` touches it was fine on
///   exactly the tree of the sum, and the sum was made with the main of now.
/// - No step runs while a guarded file waits for the yes of the owner.
/// - In each project one request lands at a time: repairs first, then by `land_at`. One that cannot go on by itself steps
///   aside: it is paused, has a card, waits by the clock or has words for an agent. One that has landed keeps the lane
///   while `[land] after` runs, for at most `AFTER_LANDING`.
/// - Nothing that ends by itself opens a card, and no card is opened before its limit in `Limits` is used up.
/// - An undo that no agent touched goes from `Line` to `Land` at once.
/// - The folder of a request stays as long as something runs in it.
pub fn next(request: &Request, world: &World) -> Do {
    let role = if request.work == Work::Chat { Role::Chat } else { Role::Work };
    if let Some(role) = request.round {
        return Do::Nothing(Why::Working(role));
    }
    if request.stage.is_over() {
        return finish(request, world);
    }
    if request.paused {
        return Do::Nothing(Why::Paused);
    }
    if request.card.as_ref().is_some_and(|card| !matches!(card, CardKind::Account { .. })) {
        return Do::Nothing(Why::You);
    }
    if let Some(later) = request.later.filter(|later| later.until > world.now) {
        return Do::Nothing(match later.why {
            Trouble::Memory => Why::Memory,
            Trouble::Network => Why::Network,
            Trouble::Account => Why::Account(Some(later.until)),
        });
    }
    if request.stage == Stage::Line {
        let is_open = |id: &RequestId| world.requests.iter().any(|other| other.id == *id && !other.stage.is_over());
        if let Some(before) = request.after.filter(is_open) {
            return Do::Nothing(Why::After(before));
        }
        if matches!(request.work, Work::Undo(_)) && !request.unheard {
            return Do::Stage(Stage::Land);
        }
    }
    if request.unheard || (request.stage == Stage::Line && role == Role::Work) {
        return round(request, world, role);
    }
    if let Some(step) = &request.asked {
        return asked(request, world, step);
    }
    match request.stage {
        Stage::Check if role == Role::Work => check(request, world),
        Stage::Land if role == Role::Work => land(request, world),
        _ => go_on(request, world, role),
    }
}

/// Begins a round, or says what it waits for.
fn round(request: &Request, world: &World, role: Role) -> Do {
    // The manager works in a folder that all its rounds share.
    if !request.has_folder && role != Role::Chat {
        return Do::Folder;
    }
    let counts = |other: &&Request| other.round.is_some_and(|role| role != Role::Chat);
    if role != Role::Chat && world.requests.iter().filter(counts).count() >= world.rounds {
        return Do::Nothing(Why::Rounds);
    }
    let talk = request.talk.as_ref();
    let wish = match role {
        Role::Review => Wish { rather_not: talk.map(|talk| talk.brand), ..Wish::default() },
        _ => Wish { stays: talk.map(|talk| talk.account), any: request.any_account, ..Wish::default() },
    };
    match pick(&world.accounts, &wish, world.now) {
        Pick::Use(account) => Do::Round { role, account },
        Pick::Wait(until) => Do::Nothing(Why::Account(until)),
        Pick::Ask { .. } if request.card.is_some() => Do::Nothing(Why::You),
        Pick::Ask { full, other, until } => Do::Card(CardKind::Account { full, other, until }),
    }
}

/// The agent called a step and waits for what came out.
fn asked(request: &Request, world: &World, step: &StepKey) -> Do {
    if let Some(card) = guarded(request, world) {
        return card;
    }
    let Some(result) = request.results.get(step) else { return Do::Step(step.clone()) };
    match result.state {
        StepState::Running => runs(request, world, step),
        StepState::Machine => again(step, result),
        StepState::Owner => Do::Card(CardKind::Owner { step: step.clone() }),
        StepState::Ok | StepState::Fix | StepState::Waived => {
            Do::Tell(None, Note::StepOver { step: step.clone(), result: result.clone() })
        }
    }
}

/// The agent has nothing new to hear, so what counts is how its last round ended.
fn go_on(request: &Request, world: &World, role: Role) -> Do {
    let limits = Limits::default();
    let nudge = |note| tell(request.tries.nudges < limits.nudges, Count::Nudges, note, CardKind::Stopped);
    let Some(last) = request.last.filter(|last| last.role == role) else {
        return if role == Role::Chat { Do::Nothing(Why::Quiet) } else { round(request, world, role) };
    };
    match last.how {
        How::Finished if role == Role::Chat => Do::Nothing(Why::Quiet),
        How::Finished if last.done => Do::Stage(Stage::Check),
        How::Finished => nudge(Note::SayHowItEnds),
        How::Silent => nudge(Note::Silent),
        How::Overtime => nudge(Note::Overtime),
        How::Cut | How::Failed if request.tries.cuts >= limits.cuts => Do::Card(CardKind::Cuts),
        How::Cut | How::Restarted | How::Memory => round(request, world, role),
        How::Limit { .. }
        | How::SignedOut
        | How::Unfit
        | How::TooLong
        | How::Gone
        | How::Network
        | How::Stopped
        | How::Failed => Do::Tell(None, Note::GoOn),
    }
}

/// The change alone: what it is, its cheap steps and what a reviewer says.
fn check(request: &Request, world: &World) -> Do {
    let recipe = &world.projects[&request.project].recipe;
    let limits = Limits::default();
    if !request.unsaved.is_empty() {
        let card = CardKind::Fixes { step: String::new(), failed: request.unsaved.clone() };
        let note = Note::Unsaved(request.unsaved.clone());
        return tell(request.tries.fixes < limits.fixes, Count::Fixes, note, card);
    }
    let base = request.base.as_ref().map(|base| &base.tree);
    let Some(head) = &request.head else {
        // The agent of an undo may find that nothing is in the way of taking it out.
        return Do::Stage(if matches!(request.work, Work::Undo(_)) { Stage::Land } else { Stage::Done });
    };
    if base == Some(&head.tree) {
        return Do::Stage(Stage::Done);
    }
    if let Some(card) = guarded(request, world) {
        return card;
    }
    let steps = recipe.steps_for(&recipe.request.checks, &request.changed);
    if let Err(first) = all_fine(request, world, &steps, &head.tree, base) {
        return first;
    }
    if !world.review || request.unreviewed {
        return Do::Stage(Stage::Land);
    }
    match request.verdicts.get(&head.tree) {
        Some(verdict) if verdict.ok => Do::Stage(Stage::Land),
        Some(verdict) => {
            let card = CardKind::Reviews { problems: verdict.problems.clone() };
            let note = Note::Objections(verdict.problems.clone());
            tell(request.tries.reviews < limits.reviews, Count::Reviews, note, card)
        }
        None if request.tries.cuts >= limits.cuts => Do::Card(CardKind::Cuts),
        None => round(request, world, Role::Review),
    }
}

/// The change together with main.
fn land(request: &Request, world: &World) -> Do {
    let Project { main, recipe, .. } = &world.projects[&request.project];
    let before = ahead(request, world);
    if !before.is_empty() {
        return Do::Nothing(Why::Turn(before));
    }
    let Some(sum) = request.sum.as_ref().filter(|sum| sum.main == main.commit) else { return Do::Sum };
    let (version, stale) = match &sum.joined {
        Joined::Clean { version, stale } => (version, stale),
        Joined::Clash(files) => {
            let card = CardKind::Clashes { files: files.clone() };
            let has_tries = request.tries.clashes < Limits::default().clashes;
            return tell(has_tries, Count::Clashes, Note::Clash(files.clone()), card);
        }
    };
    if let Some(card) = guarded(request, world) {
        return card;
    }
    // A step that the owner waived wrote nothing, and the files stay as they are on main.
    let waived = |name: &String| {
        let result = request.results.get(&StepKey::new(name, &version.tree));
        result.is_some_and(|result| result.state == StepState::Waived)
    };
    if let Some(name) = stale.iter().find(|name| !waived(name)) {
        let made = all_fine(request, world, &[name], &version.tree, None);
        return made.err().unwrap_or_else(|| Do::Make(name.clone()));
    }
    let list: Vec<String> = recipe.request.checks.iter().chain(&recipe.land.checks).cloned().collect();
    let steps = recipe.steps_for(&list, &request.changed);
    match all_fine(request, world, &steps, &version.tree, Some(&main.tree)) {
        Ok(broken) => Do::Push { broken },
        Err(first) => first,
    }
}

/// It is over. What the recipe wants after a landing still runs, late or not.
fn finish(request: &Request, world: &World) -> Do {
    if let Some((step, _)) = request.results.iter().find(|(_, result)| result.state == StepState::Running) {
        return runs(request, world, step);
    }
    after_landing(request, world).map_or(Do::Clean, Do::Step)
}

/// The first step of `[land] after` that is not over.
fn after_landing(request: &Request, world: &World) -> Option<StepKey> {
    let recipe = &world.projects[&request.project].recipe;
    let landed = request.landed.as_ref().filter(|_| request.stage == Stage::Done)?;
    let steps = recipe.steps_for(&recipe.land.after, &request.changed);
    let mut keys = steps.into_iter().map(|name| StepKey::new(name, &landed.tree));
    keys.find(|key| request.results.get(key).is_none_or(|result| result.state == StepState::Running))
}

/// Who is before it in the lane of its project.
fn ahead(request: &Request, world: &World) -> Vec<RequestId> {
    let place = |one: &Request| (!matches!(one.work, Work::Repair(_)), one.land_at, one.id);
    let is_ahead = |other: &Request| match other.stage {
        Stage::Land => {
            let waits = other.later.is_some_and(|later| later.until > world.now);
            let goes_on = !other.paused && other.card.is_none() && !other.unheard && !waits;
            goes_on && place(other) < place(request)
        }
        Stage::Done => {
            let since = other.landed_at.map(|landed| world.now - landed);
            since.is_some_and(|since| (0..AFTER_LANDING).contains(&since)) && after_landing(other, world).is_some()
        }
        _ => false,
    };
    let others = world.requests.iter().filter(|other| other.project == request.project && other.id != request.id);
    others.filter(|other| is_ahead(other)).map(|other| other.id).collect()
}

/// The question for the owner, when the change touches guarded files with a content that was not agreed to.
fn guarded(request: &Request, world: &World) -> Option<Do> {
    let guard = world.projects[&request.project].recipe.guard(&request.changed)?;
    let files = guard.lines().filter_map(|line| line.split_once(' ')).map(|(_, path)| path.to_owned()).collect();
    (request.allowed.as_ref() != Some(&guard)).then_some(Do::Card(CardKind::Guarded { files, guard }))
}

/// Whether nothing in these steps stops the request, with the tests that fail on main too. Otherwise what to do first.
fn all_fine(
    request: &Request,
    world: &World,
    steps: &[&str],
    tree: &Tree,
    main: Option<&Tree>,
) -> Result<Vec<String>, Do> {
    let mut all = Vec::new();
    for step in steps {
        match judge(request, step, tree, main) {
            Judged::Ok { broken } => all.extend(broken),
            Judged::Run(key) => return Err(Do::Step(key)),
            Judged::Wait(key) => return Err(runs(request, world, &key)),
            Judged::Machine(key) => return Err(again(&key, &request.results[&key])),
            Judged::Owner(key) => return Err(Do::Card(CardKind::Owner { step: key })),
            Judged::Fix { key, failed } => {
                let note = request.results[&key].note.clone();
                let note = Note::Failed { step: key.name.clone(), failed: failed.clone(), note };
                let card = CardKind::Fixes { step: key.name, failed };
                return Err(tell(request.tries.fixes < Limits::default().fixes, Count::Fixes, note, card));
            }
        }
    }
    all.sort();
    all.dedup();
    Ok(all)
}

/// Tells the agent while it has tries left, and asks the owner then.
fn tell(has_tries: bool, count: Count, note: Note, card: CardKind) -> Do {
    if has_tries { Do::Tell(Some(count), note) } else { Do::Card(card) }
}

/// The computer was to blame for how this step ended.
fn again(step: &StepKey, result: &StepResult) -> Do {
    let has_tries = result.tries < Limits::default().machine;
    if has_tries { Do::Step(step.clone()) } else { Do::Card(CardKind::Machine { step: step.clone() }) }
}

fn runs(request: &Request, world: &World, step: &StepKey) -> Do {
    Do::Nothing(Why::Step { name: step.name.clone(), line: world.lines.get(&request.id).cloned() })
}

/// How long the lane waits for what runs after a landing, such as a film.
pub const AFTER_LANDING: Moment = 5 * 60;

/// What a step says about a request on this content.
///
/// A test that fails runs again alone. If it passes, it comes and goes and stops nobody. If it fails again, it runs on
/// `main`, when there is one to compare with: failing there too means that this request is not to blame, unless it is the
/// one that should mend this test. A failure without the names of tests is the fault of the request.
pub fn judge(request: &Request, step: &str, tree: &Tree, main: Option<&Tree>) -> Judged {
    let fine = || Judged::Ok { broken: Vec::new() };
    let whole = match look(request, StepKey::new(step, tree)) {
        Ok(None) => return fine(),
        Ok(Some(failure)) => failure,
        Err(first) => return first,
    };
    if whole.failed.is_empty() {
        return Judged::Fix { key: whole.key, failed: whole.failed };
    }
    let alone = match look(request, StepKey { tests: whole.failed, ..whole.key }) {
        Ok(None) => return fine(),
        Ok(Some(failure)) => failure,
        Err(first) => return first,
    };
    let Some(main) = main.filter(|_| !alone.failed.is_empty()) else {
        return Judged::Fix { key: alone.key, failed: alone.failed };
    };
    let there = StepKey { tree: main.clone(), tests: alone.failed.clone(), ..alone.key.clone() };
    let old = match look(request, there) {
        Ok(failure) => failure.map(|failure| failure.failed).unwrap_or_default(),
        Err(first) => return first,
    };
    let mends = |test: &String| matches!(&request.work, Work::Repair(broken) if broken == test);
    let (broken, failed): (Vec<_>, Vec<_>) =
        alone.failed.into_iter().partition(|test| old.contains(test) && !mends(test));
    if failed.is_empty() { Judged::Ok { broken } } else { Judged::Fix { key: alone.key, failed } }
}

struct Failure {
    key: StepKey,
    failed: Vec<String>,
}

/// What came out of it: nothing that is wrong, or a failure. `Err` when that is not known yet.
fn look(request: &Request, key: StepKey) -> Result<Option<Failure>, Judged> {
    let Some(result) = request.results.get(&key) else { return Err(Judged::Run(key)) };
    match result.state {
        StepState::Ok | StepState::Waived => Ok(None),
        StepState::Fix => Ok(Some(Failure { failed: result.failed.clone(), key })),
        StepState::Running => Err(Judged::Wait(key)),
        StepState::Machine => Err(Judged::Machine(key)),
        StepState::Owner => Err(Judged::Owner(key)),
    }
}
