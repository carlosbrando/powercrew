//! `crew.db` and nothing else. What belongs together is written together, so a cut at any moment leaves the state from
//! before or the one from after.

use std::path::Path;

use anyhow::{Context, Result, bail};
use rusqlite::Connection;

const SCHEMA: &str = include_str!("schema.sql");
const VERSION: i32 = 1;

pub struct Store {
    db: Connection,
}

impl Store {
    /// Opens it, or makes it. Unlike the statistics, a damaged one is never replaced: it holds the words of the owner. One
    /// of a newer Powercrew is left alone.
    pub fn open(path: &Path) -> Result<Store> {
        let mut db = Connection::open(path).context("cannot open crew.db")?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // The phone forgets a message when it hears that it was saved, so by then it has to be on the disk.
        db.pragma_update(None, "synchronous", "FULL")?;
        // Without this macOS leaves it in the memory of the disk. Elsewhere it changes nothing.
        db.pragma_update(None, "fullfsync", true)?;
        db.pragma_update(None, "checkpoint_fullfsync", true)?;
        db.pragma_update(None, "foreign_keys", true)?;
        let made = db.transaction()?;
        match made.pragma_query_value(None, "user_version", |row| row.get(0))? {
            0 => {
                made.execute_batch(SCHEMA)?;
                made.pragma_update(None, "user_version", VERSION)?;
                made.commit()?;
            }
            VERSION => drop(made),
            other => bail!("crew.db has version {other}, and this powercrew knows {VERSION}"),
        }
        Ok(Store { db })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn store() -> (tempfile::TempDir, Store) {
        let place = tempfile::tempdir().unwrap();
        let store = Store::open(&place.path().join("crew.db")).unwrap();
        (place, store)
    }

    fn with_request(store: &Store) {
        store
            .db
            .execute_batch(
                "INSERT INTO project (id, name, folder, home, origin, main, added) VALUES (1, 'one', '/a', '/b', 'o', 'main', 0);
                 INSERT INTO request (id, project, work, made_at, since) VALUES (1, 1, '\"change\"', 0, 0);",
            )
            .unwrap();
    }

    #[test]
    fn it_is_made_once_and_kept() {
        let (place, store) = store();
        with_request(&store);
        drop(store);
        let store = Store::open(&place.path().join("crew.db")).unwrap();
        let stage: String = store.db.query_row("SELECT stage FROM request", [], |row| row.get(0)).unwrap();
        assert_eq!(stage, "line");
        let synchronous: i32 = store.db.pragma_query_value(None, "synchronous", |row| row.get(0)).unwrap();
        assert_eq!(synchronous, 2, "what was answered is on the disk");
    }

    #[test]
    fn one_from_a_newer_powercrew_is_left_alone() {
        let (place, store) = store();
        store.db.pragma_update(None, "user_version", VERSION + 1).unwrap();
        drop(store);
        assert!(Store::open(&place.path().join("crew.db")).is_err());
    }

    #[test]
    fn a_damaged_one_is_not_replaced() {
        let place = tempfile::tempdir().unwrap();
        let path = place.path().join("crew.db");
        std::fs::write(&path, "x".repeat(8192)).unwrap();
        assert!(Store::open(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "x".repeat(8192));
    }

    #[test]
    fn the_same_message_is_kept_once_and_a_request_has_one_open_card() {
        let (_place, store) = store();
        with_request(&store);
        let say =
            || store.db.execute("INSERT INTO word (request, who, text, uuid, at) VALUES (1, 'owner', 'x', 'u', 0)", []);
        assert!(say().is_ok() && say().is_err());
        let ask = || store.db.execute("INSERT INTO card (request, kind, made) VALUES (1, '{}', 0)", []);
        assert!(ask().is_ok() && ask().is_err());
        store.db.execute("UPDATE card SET answered = ?1", params![1]).unwrap();
        assert!(ask().is_ok());
    }
}
