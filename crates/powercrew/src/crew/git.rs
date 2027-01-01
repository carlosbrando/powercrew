//! git and `gh`. Every command runs without the hooks of the project, and every one can be repeated.

mod program;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};
use powercrew_core::crew::recipe::Place;
use powercrew_core::crew::{Change, Commit, RequestId, Tree, Version};
use powercrew_core::units::MB;
use program::{LIMIT, LIMIT_OF_LARGE, Said, ask, ask_with, program, run, says_yes};

/// git holds the lock of a ref for a moment. One that is older belongs to a git that was killed.
const LOCK: Duration = Duration::from_secs(5);
/// GitHub refuses files of 100 MB.
const LARGEST: u64 = 95 * MB;
const LARGEST_IGNORED: u64 = MB;
const KEPT: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// Without the hooks, as they are programs of the project. A large file is small in git, so git must neither join two of
/// them nor count their lines. The agents use this too when they look at their changes.
const SETTINGS: &str = r#"
[core]
	hooksPath = /dev/null
	fsmonitor = false
	fsync = committed,loose-object,reference
[filter "lfs"]
	clean = git-lfs clean -- %f
	smudge = git-lfs smudge -- %f
	process = git-lfs filter-process
	required = true
[merge "lfs"]
	driver = false
[diff "lfs"]
	binary = true
