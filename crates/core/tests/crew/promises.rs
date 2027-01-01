//! What the comment of `next` promises, looked at from outside after every answer.

use powercrew_core::crew::account::{Account, LONG_IS_FULL, SHORT_IS_FULL, Window};
use powercrew_core::crew::card::CardKind;
use powercrew_core::crew::next::{AFTER_LANDING, Do, Project, Why, World};
use powercrew_core::crew::request::{Joined, Limits, Request, Stage, Sum, Work};
use powercrew_core::crew::step::{StepKey, StepState};
use powercrew_core::crew::{AccountId, Moment, Role, Tree};

use super::life::{Life, is_waiting, parts_of};

pub type Rule = fn(&Request, &World) -> Do;

/// A promise that was broken, or `Ok`.
pub type Kept = Result<(), String>;

pub fn must(holds: bool, promise: &str) -> Kept {
    if holds { Ok(()) } else { Err(promise.to_owned()) }
}

fn is_full(account: &Account, now: Moment) -> bool {
    let limit = |window: &Window| if window.short { SHORT_IS_FULL } else { LONG_IS_FULL };
    let full = |window: &Window| window.until > now && (window.full || window.used >= limit(window));
    account.out.is_some() || account.rests_until.is_some_and(|until| until > now) || account.windows.iter().any(full)
}

impl Life {
    /// Whether the rule keeps what its comment says.
    pub fn promises(&self, request: &Request, what: &Do) -> Kept {
        let Project { main, recipe, .. } = &self.world.projects[&request.project];
        let is_over = request.stage.is_over();
        let limits = Limits::default();
        let goes_on = matches!(what, Do::Stage(_) | Do::Step(_) | Do::Sum | Do::Make(_) | Do::Push { .. });
        must(!goes_on || is_over || !request.unheard, "unheard words come first")?;
        must(
            matches!(what, Do::Nothing(_)) || is_over || (!request.paused && !is_waiting(request, self.world.now)),
            "it was paused or had to wait",
        )?;
        let open = request.card.as_ref().filter(|card| !matches!(card, CardKind::Account { .. }));
        must(
            open.is_none() || matches!(what, Do::Nothing(Why::You | Why::Paused | Why::Working(_))),
            "a card is open",
        )?;
        must(request.round.is_none() || matches!(what, Do::Nothing(Why::Working(_))), "a round runs")?;

        let is_plain_undo = matches!(request.work, Work::Undo(_)) && request.head.is_none() && !request.unheard;
        if is_plain_undo && request.stage == Stage::Line && !request.paused {
            must(*what == Do::Stage(Stage::Land), "an undo lands at once")?;
        }
        if request.stage == Stage::Land && (goes_on && !matches!(what, Do::Stage(_))) {
            self.has_the_lane(request)?;
        }
        match what {
            Do::Nothing(why) => self.ends(request, why),
            Do::Step(key) => {
                let guard = recipe.guard(&request.changed);
                must(guard.is_none() || guard == request.allowed, "a step ran without the yes of the owner")?;
                let before = request.results.get(key).map(|result| result.state);
                must(matches!(before, None | Some(StepState::Machine)), "a step ran twice on the same content")
            }
            Do::Round { role, account } => self.may_begin(request, *role, *account),
            Do::Card(card) => {
                let tries = &request.tries;
                let is_time = match card {
                    CardKind::Fixes { .. } => tries.fixes >= limits.fixes,
                    CardKind::Reviews { .. } => tries.reviews >= limits.reviews,
                    CardKind::Clashes { .. } => tries.clashes >= limits.clashes,
                    CardKind::Cuts => tries.cuts >= limits.cuts,
                    CardKind::Stopped => tries.nudges >= limits.nudges,
                    CardKind::Machine { step } => request.results[step].tries >= limits.machine,
                    CardKind::Owner { step } => request.results[step].state == StepState::Owner,
                    CardKind::Guarded { guard, files } => request.allowed.as_ref() != Some(guard) && !files.is_empty(),
                    CardKind::Account { full, other, until } => {
                        let account = |id| self.world.accounts.iter().find(|one| one.id == id).expect("an account");
                        let (full, other) = (account(*full), account(*other));
                        let asks = full.brand == other.brand && !other.share && !request.any_account;
                        let is_right = is_full(full, self.world.now) && !is_full(other, self.world.now);
                        asks && is_right && *until > self.world.now && request.card.is_none()
                    }
                    CardKind::Question { .. } => false,
                };
                must(is_time, "the owner was asked too early")
            }
            Do::Push { .. } => self.was_tested(request),
            Do::Clean => {
                let runs = request.results.values().any(|result| result.state == StepState::Running);
                must(is_over && !runs, "a folder went while something ran in it")
            }
            Do::Stage(Stage::Done) => must(
                request
                    .head
                    .as_ref()
                    .map(|head| &head.tree)
                    .is_none_or(|head| Some(head) == request.base.as_ref().map(|base| &base.tree)),
                "a change was thrown away",
            ),
            Do::Sum => must(request.sum.as_ref().is_none_or(|sum| sum.main != main.commit), "the same sum again"),
            Do::Folder => must(!request.has_folder, "it has a folder"),
            Do::Stage(_) | Do::Tell(..) | Do::Make(_) => Ok(()),
        }
    }

