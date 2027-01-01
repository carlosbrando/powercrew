//! `ps`, `why`, `watch` and the other commands that ask the service something.

use std::io::{IsTerminal, Write, stdout};
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use powercrew_core::governor::{JobId, Mode};
use powercrew_core::proto::{Doing, JobView, Picture, Report, ToClient, ToService};
use powercrew_core::units::show_time;
use powercrew_core::{MINUTE, Millis, SECOND};

use crate::client::{self, Trouble};
use crate::paths::Home;
use crate::settings::{self, Settings};
use crate::text::{self, Lang};

const PATIENCE: Duration = Duration::from_secs(10);

/// The whole picture, or what is wrong in the language of the owner.
fn look(home: &Home, lang: Lang) -> Result<Picture> {
    client::look(home).map_err(|trouble| anyhow!(trouble.say(lang)))
}

fn ask(home: &Home, lang: Lang, question: &ToService) -> Result<ToClient> {
    client::ask(home, question, PATIENCE).map_err(|trouble| anyhow!(trouble.say(lang)))
}

pub fn ps(home: &Home, lang: Lang, json: bool) -> Result<i32> {
    let picture = match client::look(home) {
        Ok(picture) => picture,
        Err(trouble) => {
            if json {
                println!("{}", serde_json::json!({ "error": trouble.name() }));
            }
            bail!(trouble.say(lang));
        }
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&picture)?);
    } else {
        print!("{}", draw(lang, &picture));
    }
    Ok(0)
}

pub fn why(home: &Home, lang: Lang, job: Option<JobId>) -> Result<i32> {
    let picture = look(home, lang)?;
    let mut jobs: Vec<&JobView> = picture.jobs.iter().filter(|view| job.is_none_or(|job| view.id == job)).collect();
    if job.is_none() {
        jobs.retain(|view| matches!(view.state, Doing::Waiting | Doing::Paused));
    }
    jobs.sort_by_key(|view| view.place);
    if jobs.is_empty() {
        match job {
            Some(job) => bail!(no_such_job(lang, job)),
            None => println!("{}", lang.pick("nothing is waiting", "nada está esperando")),
        }
    }
    for view in jobs {
        let reason = reason(lang, view).map_or_else(String::new, |reason| format!(": {reason}"));
        println!("{} ({}) {}{reason}", view.id, view.label, state(lang, picture.mode, view));
    }
    Ok(0)
}

pub fn follow(home: &Home, lang: Lang) -> Result<i32> {
    let live = stdout().is_terminal();
    loop {
        let text = match client::look(home) {
            Ok(picture) => draw(lang, &picture),
            // It may just be restarting.
            Err(trouble @ (Trouble::Away | Trouble::Slow)) => format!("{}\n", trouble.say(lang)),
            Err(trouble) => bail!(trouble.say(lang)),
        };
        let mut out = stdout().lock();
        // Clears after drawing over, so that it does not blink.
        let drawn =
            if live { write!(out, "\x1b[H{}\x1b[J", text.replace('\n', "\x1b[K\n")) } else { writeln!(out, "{text}") };
        if drawn.and_then(|()| out.flush()).is_err() {
            return Ok(0);
        }
        drop(out);
        sleep(Duration::from_secs(if live { 1 } else { 10 }));
    }
}

pub fn summary(home: &Home, lang: Lang, hours: u32, json: bool) -> Result<i32> {
    match ask(home, lang, &ToService::Report { hours })? {
        ToClient::Report(report) if json => println!("{}", serde_json::to_string_pretty(&report)?),
        ToClient::Report(report) => print!("{}", sum_up(lang, &report)),
        other => bail!("unexpected answer: {other:?}"),
    }
    Ok(0)
}

/// The number of a job that is named by its number or, when it is detached, by its name.
fn number_of(jobs: &[JobView], lang: Lang, job: &str) -> Result<JobId> {
    if let Ok(number) = job.parse() {
        return Ok(number);
    }
    let found = jobs.iter().find(|view| view.name.as_deref() == Some(job));
    found.map(|view| view.id).with_context(|| no_such_job(lang, job))
}