"#;
/// Joining two scenes line by line gives a file that Unity may still open, with objects missing.
const ATTRIBUTES: &str = "*.unity -merge\n";
/// Pictures of the owner for the agent.
const IGNORED: &str = "/.powercrew/\n";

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
    /// 1 MB. All the rest is saved, except what the project itself calls rubbish: small ignored files, and folders that it
    /// ignores as a whole, such as the one that a compiler fills.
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
        if self.bare().exists() {
            return Ok(());
        }
        let owner = PathBuf::from(ask_clone(from, &["--git-common-dir"])?);
        let new = self.home.join("repo.git.new");
        remove(&new)?;
        fs::create_dir_all(&self.home)?;
        ask(program("git").env("GIT_DEFAULT_REF_FORMAT", "files").args(["init", "--bare", "--template="]).arg(&new))?;
        let git = || git(&new, &new);
        File::options().append(true).open(new.join("config"))?.write_all(SETTINGS.as_bytes())?;
        for name in ["remote.origin.url", "remote.origin.pushurl", "core.sshCommand", "lfs.url", "lfs.pushurl"] {
            let value = run(program("git").current_dir(from).args(["config", "--get", name]), "", LIMIT)?;
            ensure!(value.code == 0 || name != "remote.origin.url", "this clone has no `origin`");
            if value.code == 0 {
                ask(git().args(["config", name, value.text.trim_end()]))?;
            }
        }
        fs::create_dir_all(new.join("info"))?;
        fs::write(new.join("info/attributes"), ATTRIBUTES)?;
        fs::write(new.join("info/exclude"), IGNORED)?;
        ask(git().args(["symbolic-ref", "HEAD", &self.main_ref()]))?;

        // This only saves a long download. When the owner has no such branch yet, `fetch` brings it.
        ask(git().args(["config", "remote.origin.fetch", &self.news()]))?;
        let main = format!("+{0}:{0}", self.main_ref());
        let seeded = run(git().args(["fetch", "--no-tags"]).arg(&owner).arg(main), "", LIMIT_OF_LARGE)?;
        if seeded.code == 0 && uses_large_files(&new, &self.main_ref())? {
            ask(git().args(["lfs", "version"])).context("git-lfs is missing")?;
        }
        // git-lfs looks for large files next to the objects that a clone borrows from another one. We borrow none, so
        // that the owner can throw his clone away.
        fs::create_dir_all(new.join("owner/objects"))?;
        symlink(owner.join("lfs"), new.join("owner/lfs"))?;
        fs::write(new.join("objects/info/alternates"), format!("{}\n", self.bare().join("owner/objects").display()))?;
        fs::rename(&new, self.bare())?;
        Ok(())
    }

    /// Brings the news of the server and says what main is. An error is most often the network.
    pub fn fetch(&self) -> Result<Version> {
        self.unlock(&self.main_ref())?;
        self.ask(&["fetch", "--no-tags", "origin", &self.news()])?;
        self.version(&self.main_ref())
    }

    /// Makes the folder and the branch of a request, without the large files.
    pub fn make_folder(&self, request: RequestId, from: &Commit) -> Result<()> {
        let name = format!("r{request}");
        if self.admin(&name).join("index").exists() && self.request(request).exists() {
            return Ok(());
        }
        self.set_ref(&branch(request), from)?;
        self.tie(&name, &format!("ref: {}", branch(request)))?;
        self.check_out(&name, &from.0, &[])
    }

    /// Takes over the folder of another program: saves what is not saved there, in a commit of ours and without moving its
    /// branch, and brings it here.
    pub fn take(&self, folder: &Path) -> Result<Version> {
        let folder = PathBuf::from(ask_clone(folder, &["--show-toplevel"])?);
        ask(self.git().args(["fetch", "--no-tags", "--no-write-fetch-head"]).arg(&folder).arg("HEAD"))?;
        let head = self.version(&ask_clone(&folder, &["HEAD"])?)?;
        let index = Index::new(&self.bare(), Path::new(&ask_clone(&folder, &["--git-path", "index"])?))?;
        let git = || index.git(&self.bare(), &folder);
        ask(git().args(["read-tree", "--reset", &head.commit.0]))?;
        let (tree, _) = gather(&git, &folder)?;
        let head = if tree == head.tree {
            head
        } else {
            self.commit(&tree, &[&head.commit], "What was not saved when Powercrew took over")?
        };
        if uses_large_files(&self.bare(), &head.commit.0)? {
            self.bring_large_files(&head.commit, &Path::new(&ask_clone(&folder, &["--git-common-dir"])?).join("lfs"))?;
        }
        Ok(head)
    }

    /// Saves all that is in the folder of a request. Without news it is the head from before.
    pub fn snapshot(&self, request: RequestId, message: &str) -> Result<Snapshot> {
        let (admin, folder) = (self.admin(&format!("r{request}")), self.request(request));
        ensure!(folder.exists() && admin.join("index").exists(), "this request has no folder");
        let before = self.version(&branch(request))?;
        let main = match self.find_ref(&brought(request))? {
            Some(main) if !self.is_in(&main, &before.commit.0)? => Some(main),
            _ => None,
        };
        let index = Index::new(&admin, &admin.join("index"))?;
        let (tree, unsaved) = gather(&|| index.git(&admin, &folder), &folder)?;
        index.keep(&admin)?;
        if tree == before.tree && main.is_none() {
            return Ok(Snapshot { head: before, unsaved });
        }
        let parents: Vec<&Commit> = [&before.commit].into_iter().chain(&main).collect();
        let head = self.commit(&tree, &parents, message)?;
        self.set_ref(&branch(request), &head.commit)?;
        Ok(Snapshot { head, unsaved })
    }

    /// Throws away what a reviewer changed.
    pub fn reset(&self, request: RequestId, head: &Commit) -> Result<()> {
        let name = format!("r{request}");
        self.set_ref(&branch(request), head)?;
        self.check_out(&name, &head.0, &[])?;
        ask(git(&self.admin(&name), &self.request(request)).args(["clean", "-ffdq"]))?;
        Ok(())
    }

    /// Removes the folder, after all of it was saved in a ref and read back. An error means that it is still there. The
    /// branch stays for 14 days, and older ones go now.
    pub fn remove_folder(&self, request: RequestId) -> Result<()> {
        let (folder, going) = (self.request(request), self.home.join(format!("r{request}.going")));
        let name = format!("r{request}");
        remove(&going)?;
        if self.admin(&name).exists() && !self.admin(&name).join("index").exists() {
            // Nobody worked in it yet: it was not even complete.
            remove(&folder)?;
        } else if folder.exists() {
            let saved = self.snapshot(request, "What was left in the folder")?;
            ensure!(saved.unsaved.is_empty(), "{} things in the folder cannot be saved", saved.unsaved.len());
            ensure!(self.version(&branch(request))? == saved.head, "the branch has something else");
            let all = format!("^{}", self.main_ref());
            self.ask(&["rev-list", "--objects", &branch(request), &all])?;
            // Its date is the day from which the 14 days count.
            let end = self.commit(&saved.head.tree, &[&saved.head.commit], "The folder was removed")?;
            self.set_ref(&gone(request), &end.commit)?;
            // In one step: of a folder that is half gone, the next snapshot would save that the other half was deleted.
            fs::rename(&folder, &going)?;
            remove(&going)?;
        }
        remove(&self.admin(&name))?;
        self.forget_old_branches()
    }

    pub fn changes(&self, from: &Commit, to: &Commit) -> Result<Vec<Change>> {
        let said = ask(self
            .git()
            .args(["diff-tree", "-r", "-z", "--no-renames", "--no-abbrev", "--raw", "--numstat"])
            .args([&from.0, &to.0]))?;
        let mut parts = said.split('\0').filter(|part| !part.is_empty());
        let (mut changes, mut counted) = (Vec::<Change>::new(), 0);
        // First each file with its content, and then the same files again with their lines.
        while let Some(part) = parts.next() {
            if let Some(about) = part.strip_prefix(':') {
                let blob = about.split(' ').nth(3).filter(|blob| blob.contains(|digit| digit != '0'));
                let path = parts.next().context("git named no file")?.to_owned();
                changes.push(Change { path, blob: blob.map(str::to_owned), added: None, removed: None });
            } else if let (Some(change), [added, removed, _]) =
                (changes.get_mut(counted), &part.splitn(3, '\t').collect::<Vec<_>>()[..])
            {
                (change.added, change.removed) = (added.parse().ok(), removed.parse().ok());
                counted += 1;
            }
        }
        Ok(changes)
    }

    /// Where both began to differ.
    pub fn began(&self, one: &Commit, other: &Commit) -> Result<Version> {
        let said = self.ask(&["merge-base", &one.0, &other.0])?;
        self.version(said.trim())
    }

    /// A text file of a version. `None` when it is not there.
    pub fn read(&self, commit: &Commit, path: &str) -> Result<Option<String>> {
        let entry = self.ask(&["ls-tree", "-z", &commit.0, "--", path])?;
        match entry.split([' ', '\t']).collect::<Vec<_>>()[..] {
            [_, "blob", blob, ..] => self.ask(&["cat-file", "blob", blob]).map(Some),
            _ => Ok(None),
        }
    }

    /// Joins two versions without a folder. Where both changed a file that is `made`, main's copy is taken. Scenes are never
    /// joined as plain text. The first parent of the sum is `main`.
    pub fn join(&self, main: &Commit, head: &Commit, made: &dyn Fn(&str) -> bool, message: &str) -> Result<Joined> {
        let (tree, clash) = self.merge(&main.0, &head.0, main, made)?;
        self.joined(&tree, clash, &[main, head], message)
    }

    /// Puts main into the folder of a request and leaves the marks where they meet. Made files have main's copy. The next
    /// snapshot has both as parents.
    pub fn bring_main(&self, request: RequestId, main: &Commit, made: &dyn Fn(&str) -> bool) -> Result<()> {
        let (tree, _) = self.merge(&branch(request), &main.0, main, made)?;
        self.check_out(&format!("r{request}"), &tree.0, &[])?;
        self.set_ref(&brought(request), main)
    }

    /// Main without what `landed` brought, and with all that came later.
    pub fn undo(&self, main: &Commit, landed: &Commit, message: &str) -> Result<Joined> {
        let content = |rev: &str| self.version(rev).map(|version| version.tree);
        // As if main and the time before it both came from what landed. git 2.40 can be told so, but that of Xcode may be
        // older.
        let base = self.commit(&content(&landed.0)?, &[], "")?.commit;
        let ours = self.commit(&content(&main.0)?, &[&base], "")?.commit;
        let theirs = self.commit(&content(&format!("{}^1", landed.0))?, &[&base], "")?.commit;
        let (tree, clash) = self.merge(&ours.0, &theirs.0, main, &|_| false)?;
        self.joined(&tree, clash, &[main], message)
    }

    /// A sum with these files from `folder` in it. It has the same parents.
    pub fn with_files(&self, sum: &Version, folder: &Path, files: &[String]) -> Result<Version> {
        let index = Index::new(&self.bare(), Path::new(""))?;
        let git = || index.git(&self.bare(), folder);
        ask(git().args(["read-tree", &sum.commit.0]))?;
        if !files.is_empty() {
            ask(git().args(["--literal-pathspecs", "add", "--force", "--"]).args(files))?;
        }
        let tree = write_tree(&git)?;
        if tree == sum.tree {
            return Ok(sum.clone());
        }
        let about = self.ask(&["cat-file", "commit", &sum.commit.0])?.replacen(&sum.tree.0, &tree.0, 1);
        let commit = ask_with(self.git().args(["hash-object", "-t", "commit", "-w", "--stdin"]), &about, LIMIT)?;
        Ok(Version { commit: Commit(commit.trim().to_owned()), tree })
    }

    /// Whether main has this commit, as of the last `fetch`.
    pub fn has(&self, commit: &Commit) -> Result<bool> {
        self.is_in(commit, &self.main_ref())
    }

    /// Pushes to main: the large files first, then the commit, and never by force.
    pub fn push(&self, sum: &Commit) -> Result<Pushed> {
        self.send_large_files(sum)?;
        let Ok(said) = run(&mut self.sending(sum, &self.main), "", LIMIT) else { return Ok(Pushed::Unknown) };
        // `!`, the two names and the reason, between tabs. The server speaks of its ref when somebody else was writing at
        // the same moment.
        let refused = said.text.lines().find_map(|line| line.strip_prefix("!\t")?.split_once('\t'));
        Ok(match refused {
            None if said.code == 0 => Pushed::Yes,
            Some((_, why)) if ["[rejected]", "lock ref", "update ref"].iter().any(|sign| why.contains(sign)) => {
                Pushed::Moved
            }
            Some((_, why)) if why.starts_with("[remote rejected]") => Pushed::Protected,
            _ => Pushed::Unknown,
        })
    }

    /// Pushes the branch of a request and opens a pull request for it, or finds the one that is there. Says its address.
    /// Nothing waits for it.
    pub fn open_pull(&self, request: RequestId, title: &str, body: &str) -> Result<String> {
        self.open_pull_with(&|| program("gh"), request, title, body)
    }

    fn open_pull_with(&self, gh: &dyn Fn() -> Command, request: RequestId, title: &str, body: &str) -> Result<String> {
        let head = self.version(&branch(request))?.commit;
        let name = branch(request).replace("refs/heads/", "");
        self.send_large_files(&head)?;
        ask(&mut self.sending(&head, &name))?;
        let gh = || {
            let mut gh = gh();
            gh.current_dir(self.bare()).env("GIT_DIR", self.bare()).env("GH_PROMPT_DISABLED", "1").arg("pr");
            gh
        };
        let address = |said: Said| {
            let line = said.text.lines().rfind(|line| line.starts_with("https://")).map(str::to_owned);
            line.filter(|_| said.code == 0)
        };
        let there = run(gh().args(["view", &name, "--json", "url", "--jq", ".url"]), "", LIMIT)?;
        if let Some(there) = address(there) {
            return Ok(there);
        }
        let mut create = gh();
        create.args(["create", "--head", &name, "--base", &self.main, "--title", title, "--body-file", "-"]);
        address(run(&mut create, body, LIMIT)?).context("gh did not open a pull request")
    }

    /// Moves the folder of a place to a version, and makes it if there is none. Whatever somebody left there is thrown
    /// away, except what the place keeps.
    pub fn move_place(&self, name: &str, place: &Place, to: &Version) -> Result<()> {
        let is_plain = |letter: char| letter.is_ascii_alphanumeric() || "-_".contains(letter);
        let is_of_a_request = name.strip_prefix('r').is_some_and(|rest| rest.parse::<RequestId>().is_ok());
        ensure!(!name.is_empty() && name.chars().all(is_plain) && !is_of_a_request, "no folder can have this name");
        self.tie(name, &to.commit.0)?;
        self.check_out(name, &to.commit.0, &place.large)?;
        let mut clean = git(&self.admin(name), &self.place(name));
        clean.args(["clean", "-ffdxq"]).args(place.keep.iter().map(|kept| format!("--exclude=/{kept}")));
        ask(&mut clean)?;
        Ok(())
    }
}

