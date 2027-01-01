//! What the service remembers: how much each kind of work used, what waited, and how the computer was.
//!
//! Nothing in here can identify a project: names, paths and arguments are turned into a one-way summary first.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use powercrew_core::Millis;
use powercrew_core::governor::JobId;
use powercrew_core::kinds::REMEMBERED;
use powercrew_core::proto::{HeldReport, KindReport, ProcId, Report};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::paths::name_of;
use crate::text;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (name TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;
CREATE TABLE IF NOT EXISTS run (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    work TEXT NOT NULL,
    kind TEXT NOT NULL,
    waited INTEGER NOT NULL,
    ran INTEGER NOT NULL,
    reserve INTEGER NOT NULL,
    peak INTEGER NOT NULL,
    outcome TEXT NOT NULL,
    counts INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS run_work ON run (work, id);
CREATE INDEX IF NOT EXISTS run_at ON run (at);
CREATE TABLE IF NOT EXISTS event (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    what TEXT NOT NULL,
    kind TEXT NOT NULL,
    why TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS event_at ON event (at);
CREATE TABLE IF NOT EXISTS minute (
    at INTEGER PRIMARY KEY,
    level INTEGER NOT NULL,
    demand INTEGER NOT NULL,
    swap INTEGER NOT NULL,
    green INTEGER NOT NULL,
    yellow INTEGER NOT NULL,
    orange INTEGER NOT NULL,
    red INTEGER NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS live (
    job INTEGER PRIMARY KEY,
    pid INTEGER NOT NULL,
    start INTEGER NOT NULL,
    watcher_pid INTEGER NOT NULL,
    watcher_start INTEGER NOT NULL,
    parent INTEGER
) STRICT;
CREATE TABLE IF NOT EXISTS editor_user (
    pid INTEGER NOT NULL,
    start INTEGER NOT NULL,
    job INTEGER NOT NULL,
    PRIMARY KEY (pid, start)
) STRICT;
";

const DAYS_KEPT: u64 = 90;

/// How a job ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    Failed,
    /// Ended to free memory.
    Memory,
    /// Ended for another reason.
    Ended,
    /// Seen from outside, without an exit code.
    Seen,
}

impl Outcome {
    fn name(self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::Failed => "failed",
            Outcome::Memory => "memory",
            Outcome::Ended => "ended",
            Outcome::Seen => "seen",
        }
    }
}

pub struct Run<'a> {
    pub work: &'a str,
    pub kind: &'a str,
    pub waited: Millis,
    pub ran: Millis,
    pub reserve: u64,
    /// What it was thought to need.
    pub expected: u64,
    pub peak: u64,
    pub outcome: Outcome,
}

/// What happened to a job on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// It waited.
    Held,
    /// Observing: it would have waited.
    WouldHold,
    Froze,
    Ended,
    Refused,
}

impl Event {
    fn name(self) -> &'static str {
        match self {
            Event::Held => "held",
            Event::WouldHold => "would_hold",
            Event::Froze => "froze",
            Event::Ended => "ended",
            Event::Refused => "refused",
        }
    }
}

/// One minute of the computer, summed up.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Minute {
    pub level: u8,
    pub demand: u64,
    pub swap: u64,
    /// Time in each colour, from green to red.
    pub colors: [Millis; 4],
}

/// A job that was running when the service last wrote it down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Live {
    pub job: JobId,
    pub root: ProcId,
    /// The same as `root` when nobody speaks for it, which is so for agents and warm Editors.
    pub watcher: ProcId,
    pub parent: Option<JobId>,
}

pub struct Store {
    db: Connection,
    salt: String,
}

impl Store {
    /// Opens the memory. A damaged file is put aside and a new one begins: forgetting is better than not starting.
    pub fn open(path: &Path) -> Result<Store> {
        Store::try_open(path).or_else(|error| {
            if !is_damage(&error) {
                return Err(error);
            }
            let aside = path.with_extension("damaged");
            text::say(format!("{error:#}; starting a new one and keeping the old as {}", name_of(&aside)));
            for (from, to) in [("", ""), ("-wal", "-wal"), ("-shm", "-shm")] {
                let named = |path: &Path, end: &str| {
                    let mut name = path.as_os_str().to_owned();
                    name.push(end);
                    name
                };
                let _ = fs::rename(named(path, from), named(&aside, to));
            }
            Store::try_open(path)?.without_the_past()
        })
    }

    /// For when the disk does not take it: learning is never worth not starting.
    pub fn in_memory() -> Result<Store> {
        Store::try_open(Path::new(":memory:"))?.without_the_past()
    }