    /// Every reason has an end, and somebody brings it about.
    fn ends(&self, request: &Request, why: &Why) -> Kept {
        let now = self.world.now;
        let ends = match why {
            Why::Over => false,
            Why::Quiet => request.work == Work::Chat && !request.unheard,
            Why::Paused => request.paused,
            Why::You => request.card.is_some(),
            Why::After(other) => {
                self.world.requests.iter().any(|one| one.id == *other && !one.stage.is_over() && one.id < request.id)
            }
            Why::Working(role) => request.round == Some(*role),
            Why::Rounds => self.workers() >= self.world.rounds && request.work != Work::Chat,
            Why::Account(Some(until)) => *until > now,
            Why::Account(None) => self.world.accounts.iter().any(|account| account.out.is_some()),
            Why::Memory | Why::Network => is_waiting(request, now),
            Why::Step { name, .. } => {
                request.results.iter().any(|(key, one)| key.name == *name && one.state == StepState::Running)
            }
            Why::Turn(others) => {
                let goes_on = |other: &Request| match other.stage {
                    Stage::Land => !other.paused && other.card.is_none() && !other.unheard && !is_waiting(other, now),
                    Stage::Done => now - other.landed_at.expect("it landed") < AFTER_LANDING,
                    _ => false,
                };
                let found = self.world.requests.iter().filter(|one| others.contains(&one.id));
                !others.is_empty()
                    && found.filter(|one| one.project == request.project && goes_on(one)).count() == others.len()
            }
        };
        must(ends, "nobody can say how this ends")
    }

    fn workers(&self) -> usize {
        self.world.requests.iter().filter(|one| one.round.is_some_and(|role| role != Role::Chat)).count()
    }

    fn may_begin(&self, request: &Request, role: Role, number: AccountId) -> Kept {
        must(role == Role::Chat || self.workers() < self.world.rounds, "too many agents")?;
        must(role == Role::Chat || request.has_folder, "an agent without a folder")?;
        must(role != Role::Review || !request.unheard, "unheard words come before a review")?;
        let find = |id| self.world.accounts.iter().find(|account| account.id == id).expect("an account");
        let account = find(number);
        must(!is_full(account, self.world.now), "this account is full")?;
        let Some(talk) = request.talk.as_ref().filter(|talk| role != Role::Review && talk.account != number) else {
            return Ok(());
        };
        must(is_full(find(talk.account), self.world.now), "a conversation was left without a reason")?;
        must(talk.brand != account.brand || account.share || request.any_account, "nobody agreed to this account")
    }

    fn has_the_lane(&self, request: &Request) -> Kept {
        let now = self.world.now;
        for other in self.world.requests.iter().filter(|one| one.project == request.project && one.id != request.id) {
            let film = StepKey::new("film", &other.landed.as_ref().map_or(Tree(String::new()), |it| it.tree.clone()));
            let films = other.results.get(&film).is_some_and(|result| result.state == StepState::Running);
            let just_landed = other.landed_at.is_some_and(|landed| now - landed < AFTER_LANDING);
            must(!films || !just_landed, "the lane was taken while another shows what it did")?;
            let steps_aside = other.paused || other.card.is_some() || other.unheard || is_waiting(other, now);
            if other.stage != Stage::Land || steps_aside {
                continue;
            }
            let is_repair = |one: &Request| matches!(one.work, Work::Repair(_));
            let is_first = match (is_repair(request), is_repair(other)) {
                (true, false) => true,
                (false, true) => false,
                _ => (request.land_at, request.id) < (other.land_at, other.id),
            };
            must(is_first, "two requests land at the same time")?;
        }
        Ok(())
    }

    /// Looks at what is really wrong with the sum, and not at how the rule reads the results.
    fn was_tested(&self, request: &Request) -> Kept {
        let Project { main, recipe, .. } = &self.world.projects[&request.project];
        let Some(Sum { main: made_with, joined: Joined::Clean { version, stale } }) = &request.sum else {
            return Err("there is no sum to push".into());
        };
        must(made_with == &main.commit, "the sum was made with another main")?;
        must(!self.history.contains(&version.commit), "the same sum landed twice")?;
        let own = self.truth[&request.id].part.as_ref();
        must(own.is_none_or(|own| !parts_of(&main.tree).contains(own)), "it landed twice")?;
        let was_waived = |step: &str| {
            request.results.iter().any(|(key, result)| key.name == step && result.state == StepState::Waived)
        };
        must(stale.iter().all(|step| was_waived(step)), "a made file is out of date")?;
        for step in recipe.request.checks.iter().chain(&recipe.land.checks) {
            if recipe.steps_for(std::slice::from_ref(step), &request.changed).is_empty() || was_waived(step) {
                continue;
            }
            let result = request.results.get(&StepKey::new(step, &version.tree)).map(|result| result.state);
            must(matches!(result, Some(StepState::Ok | StepState::Fix)), &format!("{step} never ran on this sum"))?;
            let (bad, old) = (self.bad(step, &version.tree), self.bad(step, &main.tree));
            must(!bad.contains("") && bad.is_subset(&old), &format!("{step} fails because of it"))?;
            must(!matches!(&request.work, Work::Repair(test) if bad.contains(test)), "a repair that mends nothing")?;
        }
        Ok(())
    }
}