/// The name of a detached job that is still there, from its number or its name.
pub fn name_of(home: &Home, lang: Lang, job: &str) -> Result<String> {
    let Ok(number) = job.parse::<JobId>() else { return Ok(job.to_owned()) };
    let picture = look(home, lang)?;
    let found = picture.jobs.into_iter().find(|view| view.id == number).and_then(|view| view.name);
    found.with_context(|| {
        lang.pick(
            format!("job {number} was not started with `--detach`, or it is over: use the name it was given"),
            format!("o trabalho {number} não foi aberto com `--detach`, ou já acabou: use o nome que ele recebeu"),
        )
    })
}

fn no_such_job(lang: Lang, job: impl std::fmt::Display) -> String {
    format!("{} {job}", lang.pick("there is no job", "não existe o trabalho"))
}

pub fn stop(home: &Home, lang: Lang, job: &str) -> Result<i32> {
    let jobs = look(home, lang)?.jobs;
    let job = number_of(&jobs, lang, job)?;
    let top = top_of(&jobs, job);
    ask(home, lang, &ToService::Stop { job })?;
    println!(
        "{}",
        match top == job {
            true => lang.pick(format!("ending job {job}"), format!("encerrando o trabalho {job}")),
            false => lang.pick(
                format!("ending job {top} and everything it started, job {job} included"),
                format!("encerrando o trabalho {top} e tudo que ele abriu, inclusive o {job}"),
            ),
        }
    );
    Ok(0)
}

/// The job that ends when somebody stops this one. What runs inside of another ends together with it.
fn top_of(jobs: &[JobView], job: JobId) -> JobId {
    let find = |id| jobs.iter().find(|view| view.id == id);
    let above = |view: &&JobView| find(view.parent?).filter(|above| above.id < view.id && !above.agent);
    let running = find(job).filter(|view| view.state != Doing::Waiting);
    std::iter::successors(running, above).last().map_or(job, |top| top.id)
}

fn explain(lang: Lang, mode: Mode) -> &'static str {
    match mode {
        Mode::Off => lang.pick("off: it does nothing", "off: não faz nada"),
        Mode::Observe => lang.pick(
            "observe: it holds nothing, and writes down what it would have held",
            "observe: não segura nada, e anota o que teria segurado",
        ),
        Mode::Queue => lang.pick("queue: heavy work waits for its turn", "queue: o trabalho pesado espera a vez"),
        Mode::Full => lang.pick(
            "full: heavy work waits for its turn, and is paused or ended when memory runs out",
            "full: o trabalho pesado espera a vez, e é pausado ou encerrado quando a memória acaba",
        ),
    }
}

pub fn show_mode(home: &Home, settings: &Settings, lang: Lang) -> Result<i32> {
    let picture = client::look(home);
    println!("{}", explain(lang, picture.as_ref().map_or(settings.mode, |picture| picture.mode)));
    if let Err(trouble) = picture {
        text::say(trouble.say(lang));
    }
    Ok(0)
}

pub fn set_mode(home: &Home, lang: Lang, mode: Mode) -> Result<i32> {
    let asked = client::ask(home, &ToService::SetMode { mode }, PATIENCE);
    match &asked {
        Ok(_) => {}
        // It has to work even when the service does not.
        Err(Trouble::Away | Trouble::Slow | Trouble::Fenced) => settings::change(home, "mode", mode.name())?,
        Err(trouble) => bail!(trouble.say(lang)),
    }
    println!("{}", explain(lang, mode));
    if let Err(trouble) = asked
        && mode != Mode::Off
    {
        text::say(trouble.say(lang));
    }
    Ok(0)
}

/// The service looks once per second, and is late on a busy computer.
const IN_USE: Millis = 3 * SECOND;

fn state(lang: Lang, mode: Mode, view: &JobView) -> String {
    match view.state {
        Doing::Waiting => lang.pick("waiting", "na fila").into(),
        Doing::Running if view.adopted => lang.pick("running (counted only)", "rodando (só contado)").into(),
        Doing::Running if view.agent => lang.pick("open", "aberto").into(),
        Doing::Running => lang.pick("running", "rodando").into(),
        Doing::Paused => lang.pick("paused", "pausado").into(),
        Doing::Ending => lang.pick("ending", "encerrando").into(),
        Doing::Warm if view.state_for < IN_USE => lang.pick("in use", "em uso").into(),
        Doing::Warm => {
            let time = show_time(view.state_for);
            let idle = lang.pick(format!("idle for {time}"), format!("sem uso há {time}"));
            let closes = if mode < Mode::Queue { "" } else { lang.pick(", closes by itself", ", fecha sozinho") };
            idle + closes
        }
    }
}