/// A light folder for steps that need no place and run on a sum.
pub const SUM: &str = "sum";
/// Main, for the manager to read.
pub const CHAT: &str = "chat";

/// What is missing in the git of this computer, tried in a folder of its own. `None`: it can do everything.
pub fn missing() -> Option<String> {
    missing_in(&|| program("git"))
}

fn missing_in(git: &dyn Fn() -> Command) -> Option<String> {
    let folder = std::env::temp_dir().join(format!("powercrew-git-{}", process::id()));
    let try_it = || -> Result<bool> {
        ask(git().args(["init", "--bare", "--template="]).arg(&folder))?;
        let here = |args: &[&str]| ask(git().arg("--git-dir").arg(&folder).args(args));
        let commit = here(&["commit-tree", here(&["write-tree"])?.trim()])?;
        Ok(here(&[&MERGE[..], &[commit.trim(), commit.trim()]].concat()).is_ok())
    };
    let can = try_it();
    remove(&folder).ok();
    match can {
        Ok(true) => None,
        Ok(false) => Some("git 2.38".to_owned()),
        Err(_) => Some("git".to_owned()),
    }
}

/// The names of files that meet, without what git says about them.
const MERGE: [&str; 5] = ["merge-tree", "--write-tree", "-z", "--name-only", "--no-messages"];

