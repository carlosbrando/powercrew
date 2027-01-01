//! One small process per job. It is the parent of the command, and the only one that pauses, resumes or ends it.

use std::fs::{File, OpenOptions};
use std::future::pending;
use std::os::unix::process::ExitStatusExt;
use std::pin::pin;
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use powercrew_core::Millis;
use powercrew_core::governor::{ATTEMPTS, Block, EndWhy, JobId, Mode};
use powercrew_core::proto::{Enter, JOB_VARIABLE, ProcId, SILENCE, ToClient, ToService};
use powercrew_host::{Tree, signal_family, whom_to_ask};
use tokio::process::{Child, Command};
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};

use super::link::{GREETING, Link};
use super::signals::{Heard, Signals};
use super::streams::Output;
use super::{NEVER, NOT_NOW, STOPPED, Work, in_job, proc_id, solo};
use crate::client::Trouble;
use crate::paths::{Home, launch_agent, name_of};
use crate::text::{self, Lang};
use crate::{patience, shim};

/// How long a job has to finish by itself after it was asked to.
const GOODBYE: Duration = Duration::from_secs(5);
/// A request to stop that came to our whole group already reached the command, and by now it would be over.
const HEARD_BY_ITSELF: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_millis(250);

pub fn run(home: &Home, lang: Lang, work: &Work) -> Result<i32> {
    // Whoever started us may ignore the end of its children, and then the code of ours would be lost.
    // SAFETY: a plain signal setting, before there is any child or thread.
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().context("cannot start")?;
    let (outcome, interrupted) = runtime.block_on(async {
        let now = Instant::now();
        let waited = Duration::ZERO;
        let mut supervisor = Supervisor { home, lang, work, waited, in_line_since: now, answered: None };
        let mut signals = Signals::listen()?;
        let outcome = supervisor.run(&mut signals).await;
        anyhow::Ok((outcome, signals.interrupted))
    })?;
    // The runtime goes first, so that the program inherits plain signal handling.
    drop(runtime);
    Ok(match outcome {
        Outcome::Code(code) => {
            if interrupted && code == 128 + libc::SIGINT && !work.recorded {
                // A shell only stops the loop or the script around us when we die of Ctrl-C ourselves.
                // SAFETY: plain signal calls about this very process.
                unsafe {
                    libc::signal(libc::SIGINT, libc::SIG_DFL);
                    libc::raise(libc::SIGINT);
                }
            }
            code
        }
        Outcome::Direct => shim::become_program(&work.program, &work.args),
    })
}

enum Outcome {
    Code(i32),
    /// Nobody to ask: the program runs by itself.
    Direct,
}

enum Turn {
    Go(Permit),
    Direct,
    Stop(i32),
}

/// The permission to run.
#[derive(Default)]
struct Permit {
    link: Option<Link>,
    job: Option<JobId>,
    /// Held while this is the one job that runs without the service.
    solo: Option<File>,
    /// The service is not told about it, also not later.
    untold: bool,
}

enum Over {
    Code(i32),
    /// The service ended it, and it runs `again` or does not. `called_off` is the code to give when somebody asked us to
    /// stop in the same moment: nobody waits for the result any more.
    Ended {
        again: bool,
        why: EndWhy,
        called_off: Option<i32>,
    },
}

struct Supervisor<'a> {
    home: &'a Home,
    lang: Lang,
    work: &'a Work,
    /// How long it was in line before this turn. The time it was running is not waiting.
    waited: Duration,
    in_line_since: Instant,
    /// When the service first said something about this turn. The patience counts from there, because whoever does not
    /// want to wait at all still wants to know whether there is room.
    answered: Option<Instant>,
}