    fn without_the_past(self) -> Result<Store> {
        self.db.execute("INSERT INTO meta (name, value) VALUES ('misses_jobs', 'yes')", [])?;
        Ok(self)
    }

    /// Whether jobs may be running that are not in here, because what was known about them is gone.
    pub fn misses_jobs(&self) -> Result<bool> {
        Ok(self.db.query_row("SELECT count(*) FROM meta WHERE name = 'misses_jobs'", [], |row| row.get(0))?)
    }

    /// Everybody who was running had time to present himself.
    pub fn knows_all_jobs(&self) -> Result<()> {
        self.db.execute("DELETE FROM meta WHERE name = 'misses_jobs'", [])?;
        Ok(())
    }

    fn try_open(path: &Path) -> Result<Store> {
        // SQLite repeats the whole path in its message.
        let without_path = |error| match error {
            rusqlite::Error::SqliteFailure(code, _) => rusqlite::Error::SqliteFailure(code, None),
            other => other,
        };
        let db =
            Connection::open(path).map_err(without_path).with_context(|| format!("cannot open {}", name_of(path)))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        db.execute_batch(SCHEMA).with_context(|| format!("{} is damaged", name_of(path)))?;
        // Damage in the middle of the file would only show when somebody reads that part.
        let health: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
        if health != "ok" {
            let damage = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT);
            return Err(rusqlite::Error::SqliteFailure(damage, Some(health)).into());
        }
        let salt: Option<String> =
            db.query_row("SELECT value FROM meta WHERE name = 'salt'", [], |row| row.get(0)).optional()?;
        let salt = match salt {
            Some(salt) => salt,
            None => {
                let salt: String = db.query_row("SELECT hex(randomblob(16))", [], |row| row.get(0))?;
                db.execute("INSERT INTO meta (name, value) VALUES ('salt', ?1)", [&salt])?;
                salt
            }
        };
        Ok(Store { db, salt })
    }

    /// The name under which a piece of work is remembered. The salt keeps somebody with the file from guessing.
    pub fn work(&self, kind: &str, label: &str, project: Option<&str>) -> String {
        let mut hash = Sha256::new();
        for part in [&self.salt, kind, label, project.unwrap_or("")] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        hash.finalize()[..12].iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The latest peaks of this work, the newest first.
    pub fn peaks(&self, work: &str) -> Result<Vec<u64>> {
        let mut query =
            self.db.prepare_cached("SELECT peak FROM run WHERE work = ?1 AND counts ORDER BY id DESC LIMIT ?2")?;
        let peaks = query.query_map(params![work, REMEMBERED as i64], |row| row.get::<_, i64>(0))?;
        Ok(peaks.collect::<Result<Vec<i64>, _>>()?.into_iter().map(|peak| peak as u64).collect())
    }

    pub fn add_run(&self, run: &Run) -> Result<()> {
        // A test that fails to compile uses little, and so does one that was cut short. Neither may teach that the work
        // is small.
        let counts = match run.outcome {
            Outcome::Ok => true,
            _ => run.peak > self.peaks(run.work)?.into_iter().max().unwrap_or(run.expected),
        };
        // Over before anybody could measure it.
        let counts = counts && run.peak > 0;
        self.db
            .prepare_cached(
                "INSERT INTO run (at, work, kind, waited, ran, reserve, peak, outcome, counts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?
            .execute(params![
                wall() as i64,
                run.work,
                run.kind,
                run.waited as i64,
                run.ran as i64,
                run.reserve as i64,
                run.peak as i64,
                run.outcome.name(),
                counts
            ])?;
        Ok(())
    }

    pub fn add_event(&self, what: Event, kind: &str, why: &str) -> Result<()> {
        self.db.prepare_cached("INSERT INTO event (at, what, kind, why) VALUES (?1, ?2, ?3, ?4)")?.execute(params![
            wall() as i64,
            what.name(),
            kind,
            why
        ])?;
        Ok(())
    }

    pub fn add_minute(&self, minute: &Minute) -> Result<()> {
        let [green, yellow, orange, red] = minute.colors.map(|time| time as i64);
        self.db
            .prepare_cached(
                "INSERT INTO minute (at, level, demand, swap, green, yellow, orange, red)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT (at) DO NOTHING",
            )?
            .execute(params![
                wall() as i64,
                minute.level,
                minute.demand as i64,
                minute.swap as i64,
                green,
                yellow,
                orange,
                red
            ])?;
        Ok(())
    }

    pub fn set_live(&self, live: &Live) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT OR REPLACE INTO live (job, pid, start, watcher_pid, watcher_start, parent)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(params![
                live.job as i64,
                live.root.pid,
                live.root.start as i64,
                live.watcher.pid,
                live.watcher.start as i64,
                live.parent.map(|parent| parent as i64)
            ])?;
        Ok(())
    }

    pub fn remove_live(&self, job: JobId) -> Result<()> {
        self.db.prepare_cached("DELETE FROM live WHERE job = ?1")?.execute([job as i64])?;
        Ok(())
    }

    /// The jobs that were running when the service stopped. Each stays here until it is over, so that the next start
    /// finds it too.
    pub fn live(&self) -> Result<Vec<Live>> {
        let mut query =
            self.db.prepare("SELECT job, pid, start, watcher_pid, watcher_start, parent FROM live ORDER BY job")?;
        let rows = query.query_map([], |row| {
            Ok(Live {
                job: row.get::<_, i64>(0)? as JobId,
                root: ProcId { pid: row.get(1)?, start: row.get::<_, i64>(2)? as u64 },
                watcher: ProcId { pid: row.get(3)?, start: row.get::<_, i64>(4)? as u64 },
                parent: row.get::<_, Option<i64>>(5)?.map(|parent| parent as JobId),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A process that works inside the warm Editor of a job.
    pub fn add_editor_user(&self, user: ProcId, editor: JobId) -> Result<()> {
        let query = "INSERT OR REPLACE INTO editor_user (pid, start, job) VALUES (?1, ?2, ?3)";
        self.db.prepare_cached(query)?.execute(params![user.pid, user.start as i64, editor as i64])?;
        Ok(())
    }

    pub fn remove_editor_user(&self, user: ProcId) -> Result<()> {
        let query = "DELETE FROM editor_user WHERE pid = ?1 AND start = ?2";
        self.db.prepare_cached(query)?.execute(params![user.pid, user.start as i64])?;
        Ok(())
    }

    pub fn editor_users(&self) -> Result<Vec<(ProcId, JobId)>> {
        let mut query = self.db.prepare("SELECT pid, start, job FROM editor_user")?;
        let rows = query.query_map([], |row| {
            Ok((ProcId { pid: row.get(0)?, start: row.get::<_, i64>(1)? as u64 }, row.get::<_, i64>(2)? as JobId))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Job numbers go on where they stopped, so that "job 41" means one thing.
    pub fn first_job(&self) -> Result<JobId> {
        let last: Option<String> =
            self.db.query_row("SELECT value FROM meta WHERE name = 'job'", [], |row| row.get(0)).optional()?;
        Ok(last.and_then(|last| last.parse::<JobId>().ok()).map_or(1, |last| last + 1))
    }

    /// A job that comes back can have an old number, and then the largest stays.
    pub fn set_last_job(&self, job: JobId) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT INTO meta (name, value) VALUES ('job', ?1) ON CONFLICT (name) DO UPDATE
                 SET value = excluded.value WHERE CAST(value AS INTEGER) < CAST(excluded.value AS INTEGER)",
            )?
            .execute([job.to_string()])?;
        Ok(())
    }

    pub fn forget_old(&self) -> Result<()> {
        let before = wall().saturating_sub(DAYS_KEPT * 24 * 3600) as i64;
        for table in ["run", "event", "minute"] {
            self.db.execute(&format!("DELETE FROM {table} WHERE at < ?1"), [before])?;
        }
        Ok(())
    }

    pub fn report(&self, hours: u32, ram: u64) -> Result<Report> {
        let since = wall().saturating_sub(u64::from(hours) * 3600) as i64;
        let mut report = self.db.query_row(
            "SELECT coalesce(sum(green), 0), coalesce(sum(yellow), 0), coalesce(sum(orange), 0), coalesce(sum(red), 0),
                    min(level), coalesce(max(demand), 0), coalesce(max(swap), 0)
             FROM minute WHERE at >= ?1",
            [since],
            |row| {
                let time = |index: usize| row.get::<_, i64>(index).map(|time| time as Millis);
                let colors = [time(0)?, time(1)?, time(2)?, time(3)?];
                Ok(Report {
                    hours,
                    recorded: colors.iter().sum(),
                    colors,
                    lowest_level: row.get(4)?,
                    highest_demand: time(5)?,
                    highest_swap: time(6)?,
                    ram,
                    ..Report::default()
                })
            },
        )?;
        let mut kinds = self.db.prepare(
            "SELECT kind, count(*), max(peak), max(ran), sum(waited) FROM run WHERE at >= ?1 GROUP BY kind ORDER BY 3 DESC",
        )?;
        report.kinds = kinds
            .query_map([since], |row| {
                Ok(KindReport {
                    kind: row.get(0)?,
                    runs: row.get(1)?,
                    highest_peak: row.get::<_, i64>(2)? as u64,
                    longest: row.get::<_, i64>(3)? as Millis,
                    waited: row.get::<_, i64>(4)? as Millis,
                })
            })?
            .collect::<Result<_, _>>()?;
        let mut held = self.db.prepare(
            "SELECT kind, why, count(*), what = 'would_hold' FROM event
             WHERE at >= ?1 AND what IN ('held', 'would_hold') GROUP BY kind, why, what ORDER BY 3 DESC, kind, why",
        )?;
        report.held = held
            .query_map([since], |row| {
                Ok(HeldReport { kind: row.get(0)?, why: row.get(1)?, times: row.get(2)?, observed: row.get(3)? })
            })?
            .collect::<Result<_, _>>()?;
        let count = |what: Event| {
            let query = "SELECT count(*) FROM event WHERE at >= ?1 AND what = ?2";
            self.db.query_row(query, params![since, what.name()], |row| row.get::<_, u32>(0))
        };
        (report.frozen, report.ended, report.refused) =
            (count(Event::Froze)?, count(Event::Ended)?, count(Event::Refused)?);
        Ok(report)
    }
}

fn is_damage(error: &anyhow::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    let codes = error.chain().filter_map(|cause| cause.downcast_ref::<rusqlite::Error>());
    codes.filter_map(rusqlite::Error::sqlite_error_code).any(|code| matches!(code, DatabaseCorrupt | NotADatabase))
}

/// Seconds since 1970.
fn wall() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let place = tempfile::tempdir().unwrap();
        let store = Store::open(&place.path().join("db")).unwrap();
        (place, store)
    }

    fn run(work: &str, peak: u64, outcome: Outcome) -> Run<'_> {
        Run { work, kind: "unity", waited: 1_000, ran: 5_000, reserve: 10, expected: 50, peak, outcome }
    }

    #[test]
    fn it_remembers_the_latest_peaks_of_each_work() {
        let (_place, store) = store();
        for peak in [900, 1, 2, 3, 4, 5] {
            store.add_run(&run("a", peak, Outcome::Ok)).unwrap();
        }
        store.add_run(&run("b", 77, Outcome::Ok)).unwrap();
        assert_eq!(store.peaks("a").unwrap(), [5, 4, 3, 2, 1]);
        assert_eq!(store.peaks("b").unwrap(), [77]);
        assert_eq!(store.peaks("c").unwrap(), [] as [u64; 0]);
    }

    #[test]
    fn failures_teach_only_when_they_used_more() {
        let (_place, store) = store();
        for outcome in [Outcome::Failed, Outcome::Memory, Outcome::Ended, Outcome::Seen] {
            store.add_run(&run("new", 49, outcome)).unwrap();
            assert_eq!(store.peaks("new").unwrap(), [] as [u64; 0], "{outcome:?}");
        }
        store.add_run(&run("new", 60, Outcome::Memory)).unwrap();
        assert_eq!(store.peaks("new").unwrap(), [60]);
        store.add_run(&run("a", 100, Outcome::Ok)).unwrap();
        for _ in 0..6 {
            store.add_run(&run("a", 5, Outcome::Failed)).unwrap();
        }
        assert_eq!(store.peaks("a").unwrap(), [100]);
        store.add_run(&run("a", 300, Outcome::Failed)).unwrap();
        store.add_run(&run("a", 200, Outcome::Memory)).unwrap();
        assert_eq!(store.peaks("a").unwrap(), [300, 100]);
    }

    #[test]
    fn a_work_has_a_name_that_says_nothing() {
        let (_place, one) = store();
        let (_other_place, other) = store();
        let name = one.work("unity", "unity test", Some("/games/one"));
        assert_eq!(name, one.work("unity", "unity test", Some("/games/one")));
        assert_ne!(name, one.work("unity", "unity build", Some("/games/one")));
        assert_ne!(name, other.work("unity", "unity test", Some("/games/one")), "each computer has its own salt");
        assert!(name.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn it_sums_up_the_last_hours() {
        let (_place, store) = store();
        store.add_run(&run("a", 100, Outcome::Ok)).unwrap();
        store.add_run(&run("a", 300, Outcome::Ok)).unwrap();
        store.add_minute(&Minute { level: 44, demand: 9, swap: 3, colors: [50_000, 10_000, 0, 0] }).unwrap();
        store.add_event(Event::WouldHold, "unity", "memory").unwrap();
        store.add_event(Event::WouldHold, "unity", "memory").unwrap();
        store.add_event(Event::Held, "blender", "resource").unwrap();
        store.add_event(Event::Froze, "blender", "").unwrap();
        let report = store.report(24, 16).unwrap();
        assert_eq!((report.recorded, report.lowest_level, report.highest_demand), (60_000, Some(44), 9));
        assert_eq!((report.kinds.len(), report.kinds[0].runs, report.kinds[0].highest_peak), (1, 2, 300));
        assert_eq!((report.held.len(), report.held[0].times, report.held[0].observed), (2, 2, true));
        assert_eq!((report.frozen, report.ended), (1, 0));
        store.forget_old().unwrap();
        assert_eq!(store.report(24, 16).unwrap(), report, "what is recent stays");
    }

    #[test]
    fn an_empty_memory_has_a_report_too() {
        let (_place, store) = store();
        let report = store.report(24, 16).unwrap();
        assert_eq!((report.recorded, report.lowest_level), (0, None));
    }

    #[test]
    fn a_damaged_file_is_put_aside() {
        let place = tempfile::tempdir().unwrap();
        let path = place.path().join("db");
        fs::write(&path, "this is not a database, and it is long enough to be noticed ".repeat(50)).unwrap();
        let store = Store::open(&path).unwrap();
        store.add_run(&run("a", 1, Outcome::Ok)).unwrap();
        assert!(path.with_extension("damaged").exists());
    }

    #[test]
    fn damage_in_the_middle_of_the_file_is_found_at_once() {
        let place = tempfile::tempdir().unwrap();
        let path = place.path().join("db");
        for table in ["live", "run", "event", "minute", "meta"] {
            let page: u32 = {
                let store = Store::open(&path).unwrap();
                store.add_run(&run("a", 1, Outcome::Ok)).unwrap();
                store.db.pragma_update(None, "wal_checkpoint", "TRUNCATE").unwrap();
                let query = "SELECT rootpage FROM sqlite_schema WHERE name = ?1";
                store.db.query_row(query, [table], |row| row.get(0)).unwrap()
            };
            let mut bytes = fs::read(&path).unwrap();
            bytes[(page as usize - 1) * 4096..][..4096].fill(0x5a);
            fs::write(&path, bytes).unwrap();
            let _ = fs::remove_file(path.with_extension("damaged"));
            Store::open(&path).unwrap().live().unwrap();
            assert!(path.with_extension("damaged").exists(), "{table}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_said_by_its_name() {
        let place = tempfile::tempdir().unwrap();
        let error = Store::open(&place.path().join("secret/db")).err().unwrap();
        assert!(format!("{error:#}").starts_with("cannot open db: "), "{error:#}");
        assert!(!format!("{error:#}").contains("secret"), "{error:#}");
    }

    #[test]
    fn numbers_and_running_jobs_survive_a_restart() {
        let place = tempfile::tempdir().unwrap();
        let path = place.path().join("db");
        let live =
            Live { job: 41, root: ProcId { pid: 5, start: 6 }, watcher: ProcId { pid: 4, start: 5 }, parent: Some(39) };
        let alone = Live { job: 38, parent: None, ..live };
        let user = ProcId { pid: 7, start: 8 };
        {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.first_job().unwrap(), 1);
            store.set_last_job(41).unwrap();
            store.set_last_job(9).unwrap();
            store.set_live(&live).unwrap();
            store.set_live(&Live { job: 40, ..live }).unwrap();
            store.set_live(&alone).unwrap();
            store.remove_live(40).unwrap();
            store.add_editor_user(user, 38).unwrap();
        }
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.first_job().unwrap(), 42, "a number is never given out again");
            assert_eq!(store.live().unwrap(), [alone, live]);
            assert_eq!(store.editor_users().unwrap(), [(user, 38)]);
        }
        let store = Store::open(&path).unwrap();
        store.remove_editor_user(user).unwrap();
        assert_eq!(store.editor_users().unwrap(), []);
    }

    #[test]
    fn a_memory_that_lost_its_past_says_so_until_everybody_is_back() {
        let (place, store) = store();
        assert!(!store.misses_jobs().unwrap());
        assert!(Store::in_memory().unwrap().misses_jobs().unwrap());
        drop(store);
        let path = place.path().join("db");
        fs::write(&path, "this is not a database, and it is long enough to be noticed ".repeat(50)).unwrap();
        for _ in 0..2 {
            assert!(Store::open(&path).unwrap().misses_jobs().unwrap());
        }
        Store::open(&path).unwrap().knows_all_jobs().unwrap();
        assert!(!Store::open(&path).unwrap().misses_jobs().unwrap());
    }
}