fn branch(request: RequestId) -> String {
    format!("refs/heads/powercrew/{request}")
}

/// The main that was put into the folder and that the next snapshot has as a parent.
fn brought(request: RequestId) -> String {
    format!("refs/powercrew/brought/{request}")
}

/// There when the folder of a request was removed.
fn gone(request: RequestId) -> String {
    format!("refs/powercrew/gone/{request}")
}

impl Repository {
    fn git(&self) -> Command {
        git(&self.bare(), &self.bare())
    }

    fn ask(&self, args: &[&str]) -> Result<String> {
        ask(self.git().args(args))
    }

    fn main_ref(&self) -> String {
        format!("refs/remotes/origin/{}", self.main)
    }

    /// What to bring from the server. A push writes it down in the same place.
    fn news(&self) -> String {
        format!("+refs/heads/{}:{}", self.main, self.main_ref())
    }

    /// Where git keeps what it knows about one folder.
    fn admin(&self, name: &str) -> PathBuf {
        self.bare().join("worktrees").join(name)
    }

    /// Ties a folder to the clone. It is what `git worktree add` writes, but it can be repeated after a kill, and the folder
    /// may have something in it, such as the Library of Unity.
    fn tie(&self, name: &str, head: &str) -> Result<()> {
        let (admin, folder) = (self.admin(name), self.home.join(name));
        fs::create_dir_all(&admin)?;
        fs::create_dir_all(&folder)?;
        fs::write(admin.join("commondir"), "../..\n")?;
        fs::write(admin.join("gitdir"), format!("{}\n", folder.join(".git").display()))?;
        fs::write(admin.join("HEAD"), format!("{head}\n"))?;
        fs::write(folder.join(".git"), format!("gitdir: {}\n", admin.display()))?;
        Ok(())
    }