impl Supervisor<'_> {
    async fn run(&mut self, signals: &mut Signals) -> Outcome {
        let mut attempt = 0;
        loop {
            self.in_line_since = Instant::now();
            self.answered = None;
            // Whoever stops waiting hangs up, and for the service that is the same as leaving the line.
            let turn = tokio::select! {
                biased;
                number = signals.give_up() => Turn::Stop(128 + number),
                turn = self.turn(attempt) => turn,
            };
            self.waited += self.in_line_since.elapsed();
            let permit = match turn {
                Turn::Go(permit) => permit,
                // Somebody has to stay and write the result down.
                Turn::Direct if self.work.recorded => Permit { untold: true, ..Permit::default() },
                Turn::Direct => return Outcome::Direct,
                Turn::Stop(code) => return Outcome::Code(code),
            };
            let (again, why, called_off) = match self.watch(permit, attempt, signals).await {
                Over::Code(code) => return Outcome::Code(code),
                Over::Ended { again, why, called_off } => (again, why, called_off),
            };
            if why == EndWhy::Asked {
                self.say_stopped();
                return Outcome::Code(called_off.unwrap_or(STOPPED));
            }
            if !again {
                self.say_ended(why, called_off.is_none());
                return Outcome::Code(called_off.unwrap_or(NOT_NOW));
            }
            if why != EndWhy::GaveWay {
                attempt += 1;
            }
            let label = &self.work.enter.label;
            let ended = self.lang.pick("was ended and goes back in line:", "foi encerrado e volta para a fila:");
            self.say(&format!("`{label}` {ended} {} ({attempt}/{ATTEMPTS})", text::end(self.lang, why)));
        }
    }

    /// Always said, even with `--quiet`: it explains an exit code or a long silence that would look like a failure.
    fn say(&self, text: &str) {
        text::say(text);
    }

    /// Whoever reads this may be an agent, and it was not the agent who stopped it.
    fn say_stopped(&self) {
        self.say(self.lang.pick(
            "it was ended with `powercrew stop`. Do not run it again unless the owner asks for it",
            "foi encerrado com `powercrew stop`. Não rode de novo sem o dono pedir",
        ));
    }

    fn say_ended(&self, why: EndWhy, is_wanted: bool) {
        let (label, why) = (&self.work.enter.label, text::end(self.lang, why));
        let ended = self.lang.pick("was ended:", "foi encerrado:");
        let next = self.lang.pick(
            ". It did not finish: run the same command again",
            ". Não chegou ao fim: rode o mesmo comando de novo",
        );
        self.say(&format!("`{label}` {ended} {why}{}", if is_wanted { next } else { "" }));
    }

    fn hint(&self, text: &str) {
        if !self.work.quiet {
            self.say(text);
        }
    }

    /// What to ask for, with the time it was in line until now.
    fn enter(&self, attempt: u32, waited: Duration) -> Enter {
        Enter { attempt, waited: waited.as_millis() as Millis, ..self.work.enter.clone() }
    }

    fn time_left(&self) -> Option<Duration> {
        let wait = Duration::from_millis(self.work.wait?);
        Some(wait.saturating_sub(self.answered.unwrap_or(self.in_line_since).elapsed()))
    }

    fn is_tired(&self) -> bool {
        self.time_left() == Some(Duration::ZERO)
    }

    /// Waits for permission to run.
    async fn turn(&mut self, attempt: u32) -> Turn {
        if !self.work.asks {
            return Turn::Direct;
        }
        let mut away: Option<Instant> = None;
        let mut told: Option<Block> = None;
        loop {
            match Link::open(self.home).await {
                Ok((_, Mode::Off)) => return Turn::Direct,
                Ok((link, _)) => {
                    away = None;
                    if let Some(turn) = self.in_line(link, attempt, &mut told).await {
                        return turn;
                    }
                }
                Err(Trouble::Fenced) => {
                    self.hint(self.lang.pick(
                        "a sandbox keeps this command from asking for a turn, so it runs now",
                        "uma sandbox impede este comando de pedir a vez, então ele roda agora",
                    ));
                    return Turn::Direct;
                }
                Err(Trouble::Failed(message)) => {
                    self.hint(&message);
                    return Turn::Direct;
                }
                Err(Trouble::Away | Trouble::Slow) => {
                    let patience = if self.work.never_waits { 0 } else { self.work.service_wait };
                    let expected = self.home.socket().is_ok_and(|path| path.exists())
                        || launch_agent().is_ok_and(|path| path.exists());
                    let waited = away.get_or_insert_with(Instant::now).elapsed();
                    if !expected || waited >= Duration::from_millis(patience) || self.is_tired() {
                        if let Some(turn) = self.solo().await {
                            return turn;
                        }
                        away = None;
                    }
                }
            }
            if self.is_tired() {
                self.say(self.lang.pick(
                    "the service did not give an answer in time, and nothing ran: run the same command again",
                    "o serviço não respondeu a tempo, e nada rodou: rode o mesmo comando de novo",
                ));
                return Turn::Stop(NOT_NOW);
            }
            sleep(RETRY).await;
        }
    }

    /// Stays in line. `None` when the service went away, to try again.
    async fn in_line(&mut self, mut link: Link, attempt: u32, told: &mut Option<Block>) -> Option<Turn> {
        let waited = self.waited + self.in_line_since.elapsed();
        link.send(&ToService::Enter(self.enter(attempt, waited))).await.ok()?;
        let asked = Instant::now();
        loop {
            let to_answer = if self.answered.is_none() { GREETING } else { Duration::ZERO };
            let left = self.time_left().map(|left| left.max(to_answer.saturating_sub(asked.elapsed())));
            let tired = async {
                match left {
                    Some(left) => sleep(left).await,
                    None => pending().await,
                }
            };
            tokio::select! {
                biased;
                // It speaks every few seconds. When it does not, it is stuck, and that is the same as being away.
                said = timeout(Duration::from_millis(SILENCE), link.next()) => match said.ok()?? {
                    ToClient::Go { job } => {
                        return Some(Turn::Go(Permit { link: Some(link), job: Some(job), ..Permit::default() }));
                    }
                    ToClient::Wait { job, block, .. } => {
                        self.answered.get_or_insert_with(Instant::now);
                        let same = told.as_ref().is_some_and(|old| std::mem::discriminant(old) == std::mem::discriminant(&block));
                        if !same {
                            let why = text::block_for_command(self.lang, &block);
                            self.hint(&self.lang.pick(
                                format!("waiting as job {job}: {why}"),
                                format!("na fila como trabalho {job}: {why}"),
                            ));
                            *told = Some(block);
                        }
                    }
                    ToClient::Refused { block } => {
                        let not_run = self.lang.pick("nothing ran:", "nada rodou:");
                        self.say(&format!("{not_run} {}", text::block_for_command(self.lang, &block)));
                        let code = if matches!(block, Block::NeverFits { .. }) { NEVER } else { NOT_NOW };
                        return Some(Turn::Stop(code));
                    }
                    ToClient::End { .. } => {
                        self.say_stopped();
                        return Some(Turn::Stop(STOPPED));
                    }
                    ToClient::Failed { message } => {
                        self.hint(&message);
                        return Some(Turn::Direct);
                    }
                    _ => {}
                },
                () = tired => {
                    let _ = link.send(&ToService::Leave { hold: true }).await;
                    let place = self.lang.pick(
                        "Its place in line is kept for 10 minutes: run the same command again",
                        "O lugar na fila fica guardado por 10 minutos: rode o mesmo comando de novo",
                    );
                    let what = if attempt == 0 {
                        self.lang.pick("it did not start yet and nothing ran.", "ainda não começou, e nada rodou.")
                    } else {
                        self.lang.pick(
                            "it was ended half way to free memory and has not started again yet.",
                            "foi encerrado no meio para liberar memória e ainda não recomeçou.",
                        )
                    };
                    self.say(&format!("{what} {place}"));
                    return Some(Turn::Stop(NOT_NOW));
                }
            }
        }
    }

    /// Without the service, heavy work runs one at a time. `None` when the service is back.
    async fn solo(&mut self) -> Option<Turn> {
        if self.work.enter.memory == Some(0) || self.work.never_waits {
            return Some(Turn::Go(Permit::default()));
        }
        let open = self.home.create().ok().and_then(|()| {
            OpenOptions::new().create(true).truncate(false).write(true).open(self.home.solo_lock()).ok()
        });
        // Not even a lock file: better to run than to stand in the way.
        let Some(file) = open else { return Some(Turn::Direct) };
        self.hint(self.lang.pick(
            "the service is not running, so heavy commands run one at a time",
            "o serviço não está rodando, então os comandos pesados rodam um por vez",
        ));
        loop {
            if solo::take(&file, &self.work.enter.around) {
                // The one before lets go when the service is back and knows about it. From then on the service decides.
                if Link::open(self.home).await.is_ok() {
                    return None;
                }
                return Some(Turn::Go(Permit { solo: Some(file), ..Permit::default() }));
            }
            if self.is_tired() {
                self.say(self.lang.pick("another command is still running", "outro comando ainda está rodando"));
                return Some(Turn::Stop(NOT_NOW));
            }
            sleep(RETRY).await;
        }
    }

    /// Starts the command and stays with it until it is over.
    async fn watch(&mut self, permit: Permit, attempt: u32, signals: &mut Signals) -> Over {
        let Permit { mut link, job, solo, untold } = permit;
        let mut command = Command::new(&self.work.program);
        command.args(&self.work.args);
        // What an agent starts asks for a turn of its own.
        if !untold && !self.work.enter.agent {
            command.env(JOB_VARIABLE, in_job(job.unwrap_or(0), &self.work.enter.around));
        }
        if self.work.wait.is_none() && !self.work.enter.agent {
            command.envs(patience::for_what_it_starts());
        }
        if self.work.enter.kind == "dotnet" {
            // Otherwise it leaves build servers behind that keep the memory for minutes.
            command.env("MSBUILDDISABLENODEREUSE", "1").env("DOTNET_CLI_USE_MSBUILD_SERVER", "0");
            command.env("UseSharedCompilation", "false");
        }
        // Started in a terminal, the command stays in the terminal's own group, so that the keyboard, Ctrl-C and
        // Ctrl-Z keep working. Otherwise it gets a group, so that nothing it starts can get lost. That needs a service
        // to look after it: without one, ending the group we are in has to reach the command too.
        let terminal = File::open("/dev/tty").is_ok();
        let own_group = !terminal && link.is_some();
        if own_group {
            command.process_group(0);
        }

        // What others wrote while this was in line stays.
        let output = Output::look();
        let mut enter = self.enter(attempt, self.waited);
        if !output.can_be_repeated() {
            enter.repeatable = Some(false);
        }
        let repeatable = enter.repeatable != Some(false);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                self.say(&format!("{}: {error}", name_of(&self.work.program)));
                let code = shim::exit_code(&error);
                if let Some(link) = &mut link {
                    let _ = link.send(&ToService::Exited { code: Some(code), signal: None }).await;
                }
                return Over::Code(code);
            }
        };
        let pid = child.id().expect("it was just started") as i32;
        let root = proc_id(pid).unwrap_or(ProcId { pid, start: 0 });
        let mut running = Running {
            home: self.home,
            lang: self.lang,
            enter,
            root,
            terminal,
            group: own_group.then_some(pid),
            link,
            untold,
            job,
            solo,
            started: Instant::now(),
            heard: Instant::now(),
            frozen: false,
            members: Vec::new(),
            ending: None,
            stop_asked: None,
            to_ask: None,
        };
        running.say(ToService::Started { root, repeatable }).await;
        let status = running.until_over(&mut child, signals).await;
        let code = status.code();
        // The keyboard may have reached the command first, and then its end came before the news of the signal.
        signals.interrupted |= status.signal() == Some(libc::SIGINT);
        running.say(ToService::Exited { code, signal: status.signal() }).await;
        let Some(ending) = &running.ending else {
            return Over::Code(code.unwrap_or_else(|| 128 + status.signal().unwrap_or(0)));
        };
        let called_off = running.called_off(ending.since).map(|number| 128 + number);
        // A Ctrl-C from before has nothing to do with this end.
        signals.interrupted &= called_off.is_some();
        Over::Ended { again: ending.again && called_off.is_none() && output.take_back(), why: ending.why, called_off }
    }
}

