//! Where the crew keeps its things, next to the rest. `paths.rs` knows their names, so that `uninstall` does too.

use std::path::PathBuf;

use crate::paths::Home;

impl Home {
    /// The words of the owner, the projects and the requests.
    pub fn crew_database(&self) -> PathBuf {
        self.folder().join("crew.db")
    }

    /// What goes into each round and what comes out.
    pub fn crew_rounds(&self) -> PathBuf {
        self.folder().join("crew/rounds")
    }

    /// What goes into each step and what comes out.
    pub fn crew_steps(&self) -> PathBuf {
        self.folder().join("crew/steps")
    }

    /// Pictures of the owner, and the pictures and films of the steps.
    pub fn crew_files(&self) -> PathBuf {
        self.folder().join("crew/files")
    }

    /// One folder for each account of Claude Code and Codex, which those programs fill.
    pub fn accounts(&self) -> PathBuf {
        self.folder().join("accounts")
    }

    pub fn push_key(&self) -> PathBuf {
        self.folder().join("push.key")
    }
}