    /// Gives all files of a version to a folder. What is not in the version and was not in the one before stays.
    fn check_out(&self, name: &str, to: &str, large: &[String]) -> Result<()> {
        let (admin, folder) = (self.admin(name), self.home.join(name));
        let index = Index::new(&admin, &admin.join("index"))?;
        ask(index.git(&admin, &folder).args(["read-tree", "--reset", "-u", to]))?;
        if !large.is_empty() && uses_large_files(&self.bare(), to)? {
            let wanted: Vec<String> = large.iter().map(|pattern| format!("/{pattern}")).collect();
            let mut pull = index.git(&admin, &folder);
            ask_with(pull.args(["lfs", "pull", "--include", &wanted.join(",")]), "", LIMIT_OF_LARGE)?;
        }
        index.keep(&admin)
    }

    fn version(&self, rev: &str) -> Result<Version> {
        let said = self.ask(&["rev-parse", &format!("{rev}^{{commit}}"), &format!("{rev}^{{tree}}")])?;
        let (commit, tree) = said.trim().split_once('\n').context("git did not name a version")?;
        Ok(Version { commit: Commit(commit.to_owned()), tree: Tree(tree.to_owned()) })
    }

    fn commit(&self, tree: &Tree, parents: &[&Commit], message: &str) -> Result<Version> {
        let mut git = self.git();
        git.args(["commit-tree", &tree.0]).args(parents.iter().flat_map(|parent| ["-p", &parent.0]));
        let commit = ask_with(&mut git, message, LIMIT)?;
        Ok(Version { commit: Commit(commit.trim().to_owned()), tree: tree.clone() })
    }