struct Ending {
    again: bool,
    why: EndWhy,
    since: Instant,
}

/// A command that is running.
struct Running<'a> {
    home: &'a Home,
    lang: Lang,
    enter: Enter,
    root: ProcId,
    /// There is a keyboard, and it reaches the command by itself.
    terminal: bool,
    /// The process group of the command, when it has one of its own.
    group: Option<i32>,
    link: Option<Link>,
    untold: bool,
    job: Option<JobId>,
    solo: Option<File>,
    started: Instant,
    heard: Instant,
    frozen: bool,
    /// Processes of this job that the service saw, and that may not descend from the command any more.
    members: Vec<(i32, u64)>,
    ending: Option<Ending>,
    /// The signal with which somebody asked us to stop, and when.
    stop_asked: Option<(i32, Instant)>,
    /// A request that the command may have heard by itself. If it is still there after a while, these hear it from us.
    to_ask: Option<(Instant, Vec<(i32, u64)>)>,
}

/// Reaches the service when it is back.
async fn reach_again(home: &Home) -> Link {
    loop {
        sleep(Duration::from_secs(1)).await;
        if let Ok((link, mode)) = Link::open(home).await
            && mode != Mode::Off
        {
            return link;
        }
    }
}

impl Running<'_> {
    async fn until_over(&mut self, child: &mut Child, signals: &mut Signals) -> ExitStatus {
        let mut tick = interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // On its own, because a service that is stuck takes seconds not to answer.
        let mut back = pin!(reach_again(self.home));
        let status = loop {
            let is_alone = self.link.is_none() && !self.untold;
            tokio::select! {
                status = child.wait() => break status,
                said = self.listen() => self.obey(said).await,
                heard = signals.next() => self.pass_on(heard).await,
                _ = tick.tick() => self.look_around().await,
                link = &mut back, if is_alone => {
                    self.present(link).await;
                    back.set(reach_again(self.home));
                }
            }
        };
        if self.ending.is_some() {
            self.see_everyone_off().await;
        } else if self.frozen {
            // The command was killed while it was paused. What it started must not stand still for ever.
            self.thaw().await;
        }
        // An unknown end is not a good one.
        status.unwrap_or_else(|_| ExitStatus::from_raw(1 << 8))
    }

    /// The next thing the service says, or `None` when the line to it is cut. Without a line, this waits for ever.
    async fn listen(&mut self) -> Option<ToClient> {
        match &mut self.link {
            Some(link) => link.next().await,
            None => pending().await,
        }
    }

    async fn say(&mut self, message: ToService) {
        if let Some(link) = &mut self.link
            && link.send(&message).await.is_err()
        {
            self.link = None;
        }
    }

    fn signal(&mut self, number: i32) {
        let root = (self.root.pid, self.root.start);
        let reached = signal_family(root, self.group, &self.members, number);
        for id in reached {
            if !self.members.contains(&id) {
                self.members.push(id);
            }
        }
    }

    fn whom_to_ask(&self) -> Vec<(i32, u64)> {
        whom_to_ask((self.root.pid, self.root.start), self.group, &self.members)
    }

    fn know(&mut self, members: Vec<ProcId>) {
        self.members.extend(members.into_iter().map(|member| (member.pid, member.start)));
        self.members.sort_unstable();
        self.members.dedup();
    }

    async fn obey(&mut self, message: Option<ToClient>) {
        let Some(message) = message else {
            self.link = None;
            return;
        };
        self.heard = Instant::now();
        match message {
            ToClient::Freeze { members } if self.ending.is_none() => {
                self.know(members);
                self.signal(libc::SIGSTOP);
                self.frozen = true;
                self.say(ToService::Did { frozen: true }).await;
                self.explain(self.lang.pick(
                    "is paused because the computer is short of memory. It goes on by itself",
                    "está pausado porque o computador está com pouca memória. Continua sozinho",
                ));
            }
            ToClient::Thaw => {
                self.thaw().await;
                self.explain(self.lang.pick("goes on", "continua"));
            }
            // The owner does not want it any more, also not later.
            ToClient::End { again: false, why, .. } if let Some(ending) = &mut self.ending => {
                (ending.again, ending.why) = (false, why);
            }
            ToClient::End { members, again, why } if self.ending.is_none() => {
                self.know(members);
                self.end(again, why);
            }
            // The service came back and knows this job again.
            ToClient::Go { job } => {
                self.job = Some(job);
                self.solo = None;
            }
            _ => {}
        }
    }

    /// A long silence would look like a failure.
    fn explain(&self, text: &str) {
        text::say(format!("`{}` {text}", self.enter.label));
    }

    async fn thaw(&mut self) {
        self.signal(libc::SIGCONT);
        self.frozen = false;
        self.say(ToService::Did { frozen: false }).await;
    }

    fn end(&mut self, again: bool, why: EndWhy) {
        let now = Instant::now();
        self.ending = Some(Ending { again, why, since: now });
        // Somebody may have asked the same a moment ago, and then the command is already putting its work away.
        let has_heard = self.to_ask.take().is_none() && self.called_off(now) == Some(libc::SIGTERM);
        if !has_heard {
            ask(&self.whom_to_ask(), libc::SIGTERM);
        }
        // A paused process only hears it after it goes on.
        self.signal(libc::SIGCONT);
        self.frozen = false;
    }

    /// Somebody sent a signal to this process, which means the command.
    async fn pass_on(&mut self, heard: Heard) {
        // In a terminal, the keyboard already told everyone.
        let is_known = self.terminal && heard.is_a_key();
        if !heard.asks_to_stop() {
            if !is_known {
                ask(&[(self.root.pid, self.root.start)], heard.number);
            }
            return;
        }
        let now = Instant::now();
        self.stop_asked = Some((heard.number, now));
        if self.ending.is_some() {
            // Everybody was asked already.
            return;
        }
        // A job around this one only told us. Anybody else may have told the group, and then the command heard it too.
        if self.group.is_some() || heard.is_from(&self.enter.around) {
            ask(&self.whom_to_ask(), heard.number);
        } else if !is_known && self.to_ask.is_none() {
            self.to_ask = Some((now, self.whom_to_ask()));
        }
        // Whoever is stopped, by us or by the terminal, only hears it after going on.
        if self.frozen { self.thaw().await } else { self.signal(libc::SIGCONT) }
    }

    /// The signal with which somebody asked us to stop, unless the command survived it long before this moment.
    fn called_off(&self, ended: Instant) -> Option<i32> {
        let (number, asked) = self.stop_asked?;
        (ended.saturating_duration_since(asked) <= GOODBYE).then_some(number)
    }

    async fn look_around(&mut self) {
        if self.ending.as_ref().is_some_and(|ending| ending.since.elapsed() >= GOODBYE) {
            self.signal(libc::SIGKILL);
        }
        if let (Some((number, asked)), Some((_, family))) =
            (&mut self.stop_asked, self.to_ask.take_if(|(since, _)| since.elapsed() >= HEARD_BY_ITSELF))
        {
            // This is when it really hears it.
            *asked = Instant::now();
            ask(&family, *number);
        }
        // Whoever paused this job may never come back.
        if self.frozen && self.heard.elapsed() >= Duration::from_millis(SILENCE) {
            self.thaw().await;
        }
    }

    /// Tells a service that came back, or that was not there when this started, about this job.
    async fn present(&mut self, mut link: Link) {
        let back = ToService::Back {
            job: self.job.filter(|job| *job != 0),
            enter: self.enter.clone(),
            root: self.root,
            frozen: self.frozen,
            ran: self.started.elapsed().as_millis() as Millis,
        };
        if link.send(&back).await.is_ok() {
            self.heard = Instant::now();
            self.link = Some(link);
        }
    }

    /// The command is over; what it started may not be. Until it is, the owner can still decide that it does not come
    /// back.
    async fn see_everyone_off(&mut self) {
        let since = self.ending.as_ref().map_or_else(Instant::now, |ending| ending.since);
        loop {
            let left = Tree::read().is_ok_and(|tree| {
                self.members.iter().any(|&(pid, start)| tree.is_alive(pid, start))
                    || self.group.is_some_and(|group| tree.iter().any(|p| p.group == group && !p.zombie))
            });
            if !left {
                return;
            }
            if since.elapsed() >= GOODBYE {
                self.signal(libc::SIGKILL);
                return;
            }
            tokio::select! {
                said = self.listen() => self.obey(said).await,
                () = sleep(Duration::from_millis(100)) => {}
            }
        }
    }
}

fn ask(family: &[(i32, u64)], number: i32) {
    for &(pid, start) in family {
        let _ = powercrew_host::signal(pid, start, number);
    }
}
