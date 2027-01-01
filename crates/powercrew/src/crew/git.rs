//! git and `gh`. Every command runs without the hooks of the project, and every one can be repeated.
#![expect(clippy::todo, unused_variables, reason = "the commands are still to be written")]

use std::path::{Path, PathBuf};

use anyhow::Result;
use powercrew_core::crew::recipe::Place;
use powercrew_core::crew::{Change, Commit, RequestId, Version};

/// The folder that the crew works in for one project: its own bare clone in `repo.git`, a folder for each request and one
/// for each place.
#[derive(Clone, Debug)]
pub struct Repository {
    pub home: PathBuf,
    /// The name of the main branch.
    pub main: String,
}

pub struct Snapshot {
    pub head: Version,
    /// What could not be saved and why: a repository inside of it, a file over 95 MB outside of LFS, an ignored one over
    /// 1 MB. All the rest is saved.
    pub unsaved: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Joined {
    Clean(Version),
    /// The files that meet.
    Clash(Vec<String>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Pushed {
    Yes,
    /// Main is another one by now.
    Moved,
    /// The server does not let anybody push there.
    Protected,
    /// Nobody knows whether it arrived. `has` tells, after a `fetch`.
    Unknown,
}

impl Repository {
    /// The folder of a request.
    pub fn request(&self, request: RequestId) -> PathBuf {
        self.home.join(format!("r{request}"))
    }

    /// The folder of a place of the recipe, or `SUM` and `CHAT`.
    pub fn place(&self, name: &str) -> PathBuf {
        self.home.join(name)
    }

    pub fn bare(&self) -> PathBuf {
        self.home.join("repo.git")
    }

    /// Makes the clone from that of the owner, which stays as it is, and shares its large files.
    pub fn create(&self, from: &Path) -> Result<()> {
        todo!()
    }

    /// Brings the news of the server and says what main is. An error is most often the network.
    pub fn fetch(&self) -> Result<Version> {
        todo!()
    }

    /// Makes the folder and the branch of a request, without the large files.
    pub fn make_folder(&self, request: RequestId, from: &Commit) -> Result<()> {
        todo!()
    }

    /// Takes over the folder of another program: saves what is not saved there, in a commit of ours and without moving its
    /// branch, and brings it here.
    pub fn take(&self, folder: &Path) -> Result<Version> {
        todo!()
    }

    /// Saves all that is in the folder of a request. Without news it is the head from before.
    pub fn snapshot(&self, request: RequestId, message: &str) -> Result<Snapshot> {
        todo!()
    }

    /// Throws away what a reviewer changed.
    pub fn reset(&self, request: RequestId, head: &Commit) -> Result<()> {
        todo!()
    }

    /// Removes the folder, after all of it was saved in a ref and read back. An error means that it is still there. The
    /// branch stays for 14 days, and older ones go now.
    pub fn remove_folder(&self, request: RequestId) -> Result<()> {
        todo!()
    }

    pub fn changes(&self, from: &Commit, to: &Commit) -> Result<Vec<Change>> {
        todo!()
    }

    /// Where both began to differ.
    pub fn began(&self, one: &Commit, other: &Commit) -> Result<Version> {
        todo!()
    }

    /// A text file of a version. `None` when it is not there.
    pub fn read(&self, commit: &Commit, path: &str) -> Result<Option<String>> {
        todo!()
    }

    /// Joins two versions without a folder. Where both changed a file that is `made`, main's copy is taken. Scenes are never
    /// joined as plain text. The first parent of the sum is `main`.
    pub fn join(&self, main: &Commit, head: &Commit, made: &dyn Fn(&str) -> bool, message: &str) -> Result<Joined> {
        todo!()
    }

    /// Puts main into the folder of a request and leaves the marks where they meet. Made files have main's copy. The next
    /// snapshot has both as parents.
    pub fn bring_main(&self, request: RequestId, main: &Commit, made: &dyn Fn(&str) -> bool) -> Result<()> {
        todo!()
    }

    /// Main without what `landed` brought, and with all that came later.
    pub fn undo(&self, main: &Commit, landed: &Commit, message: &str) -> Result<Joined> {
        todo!()
    }

    /// A sum with these files from `folder` in it. It has the same parents.
    pub fn with_files(&self, sum: &Version, folder: &Path, files: &[String]) -> Result<Version> {
        todo!()
    }

    /// Whether main has this commit, as of the last `fetch`.
    pub fn has(&self, commit: &Commit) -> Result<bool> {
        todo!()
    }

    /// Pushes to main: the large files first, then the commit, and never by force.
    pub fn push(&self, sum: &Commit) -> Result<Pushed> {
        todo!()
    }

    /// Pushes the branch of a request and opens a pull request for it, or finds the one that is there. Says its address.
    /// Nothing waits for it.
    pub fn open_pull(&self, request: RequestId, title: &str, body: &str) -> Result<String> {
        todo!()
    }

    /// Moves the folder of a place to a version, and makes it if there is none. Whatever somebody left there is thrown
    /// away, except what the place keeps.
    pub fn move_place(&self, name: &str, place: &Place, to: &Version) -> Result<()> {
        todo!()
    }
}

/// A light folder for steps that need no place and run on a sum.
pub const SUM: &str = "sum";
/// Main, for the manager to read.
pub const CHAT: &str = "chat";

/// What is missing in the git of this computer, tried in a folder of its own. `None`: it can do everything.
pub fn missing() -> Option<String> {
    todo!()
}