    /// The content of both together, and the files that meet, which have marks in it. `main` is one of the two.
    fn merge(
        &self,
        ours: &str,
        theirs: &str,
        main: &Commit,
        made: &dyn Fn(&str) -> bool,
    ) -> Result<(Tree, Vec<String>)> {
        let said = run(self.git().args(MERGE).args([ours, theirs]), "", LIMIT)?;
        let mut names = said.text.split('\0').filter(|name| !name.is_empty()).map(str::to_owned);
        // git gives 1 for files that meet and for a name that it does not know.
        let tree = names.next().filter(|_| said.code <= 1).context("git cannot join these versions")?;
        let (made_clash, clash): (BTreeSet<String>, BTreeSet<String>) = names.partition(|name| made(name));
        let base = self.ask(&["merge-base", ours, theirs])?;
        let changed = |side: &str| -> Result<BTreeSet<String>> {
            let said = self.ask(&["diff-tree", "-r", "-z", "--no-renames", "--name-only", base.trim(), side])?;
            Ok(said.split('\0').filter(|name| !name.is_empty() && made(name)).map(str::to_owned).collect())
        };
        let both = &(&changed(ours)? & &changed(theirs)?) | &made_clash;
        let tree = if both.is_empty() { Tree(tree) } else { self.with_copies(&tree, main, &both)? };
        Ok((tree, clash.into_iter().collect()))
    }

    /// A content with these files as they are in `from`, or without them if it has none.
    fn with_copies(&self, tree: &str, from: &Commit, paths: &BTreeSet<String>) -> Result<Tree> {
        let index = Index::new(&self.bare(), Path::new(""))?;
        let git = || index.git(&self.bare(), &self.home);
        ask(git().args(["read-tree", tree]))?;
        ask(git().args(["--literal-pathspecs", "reset", "--quiet", &from.0, "--"]).args(paths))?;
        write_tree(&git)
    }

    fn joined(&self, tree: &Tree, clash: Vec<String>, parents: &[&Commit], message: &str) -> Result<Joined> {
        if clash.is_empty() { self.commit(tree, parents, message).map(Joined::Clean) } else { Ok(Joined::Clash(clash)) }
    }

    fn is_in(&self, commit: &Commit, rev: &str) -> Result<bool> {
        says_yes(self.git().args(["merge-base", "--is-ancestor", &commit.0, rev]))
    }

    fn sending(&self, commit: &Commit, branch: &str) -> Command {
        let mut git = self.git();
        git.args(["push", "--porcelain", "--no-verify", "--no-follow-tags", "--no-signed", "--recurse-submodules=no"]);
        git.args(["origin", &format!("{}:refs/heads/{branch}", commit.0)]);
        git
    }