/// Why a job stands still.
fn reason(lang: Lang, view: &JobView) -> Option<String> {
    match view.state {
        Doing::Waiting => view.block.as_ref().map(|block| text::block(lang, block)),
        Doing::Paused => {
            let time = show_time(view.state_for);
            Some(lang.pick(
                format!("for {time}, because the computer is short of memory; it goes on by itself"),
                format!("há {time}, porque o Mac está com pouca memória; continua sozinho"),
            ))
        }
        _ => None,
    }
}

/// Lines up the columns. The last one is left as it is.
fn table(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let width = |column: usize| rows.iter().filter_map(|row| row.get(column)).map(|cell| cell.chars().count()).max();
    let widths: Vec<usize> = (0..columns).map(|column| width(column).unwrap_or(0)).collect();
    let mut text = String::new();
    for row in rows {
        let mut line = String::from("  ");
        for (cell, width) in row.iter().zip(&widths) {
            line.push_str(cell);
            line.extend(std::iter::repeat_n(' ', width - cell.chars().count() + 2));
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text
}

pub fn draw(lang: Lang, picture: &Picture) -> String {
    let reading = &picture.reading;
    let color = text::color(lang, picture.color);
    let mut text = if lang == Lang::Pt {
        format!(
            "Computador {color} · em uso {} de {} · {} para trabalhos · disco {} · swap {}\n",
            text::size(lang, reading.demand),
            text::size(lang, reading.ram),
            text::size(lang, picture.free),
            text::size(lang, reading.disk_free),
            text::size(lang, reading.swap)
        )
    } else {
        format!(
            "Computer {color} · {} of {} in use · {} for jobs · disk {} · swap {}\n",
            text::size(lang, reading.demand),
            text::size(lang, reading.ram),
            text::size(lang, picture.free),
            text::size(lang, reading.disk_free),
            text::size(lang, reading.swap)
        )
    };
    text.push_str(explain(lang, picture.mode));
    text.push('\n');

    let mut jobs: Vec<&JobView> = picture.jobs.iter().collect();
    jobs.sort_by_key(|job| (job.state == Doing::Waiting, job.place, job.id));
    if jobs.is_empty() {
        text.push_str(lang.pick("\nNo jobs.\n", "\nNenhum trabalho.\n"));
    } else {
        let head = lang.pick(
            ["JOB", "WHAT", "PROJECT", "STATE", "TIME", "MEMORY"],
            ["Nº", "O QUE", "PROJETO", "ESTADO", "TEMPO", "MEMÓRIA"],
        );
        let mut rows = vec![head.map(str::to_owned).to_vec()];
        for job in jobs {
            let waiting = job.state == Doing::Waiting;
            let memory = if waiting {
                text::size(lang, job.reserve)
            } else {
                format!("{} / {}", text::size(lang, job.used), text::size(lang, job.reserve))
            };
            rows.push(vec![
                job.id.to_string(),
                job.label.clone(),
                job.project.clone().unwrap_or_default(),
                state(lang, picture.mode, job),
                show_time(if waiting { job.waited } else { job.ran }),
                memory,
            ]);
            // These can be long, so each goes on a line of its own.
            let result = job.name.as_ref().map(|name| format!("powercrew wait {name}"));
            rows.extend(reason(lang, job).into_iter().chain(result).map(|note| vec![format!("\0{note}")]));
        }
        text.push('\n');
        text.push_str(&with_notes(&rows));
    }

    if !picture.outside.is_empty() {
        let title = lang.pick("\nOpened by you, never touched:\n", "\nAbertos por você, nunca mexo:\n");
        text.push_str(title);
        let rows: Vec<Vec<String>> =
            picture.outside.iter().map(|one| vec![one.kind.clone(), text::size(lang, one.used)]).collect();
        text.push_str(&table(&rows));
    }
    text
}

/// A table where some rows are a note about the row above.
fn with_notes(rows: &[Vec<String>]) -> String {
    let note = |row: &Vec<String>| row[0].strip_prefix('\0').map(str::to_owned);
    let plain: Vec<Vec<String>> = rows.iter().filter(|row| note(row).is_none()).cloned().collect();
    let lined_up = table(&plain);
    let mut lines = lined_up.lines();
    let mut text = String::new();
    for row in rows {
        match note(row) {
            Some(note) => text.push_str(&format!("      ↳ {note}\n")),
            None => {
                text.push_str(lines.next().unwrap_or_default());
                text.push('\n');
            }
        }
    }
    text
}

pub fn sum_up(lang: Lang, report: &Report) -> String {
    let pt = lang == Lang::Pt;
    if report.recorded < MINUTE {
        return lang.pick("Nothing was recorded yet.\n", "Ainda não há nada anotado.\n").into();
    }
    let recorded = show_time(report.recorded);
    let hours = match report.hours {
        1 => lang.pick("Last hour", "Última hora").to_owned(),
        hours => lang.pick(format!("Last {hours}h"), format!("Últimas {hours}h")),
    };
    let mut text =
        lang.pick(format!("{hours} ({recorded} recorded)\n\n"), format!("{hours} ({recorded} de anotações)\n\n"));
    let colors = [
        powercrew_core::pressure::Color::Green,
        powercrew_core::pressure::Color::Yellow,
        powercrew_core::pressure::Color::Orange,
        powercrew_core::pressure::Color::Red,
    ];
    let rows: Vec<Vec<String>> = colors
        .into_iter()
        .zip(report.colors)
        .map(|(color, time)| vec![text::color(lang, color).to_owned(), show_time(time)])
        .collect();
    text.push_str(&table(&rows));
    let (most, ram, swap) =
        (text::size(lang, report.highest_demand), text::size(lang, report.ram), text::size(lang, report.highest_swap));
    let level = report.lowest_level.unwrap_or(100);
    text.push_str(&if pt {
        format!("\nPico de memória {most} de {ram}, swap {swap}, menor nível do sistema {level}%\n")
    } else {
        format!("\nHighest memory {most} of {ram}, swap {swap}, lowest system level {level}%\n")
    });

    if !report.kinds.is_empty() {
        let head =
            lang.pick(["KIND", "RUNS", "PEAK", "LONGEST", "WAITED"], ["TIPO", "VEZES", "PICO", "MAIS LONGO", "ESPERA"]);
        let mut rows = vec![head.map(str::to_owned).to_vec()];
        rows.extend(report.kinds.iter().map(|kind| {
            vec![
                kind.kind.clone(),
                kind.runs.to_string(),
                text::size(lang, kind.highest_peak),
                show_time(kind.longest),
                show_time(kind.waited),
            ]
        }));
        text.push('\n');
        text.push_str(&table(&rows));
    }
    for (observed, title) in [
        (false, lang.pick("\nHeld:\n", "\nSegurou:\n")),
        (true, lang.pick("\nWould have held:\n", "\nTeria segurado:\n")),
    ] {
        let rows: Vec<Vec<String>> = report
            .held
            .iter()
            .filter(|held| held.observed == observed)
            .map(|held| vec![format!("{}×", held.times), held.kind.clone(), text::reason(lang, &held.why).to_owned()])
            .collect();
        if !rows.is_empty() {
            text.push_str(title);
            text.push_str(&table(&rows));
        }
    }
    let (paused, ended, refused) = (report.frozen, report.ended, report.refused);
    text.push_str(&if pt {
        format!("\nPausou {paused}, encerrou {ended}, recusou {refused}\n")
    } else {
        format!("\nPaused {paused}, ended {ended}, refused {refused}\n")
    });
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use powercrew_core::governor::{Block, Limits};
    use powercrew_core::pressure::{Color, Reading};
    use powercrew_core::proto::{HeldReport, KindReport, OutsideView};
    use powercrew_core::units::GB;

    fn view(id: JobId, state: Doing) -> JobView {
        JobView {
            id,
            kind: "unity".into(),
            label: "unity test".into(),
            project: Some("game".into()),
            priority: Default::default(),
            state,
            state_for: 65_000,
            name: None,
            adopted: false,
            agent: false,
            parent: None,
            waited: 65_000,
            ran: 5_000,
            reserve: 8 * GB,
            used: 3 * GB,
            peak: 3 * GB,
            place: None,
            block: None,
            attempt: 0,
        }
    }

    fn picture(jobs: Vec<JobView>) -> Picture {
        let reading = Reading {
            ram: 36 * GB,
            demand: 12 * GB,
            level: 70,
            swap: 0,
            disk_free: 200 * GB,
            disk_total: 1000 * GB,
            hot: false,
        };
        Picture {
            version: "1".into(),
            mode: Mode::Queue,
            up: 1,
            reading,
            color: Color::Green,
            swap_growing: false,
            limits: Limits::for_machine(36 * GB, 1000 * GB),
            background: 9 * GB,
            committed: 8 * GB,
            free: 11 * GB,
            on_power: Some(true),
            jobs,
            outside: vec![OutsideView { kind: "unity".into(), used: 4 * GB, window: true }],
        }
    }

    #[test]
    fn the_picture_says_who_waits_and_why() {
        let block = Some(Block::Resource { name: "gpu".into(), jobs: vec![1], outside: false });
        let waiting = JobView { place: Some(1), block, ..view(2, Doing::Waiting) };
        let text = draw(Lang::Pt, &picture(vec![waiting, view(1, Doing::Running)]));
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].contains("verde") && lines[0].contains("12,0 GB de 36,0 GB"), "{text}");
        assert!(lines[4].contains("rodando") && lines[4].contains("3,0 GB / 8,0 GB"), "{text}");
        assert!(lines[5].contains("na fila") && lines[5].contains("1m 05s"), "{text}");
        assert!(lines[6].contains("placa de vídeo está em uso pelo trabalho 1"), "{text}");
        assert!(text.contains("nunca mexo:\n  unity  4,0 GB"), "{text}");
        assert!(draw(Lang::En, &picture(vec![])).contains("No jobs."));
        let paused = JobView { name: Some("job-1".into()), ..view(3, Doing::Paused) };
        let text = draw(Lang::En, &picture(vec![paused]));
        assert!(text.contains("↳ for 1m 05s, because the computer is short of memory"), "{text}");
        assert!(text.contains("↳ powercrew wait job-1"), "{text}");
    }

    #[test]
    fn a_warm_editor_says_whether_somebody_works_in_it_and_whether_it_closes() {
        let says = |state_for, mode| {
            let editor = JobView { state_for, ..view(1, Doing::Warm) };
            draw(Lang::Pt, &Picture { mode, ..picture(vec![editor]) })
        };
        let used = says(900, Mode::Full);
        assert!(used.contains("em uso ") && !used.contains("fecha"), "{used}");
        for mode in [Mode::Queue, Mode::Full] {
            assert!(says(65_000, mode).contains("sem uso há 1m 05s, fecha sozinho"), "{}", says(65_000, mode));
        }
        for mode in [Mode::Off, Mode::Observe] {
            let idle = says(65_000, mode);
            assert!(idle.contains("sem uso há 1m 05s ") && !idle.contains("fecha"), "{idle}");
        }
    }

    #[test]
    fn a_stop_names_the_job_that_really_ends() {
        let inside = |id, parent, state| JobView { parent: Some(parent), ..view(id, state) };
        let agent = JobView { agent: true, ..view(1, Doing::Running) };
        let jobs = vec![
            agent,
            inside(2, 1, Doing::Running),
            inside(3, 2, Doing::Paused),
            inside(4, 3, Doing::Running),
            inside(5, 2, Doing::Waiting),
        ];
        for (job, ends) in [(1, 1), (2, 2), (3, 2), (4, 2), (5, 5), (9, 9)] {
            assert_eq!(top_of(&jobs, job), ends, "{job}");
        }
    }

    #[test]
    fn the_summary_tells_held_from_would_have_held() {
        let held = |why: &str, observed| HeldReport { kind: "unity".into(), why: why.into(), times: 3, observed };
        let report = Report {
            hours: 24,
            recorded: 60 * MINUTE,
            colors: [50 * MINUTE, 10 * MINUTE, 0, 0],
            lowest_level: Some(41),
            kinds: vec![KindReport { kind: "unity".into(), runs: 2, highest_peak: 9 * GB, longest: 1, waited: 1 }],
            held: vec![held("memory", true), held("resource", false)],
            ..Report::default()
        };
        let text = sum_up(Lang::En, &report);
        let (first, second) = (text.find("\nHeld:").unwrap(), text.find("Would have held:").unwrap());
        assert!(text[first..second].contains("in use"), "{text}");
        assert!(text[second..].contains("memory"), "{text}");
        assert!(sum_up(Lang::Pt, &Report::default()).contains("Ainda não"));
        let last_hour = Report { hours: 1, ..report };
        assert!(sum_up(Lang::Pt, &last_hour).starts_with("Última hora ("));
        assert!(sum_up(Lang::En, &last_hour).starts_with("Last hour ("));
    }
}