    /// Before the commit. Once git knows that the server has the commit, git-lfs has nothing more to send.
    fn send_large_files(&self, commit: &Commit) -> Result<()> {
        if uses_large_files(&self.bare(), &commit.0)? {
            ask_with(self.git().args(["lfs", "push", "origin", &commit.0]), "", LIMIT_OF_LARGE)?;
        }
        Ok(())
    }

    /// Brings the large files that the server does not have yet from another clone, because git-lfs only sends its own.
    fn bring_large_files(&self, commit: &Commit, store: &Path) -> Result<()> {
        let said = self.ask(&["lfs", "push", "--dry-run", "origin", &commit.0])?;
        for name in said.lines().filter_map(|line| line.strip_prefix("push ")?.split(' ').next()) {
            let place =
                |store: &Path| Some(store.join("objects").join(name.get(..2)?).join(name.get(2..4)?).join(name));
            let (Some(from), Some(to)) = (place(store), place(&self.bare().join("lfs"))) else { continue };
            if from.exists() && !to.exists() {
                fs::create_dir_all(to.parent().expect("it is in a folder"))?;
                let half = to.with_extension("half");
                fs::copy(from, &half)?;
                fs::rename(half, to)?;
            }
        }
        Ok(())
    }

    fn find_ref(&self, name: &str) -> Result<Option<Commit>> {
        let said = self.ask(&["for-each-ref", "--format=%(objectname)", name])?;
        Ok(said.lines().next().map(|commit| Commit(commit.to_owned())))
    }

    fn set_ref(&self, name: &str, commit: &Commit) -> Result<()> {
        self.unlock(name)?;
        self.ask(&["update-ref", name, &commit.0])?;
        Ok(())
    }

    /// Waits for the lock of a ref, and takes it away if whoever made it was killed.
    fn unlock(&self, name: &str) -> Result<()> {
        let lock = self.bare().join(format!("{name}.lock"));
        while let Ok(made) = fs::metadata(&lock).and_then(|about| about.modified()) {
            if made.elapsed().is_ok_and(|age| age < LOCK) {
                thread::sleep(Duration::from_millis(50));
            } else {
                remove(&lock)?;
            }
        }
        Ok(())
    }

    fn forget_old_branches(&self) -> Result<()> {
        let format = "--format=%(refname:lstrip=3) %(committerdate:unix)";
        let said = self.ask(&["for-each-ref", format, "refs/powercrew/gone"])?;
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        for (request, since) in said.lines().filter_map(|line| line.split_once(' ')) {
            let (request, since): (RequestId, u64) = (request.parse()?, since.parse()?);
            if now.saturating_sub(Duration::from_secs(since)) > KEPT {
                self.unlock("packed-refs")?;
                for name in [branch(request), brought(request), gone(request)] {
                    self.unlock(&name)?;
                    self.ask(&["update-ref", "-d", &name])?;
                }
            }
        }
        Ok(())
    }
}

/// Asks another clone, which is only read. Paths are whole.
fn ask_clone(folder: &Path, what: &[&str]) -> Result<String> {
    let mut git = program("git");
    let said = ask(git.current_dir(folder).args(["rev-parse", "--path-format=absolute"]).args(what));
    Ok(said.context("this is not the folder of a clone")?.trim_end().to_owned())
}

/// The list that git keeps of the files in a folder, as a copy for one chore. So no lock is left behind by a git that was
/// killed, and the list is only replaced when the folder fits it.
struct Index(PathBuf);

impl Index {
    /// In the folder `admin` of git, where it takes away those of processes that are gone. Without an index in `from` it
    /// begins empty.
    fn new(admin: &Path, from: &Path) -> Result<Index> {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        for entry in fs::read_dir(admin)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let owner = name.strip_prefix("index.").and_then(|rest| rest.split('.').next()?.parse().ok());
            if owner.is_some_and(|owner| powercrew_host::process(owner).is_none()) {
                remove(&entry.path())?;
            }
        }
        let name = format!("index.{}.{}", process::id(), NUMBER.fetch_add(1, Ordering::Relaxed));
        let index = Index(admin.join(name));
        if from.is_file() {
            fs::copy(from, &index.0)?;
            // git looks into a file again when it is as new as the index.
            File::options().write(true).open(&index.0)?.set_modified(fs::metadata(from)?.modified()?)?;
        }
        Ok(index)
    }

    fn git(&self, admin: &Path, folder: &Path) -> Command {
        let mut git = git(admin, folder);
        git.env("GIT_INDEX_FILE", &self.0);
        git
    }

    fn keep(self, admin: &Path) -> Result<()> {
        Ok(fs::rename(&self.0, admin.join("index"))?)
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        for file in [self.0.clone(), self.0.with_added_extension("lock")] {
            remove(&file).ok();
        }
    }
}

/// Puts all that is in a folder into the index of `git`. The content, and what could not go in.
fn gather(git: &dyn Fn() -> Command, folder: &Path) -> Result<(Tree, Vec<String>)> {
    const INNER: &str = "it is a repository of its own";
    let except = |path: &str| format!(":(top,exclude,literal){path}");
    let (mut unsaved, mut without) = (Vec::new(), Vec::new());
    let status = ["status", "--porcelain", "-z", "--untracked-files=all", "--ignored=matching", "--no-renames"];
    for entry in ask(git().args(status).arg("--ignore-submodules=all"))?.split('\0') {
        let Some((state, path)) = entry.split_at_checked(3) else { continue };
        let (is_ignored, is_folder) = (state == "!! ", path.ends_with('/'));
        let size = fs::symlink_metadata(folder.join(path)).map_or(0, |about| about.len());
        let why = match is_ignored {
            true if is_folder || size <= LARGEST_IGNORED => continue,
            true => "git ignores it, and it is over 1 MB",
            false if is_folder => INNER,
            false if size > LARGEST && !goes_to_lfs(git, path)? => "it is over 95 MB and does not go to Git LFS",
            false => continue,
        };
        unsaved.push(format!("{path}: {why}"));
        if !is_ignored {
            without.push(except(path));
        }
    }
    // Repositories that belong to the project. git would run what the settings of each one say.
    for entry in ask(git().args(["ls-files", "-s", "-z"]))?.split('\0').filter(|entry| entry.starts_with("160000 ")) {
        let path = entry.split_once('\t').map_or("", |(_, path)| path);
        if folder.join(path).join(".git").exists() {
            unsaved.push(format!("{path}: {INNER}"));
            without.push(except(path));
        }
    }
    ask(git().args(["add", "--all", "--", "."]).args(without))?;
    Ok((write_tree(git)?, unsaved))
}

fn write_tree(git: &dyn Fn() -> Command) -> Result<Tree> {
    Ok(Tree(ask(git().arg("write-tree"))?.trim().to_owned()))
}

fn goes_to_lfs(git: &dyn Fn() -> Command, path: &str) -> Result<bool> {
    Ok(ask(git().args(["check-attr", "-z", "filter", "--", path]))?.ends_with("\0lfs\0"))
}

fn uses_large_files(bare: &Path, rev: &str) -> Result<bool> {
    let files = ":(glob)**/.gitattributes";
    says_yes(git(bare, bare).args(["grep", "--quiet", "--fixed-strings", "filter=lfs", rev, "--", files]))
}

/// git with the folder that it works in and where it keeps what it knows, so that it never looks for them. What an agent
/// put in the place of `.git` is not read.
fn git(admin: &Path, folder: &Path) -> Command {
    let mut git = program("git");
    git.current_dir(folder).env("GIT_DIR", admin);
    if admin != folder {
        git.env("GIT_WORK_TREE", folder);
    }
    git
}

/// Removes a file or a folder, which may be gone already.
fn remove(path: &Path) -> io::Result<()> {
    let is_folder = fs::symlink_metadata(path).is_ok_and(|about| about.is_dir());
    match if is_folder { fs::remove_dir_all(path) } else { fs::remove_file(path) } {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
