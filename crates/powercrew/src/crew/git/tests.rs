use std::ffi::OsString;
use std::process::Stdio;
use std::time::Instant;

use tempfile::TempDir;

use super::*;

/// A made-up project: a bare folder as GitHub, the clone of the owner, and ours.
struct Project {
    root: TempDir,
    repo: Repository,
}

const LARGE: &str = "*.bin filter=lfs diff=lfs merge=lfs -text\n";

impl Project {
    fn new(files: &[(&str, &str)]) -> Project {
        let root = tempfile::tempdir().unwrap();
        let repo = Repository { home: root.path().join("crew/boats"), main: "main".to_owned() };
        let project = Project { root, repo };
        fs::create_dir(project.owner()).unwrap();
        say(project.path(), &["init", "--bare", "-b", "main", "origin.git"]);
        let owner = project.owner();
        say(&owner, &["init", "-b", "main"]);
        say(&owner, &["remote", "add", "origin", &format!("file://{}", project.path().join("origin.git").display())]);
        File::options().append(true).open(owner.join(".git/config")).unwrap().write_all(SETTINGS.as_bytes()).unwrap();
        project.owner_pushes(files);
        project.repo.create(&owner).unwrap();
        project
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn owner(&self) -> PathBuf {
        self.path().join("owner")
    }

    /// What somebody else does on main.
    fn owner_pushes(&self, files: &[(&str, &str)]) {
        let owner = self.owner();
        write(&owner, files);
        say(&owner, &["add", "--all"]);
        say(&owner, &["commit", "--allow-empty", "-m", "by hand"]);
        if files.iter().any(|(_, text)| text.contains("filter=lfs")) || owner.join(".gitattributes").exists() {
            say(&owner, &["lfs", "push", "origin", "main"]);
        }
        say(&owner, &["push", "origin", "main"]);
    }

    fn main(&self) -> Commit {
        self.repo.fetch().unwrap().commit
    }

    /// A request that is ready.
    fn request(&self, id: RequestId, files: &[(&str, &str)]) -> Commit {
        self.repo.make_folder(id, &self.main()).unwrap();
        self.save(id, files)
    }

    fn save(&self, id: RequestId, files: &[(&str, &str)]) -> Commit {
        write(&self.repo.request(id), files);
        self.repo.snapshot(id, "work").unwrap().head.commit
    }

    fn land(&self, head: &Commit) -> Commit {
        let sum = clean(self.repo.join(&self.main(), head, &|_| false, "Floats").unwrap()).commit;
        assert_eq!(self.repo.push(&sum).unwrap(), Pushed::Yes);
        sum
    }

    fn read(&self, commit: &Commit, path: &str) -> Option<String> {
        self.repo.read(commit, path).unwrap()
    }

    fn parents(&self, commit: &Commit) -> Vec<Commit> {
        let said = ask(self.repo.git().args(["show", "-s", "--format=%P", &commit.0])).unwrap();
        said.split_whitespace().map(|parent| Commit(parent.to_owned())).collect()
    }

    fn large_files_of_the_server(&self) -> usize {
        count_files(&self.path().join("origin.git/lfs/objects"))
    }
}

fn write(folder: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        fs::create_dir_all(folder.join(path).parent().unwrap()).unwrap();
        fs::write(folder.join(path), text).unwrap();
    }
}

fn say(folder: &Path, args: &[&str]) -> String {
    ask(program("git").current_dir(folder).args(args)).unwrap()
}

fn count_files(folder: &Path) -> usize {
    let entries = fs::read_dir(folder).into_iter().flatten().map(|entry| entry.unwrap().path());
    entries.map(|path| if path.is_dir() { count_files(&path) } else { 1 }).sum()
}

fn clean(joined: Joined) -> Version {
    match joined {
        Joined::Clean(version) => version,
        Joined::Clash(files) => panic!("they meet in {files:?}"),
    }
}

fn names(unsaved: &[String]) -> Vec<&str> {
    unsaved.iter().map(|line| line.split_once(": ").unwrap().0).collect()
}

fn poem(changed: &[(usize, &str)]) -> String {
    let line = |at: usize| changed.iter().find(|(line, _)| *line == at).map_or("the sea", |(_, text)| *text);
    (1..=20).map(|at| format!("{}\n", line(at))).collect()
}

/// git-lfs is there wherever this runs for others. Somebody without it can still run the rest.
fn has_lfs() -> bool {
    let has = ask(program("git").args(["lfs", "version"])).is_ok();
    assert!(has || std::env::var_os("CI").is_none(), "the tests need git-lfs");
    has
}

#[test]
fn the_clone_can_be_made_again_and_leaves_that_of_the_owner_as_it_is() {
    let project = Project::new(&[("boat.txt", "one")]);
    let before = say(&project.owner(), &["for-each-ref"]);
    let main = project.main();
    project.repo.create(&project.owner()).unwrap();
    fs::rename(project.repo.bare(), project.repo.home.join("repo.git.new")).unwrap();
    project.repo.create(&project.owner()).unwrap();
    assert_eq!(project.main(), main);
    assert_eq!(say(&project.owner(), &["for-each-ref"]), before);
    assert!(project.repo.create(project.path()).is_ok(), "it is there already");
    let other = Repository { home: project.path().join("other"), main: "main".to_owned() };
    assert!(other.create(project.path()).is_err() && !other.bare().exists());
}

#[test]
fn a_folder_is_made_once_and_keeps_its_work() {
    let project = Project::new(&[("boat.txt", "one"), ("old.txt", "x")]);
    let main = project.main();
    project.repo.make_folder(12, &main).unwrap();
    let folder = project.repo.request(12);
    assert_eq!(fs::read_to_string(folder.join("boat.txt")).unwrap(), "one");
    fs::write(folder.join("boat.txt"), "two").unwrap();
    project.repo.make_folder(12, &main).unwrap();
    assert_eq!(fs::read_to_string(folder.join("boat.txt")).unwrap(), "two");
    // An agent can look at its work with the plain git.
    assert_eq!(say(&folder, &["status", "--short", "--branch"]), "## powercrew/12\n M boat.txt\n");
    assert!(say(&folder, &["worktree", "list"]).contains("[powercrew/12]"));
}

#[test]
fn a_snapshot_has_all_that_changed_and_the_same_again_is_the_same() {
    let project = Project::new(&[("boat.txt", "one"), ("old.txt", "x"), (".gitignore", "*.log\n")]);
    let main = project.main();
    project.repo.make_folder(12, &main).unwrap();
    let folder = project.repo.request(12);
    assert_eq!(project.repo.snapshot(12, "nothing").unwrap().head.commit, main);
    fs::remove_file(folder.join("old.txt")).unwrap();
    write(&folder, &[("a b/é \"new\".txt", "n"), (".powercrew/photo.jpg", "for the agent"), ("note.log", "small")]);
    let first = project.repo.snapshot(12, "one \"more\"\n\nwith lines").unwrap();
    assert!(first.unsaved.is_empty(), "{:?}", first.unsaved);
    assert_eq!(project.repo.snapshot(12, "again").unwrap().head, first.head);
    let changed = project.repo.changes(&main, &first.head.commit).unwrap();
    assert_eq!(changed.iter().map(|change| &change.path[..]).collect::<Vec<_>>(), ["a b/é \"new\".txt", "old.txt"]);
    let said = ask(project.repo.git().args(["show", "-s", "--format=%an|%B", &first.head.commit.0])).unwrap();
    assert_eq!(said.trim_end(), "Powercrew|one \"more\"\n\nwith lines");
    // In the same second and with the same length, which git only sees when it looks inside. Some of it is looked at later.
    let heads: BTreeSet<Commit> = ["1", "2", "3", "4"].map(|text| project.save(12, &[("boat.txt", text)])).into();
    assert_eq!(heads.len(), 4);
    let past = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().subsec_millis();
    thread::sleep(Duration::from_millis(u64::from(1010 - past)));
    project.save(12, &[("boat.txt", "5")]);
    fs::write(folder.join("boat.txt"), "6").unwrap();
    thread::sleep(Duration::from_millis(1100));
    assert_eq!(project.read(&project.save(12, &[]), "boat.txt").as_deref(), Some("6"));
    assert_eq!(project.parents(&first.head.commit), [main]);
}

#[test]
fn what_cannot_be_saved_is_named_and_its_folder_stays() {
    let project = Project::new(&[("boat.txt", "one"), (".gitignore", "*.raw\n/target/\n")]);
    let head = project.request(12, &[("boat.txt", "two"), ("target/out.o", "rubbish"), ("small.raw", "x")]);
    let folder = project.repo.request(12);
    let large = |path: &str, size: u64| File::create(folder.join(path)).unwrap().set_len(size).unwrap();
    large("film.mov", LARGEST + 1);
    large("photo.raw", MB + 1);
    large("target/all.o", MB + 1);
    fs::create_dir(folder.join("inner")).unwrap();
    say(&folder.join("inner"), &["init"]);
    write(&folder, &[("inner/a.txt", "a"), ("good.txt", "good")]);
    for _ in 0..2 {
        let saved = project.repo.snapshot(12, "work").unwrap();
        let mut named = names(&saved.unsaved);
        named.sort_unstable();
        assert_eq!(named, ["film.mov", "inner/", "photo.raw"]);
        let changed = project.repo.changes(&head, &saved.head.commit).unwrap();
        assert_eq!(changed.iter().map(|change| &change.path[..]).collect::<Vec<_>>(), ["good.txt"]);
        assert!(project.repo.remove_folder(12).is_err());
        assert!(folder.join("inner/a.txt").exists());
    }
    for path in ["film.mov", "photo.raw", "inner"] {
        remove(&folder.join(path)).unwrap();
    }
    project.repo.remove_folder(12).unwrap();
    assert!(!folder.exists());
}

#[test]
fn a_repository_that_belongs_to_the_project_is_named_when_somebody_works_in_it() {
    let project = Project::new(&[("boat.txt", "one")]);
    let main = project.main();
    say(&project.owner(), &["update-index", "--add", "--cacheinfo", &format!("160000,{},lib", main.0)]);
    say(&project.owner(), &["commit", "-m", "a library"]);
    say(&project.owner(), &["push", "origin", "main"]);
    let head = project.request(12, &[("boat.txt", "two")]);
    assert_eq!(project.repo.changes(&main, &head).unwrap().len(), 2, "the library stays");
    let inner = project.repo.request(12).join("lib");
    say(&inner, &["init"]);
    // What its settings name must never run.
    let trap = format!("touch {}", project.path().join("trap").display());
    say(&inner, &["config", "core.fsmonitor", &trap]);
    write(&inner, &[("a.txt", "a")]);
    say(&inner, &["-c", "core.fsmonitor=false", "add", "."]);
    say(&inner, &["-c", "core.fsmonitor=false", "commit", "-m", "inside"]);
    let saved = project.repo.snapshot(12, "work").unwrap();
    assert_eq!((names(&saved.unsaved), saved.head.commit), (vec!["lib"], head));
    assert!(!project.path().join("trap").exists());
}

#[test]
fn what_a_reviewer_changed_is_thrown_away() {
    let project = Project::new(&[("boat.txt", "one"), (".gitignore", "/target/\n")]);
    let head = project.request(12, &[("boat.txt", "two"), ("target/a.o", "built")]);
    let folder = project.repo.request(12);
    for _ in 0..2 {
        write(&folder, &[("boat.txt", "xxx"), ("probe/inner/a.txt", "x")]);
        say(&folder.join("probe"), &["init"]);
        project.repo.reset(12, &head).unwrap();
        assert_eq!(fs::read_to_string(folder.join("boat.txt")).unwrap(), "two");
        assert!(!folder.join("probe").exists() && folder.join("target/a.o").exists());
        assert_eq!(project.repo.snapshot(12, "work").unwrap().head.commit, head);
    }
}

#[test]
fn a_folder_goes_when_all_of_it_is_in_the_branch() {
    let project = Project::new(&[("boat.txt", "one")]);
    project.request(12, &[("boat.txt", "two")]);
    fs::write(project.repo.request(12).join("late.txt"), "late").unwrap();
    for _ in 0..2 {
        project.repo.remove_folder(12).unwrap();
        assert!(!project.repo.request(12).exists() && !project.repo.admin("r12").exists());
        let head = project.repo.version(&branch(12)).unwrap().commit;
        assert_eq!(project.read(&head, "late.txt").as_deref(), Some("late"));
    }
    // Killed while it was going away.
    write(&project.repo.home, &[("r12.going/half.txt", "x")]);
    project.repo.remove_folder(12).unwrap();
    assert_eq!(fs::read_dir(&project.repo.home).unwrap().count(), 1);
    project.repo.remove_folder(99).unwrap();
    // Killed while it was being made.
    project.repo.tie("r13", "ref: refs/heads/powercrew/13").unwrap();
    assert!(project.repo.snapshot(13, "half").is_err());
    project.repo.remove_folder(13).unwrap();
    assert_eq!(fs::read_dir(&project.repo.home).unwrap().count(), 1);
    // One that the clone knows nothing of has work that nobody saved.
    write(&project.repo.home, &[("r14/boat.txt", "x")]);
    assert!(project.repo.remove_folder(14).is_err() && project.repo.request(14).join("boat.txt").exists());
}

#[test]
fn a_branch_stays_for_fourteen_days() {
    let project = Project::new(&[("boat.txt", "one")]);
    for id in [1, 2, 3] {
        project.request(id, &[("boat.txt", "two")]);
    }
    project.repo.remove_folder(1).unwrap();
    project.repo.remove_folder(2).unwrap();
    let days = |days: u64| {
        (SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60)).duration_since(SystemTime::UNIX_EPOCH)
    };
    for (id, age) in [(1, 15), (2, 13)] {
        let tree = project.repo.version(&branch(id)).unwrap().tree;
        let mut git = project.repo.git();
        git.env("GIT_COMMITTER_DATE", format!("@{} +0000", days(age).unwrap().as_secs()));
        let end = ask(git.args(["commit-tree", &tree.0])).unwrap();
        project.repo.set_ref(&gone(id), &Commit(end.trim().to_owned())).unwrap();
    }
    ask(project.repo.git().args(["pack-refs", "--all"])).unwrap();
    project.repo.remove_folder(3).unwrap();
    let there = [1, 2, 3].map(|id| project.repo.find_ref(&branch(id)).unwrap().is_some());
    assert_eq!(there, [false, true, true]);
    assert!(project.repo.find_ref(&gone(1)).unwrap().is_none());
}

#[test]
fn a_sum_has_both_changes_and_main_first() {
    let project = Project::new(&[("poem.txt", &poem(&[]))]);
    let one = project.request(1, &[("poem.txt", &poem(&[(2, "a boat")]))]);
    let two = project.request(2, &[("poem.txt", &poem(&[(18, "a gull")]))]);
    let main = project.land(&one);
    let sum = || clean(project.repo.join(&project.main(), &two, &|_| false, "A gull").unwrap());
    let first = sum();
    assert_eq!(sum().tree, first.tree);
    assert_eq!(project.read(&first.commit, "poem.txt"), Some(poem(&[(2, "a boat"), (18, "a gull")])));
    assert_eq!(project.parents(&first.commit), [main, two]);
    assert!(project.repo.join(&project.main(), &Commit("0123".to_owned()), &|_| false, "").is_err());
}

#[test]
fn files_that_meet_are_named_and_scenes_are_never_joined() {
    let scene = |changed| poem(changed);
    let project = Project::new(&[("poem.txt", &poem(&[])), ("a/Pond.unity", &scene(&[]))]);
    let one = project.request(1, &[("poem.txt", &poem(&[(2, "a boat")])), ("a/Pond.unity", &scene(&[(2, "x")]))]);
    let two = project.request(2, &[("poem.txt", &poem(&[(2, "a gull")])), ("a/Pond.unity", &scene(&[(18, "y")]))]);
    let main = project.land(&one);
    for _ in 0..2 {
        let joined = project.repo.join(&main, &two, &|_| false, "A gull").unwrap();
        assert_eq!(joined, Joined::Clash(vec!["a/Pond.unity".to_owned(), "poem.txt".to_owned()]));
    }
}

#[test]
fn made_files_are_taken_from_main_when_both_changed_them() {
    let made = |path: &str| path.starts_with("made/");
    let files =
        [("made/map.txt", &*poem(&[])), ("made/mine.txt", "0"), ("made/gone.txt", "0"), ("made/far.txt", &poem(&[]))];
    let project = Project::new(&files);
    let changed = [("made/map.txt", "mine"), ("made/mine.txt", "mine"), ("made/gone.txt", "mine")];
    let head = project.request(1, &changed);
    let head = {
        let _ = head;
        project.save(1, &[("made/far.txt", &poem(&[(2, "near")]))])
    };
    fs::remove_file(project.owner().join("made/gone.txt")).unwrap();
    project.owner_pushes(&[("made/map.txt", "main"), ("made/far.txt", &poem(&[(18, "far")]))]);
    let main = project.main();
    for _ in 0..2 {
        let sum = clean(project.repo.join(&main, &head, &made, "Maps").unwrap()).commit;
        assert_eq!(project.read(&sum, "made/map.txt").as_deref(), Some("main"));
        assert_eq!(project.read(&sum, "made/mine.txt").as_deref(), Some("mine"), "only one side changed it");
        assert_eq!(project.read(&sum, "made/gone.txt"), None);
        // git could join these two, and nobody knows whether that is what the step would write.
        assert_eq!(project.read(&sum, "made/far.txt"), Some(poem(&[(18, "far")])));
    }
}

#[test]
fn main_comes_into_a_folder_with_marks_and_the_next_sum_is_clean() {
    let project = Project::new(&[("poem.txt", &poem(&[])), ("made.txt", "0"), (".gitignore", "*.log\n")]);
    let two = project.request(2, &[("poem.txt", &poem(&[(2, "a gull")])), ("made.txt", "mine"), ("mine.txt", "m")]);
    let one = project.request(1, &[("poem.txt", &poem(&[(2, "a boat")])), ("made.txt", "theirs"), ("new.txt", "n")]);
    // Saved although it is ignored, so the next snapshot has to know of it.
    write(&project.owner(), &[("kept.log", "k")]);
    say(&project.owner(), &["add", "--force", "kept.log"]);
    project.owner_pushes(&[]);
    let main = project.land(&one);
    let folder = project.repo.request(2);
    for _ in 0..2 {
        project.repo.bring_main(2, &main, &|path| path == "made.txt").unwrap();
        let marked = fs::read_to_string(folder.join("poem.txt")).unwrap();
        assert!(marked.contains("<<<<<<< ") && marked.contains("a gull\n=======\na boat\n"), "{marked}");
        assert_eq!(fs::read_to_string(folder.join("made.txt")).unwrap(), "theirs");
        assert!(
            folder.join("new.txt").exists() && folder.join("mine.txt").exists() && folder.join("kept.log").exists()
        );
    }
    let mended = project.save(2, &[("poem.txt", &poem(&[(2, "a boat and a gull")]))]);
    assert_eq!(project.parents(&mended), [two, main.clone()]);
    assert_eq!(project.save(2, &[]), mended);
    let sum = clean(project.repo.join(&main, &mended, &|_| false, "A gull").unwrap()).commit;
    assert_eq!(project.read(&sum, "poem.txt"), Some(poem(&[(2, "a boat and a gull")])));
    assert_eq!(project.read(&sum, "kept.log").as_deref(), Some("k"));
}

#[test]
fn main_counts_as_brought_in_also_when_the_work_wins_everywhere() {
    let project = Project::new(&[("boat.txt", "one")]);
    let mine = project.request(1, &[("boat.txt", "mine")]);
    project.owner_pushes(&[("boat.txt", "theirs")]);
    let main = project.main();
    project.repo.bring_main(1, &main, &|_| false).unwrap();
    let mended = project.save(1, &[("boat.txt", "mine")]);
    assert_eq!(project.parents(&mended), [mine, main.clone()]);
    clean(project.repo.join(&main, &mended, &|_| false, "Mine").unwrap());
}

#[test]
fn an_undo_takes_one_change_out_and_keeps_what_came_later() {
    let project = Project::new(&[("poem.txt", &poem(&[]))]);
    let one = project.request(1, &[("poem.txt", &poem(&[(2, "a boat")])), ("one.txt", "1")]);
    let two = project.request(2, &[("poem.txt", &poem(&[(18, "a gull")]))]);
    let (one, main) = (project.land(&one), project.land(&two));
    let undo = || clean(project.repo.undo(&main, &one, "Undo a boat").unwrap());
    let undone = undo();
    assert_eq!(undo().tree, undone.tree);
    assert_eq!(project.read(&undone.commit, "poem.txt"), Some(poem(&[(18, "a gull")])));
    assert_eq!(project.read(&undone.commit, "one.txt"), None);
    assert_eq!(project.parents(&undone.commit), std::slice::from_ref(&main));
    assert_eq!(project.repo.push(&undone.commit).unwrap(), Pushed::Yes);
    // The undo is a landing like any other, so it can be undone.
    let back = clean(project.repo.undo(&undone.commit, &undone.commit, "Back").unwrap());
    assert_eq!(back.tree, project.repo.version(&main.0).unwrap().tree);

    let three = project.request(3, &[("poem.txt", &poem(&[(18, "two gulls")]))]);
    let main = project.land(&three);
    let two = project.parents(&undone.commit).remove(0);
    for _ in 0..2 {
        assert_eq!(project.repo.undo(&main, &two, "Undo a gull").unwrap(), Joined::Clash(vec!["poem.txt".to_owned()]));
    }
}

#[test]
fn a_push_says_what_became_of_it() {
    let project = Project::new(&[("boat.txt", "one")]);
    let origin = project.path().join("origin.git");
    let (one, two) = (project.request(1, &[("one.txt", "1")]), project.request(2, &[("two.txt", "2")]));
    let main = project.main();
    let sum = |head: &Commit| clean(project.repo.join(&main, head, &|_| false, "Floats").unwrap()).commit;
    let (one, two) = (sum(&one), sum(&two));
    assert!(!project.repo.has(&one).unwrap());
    for _ in 0..2 {
        assert_eq!(project.repo.push(&one).unwrap(), Pushed::Yes);
        assert!(project.repo.has(&one).unwrap());
        assert_eq!(project.repo.push(&two).unwrap(), Pushed::Moved);
        assert_eq!(project.main(), one);
    }
    // The answer of GitHub, when a rule protects main.
    say(&origin, &["config", "receive.denyDeletes", "true"]);
    let hook = origin.join("hooks/pre-receive");
    write(&origin, &[("hooks/pre-receive", "#!/bin/sh\necho 'GH013: a rule protects main' >&2\nexit 1\n")]);
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let next = clean(project.repo.join(&one, &two, &|_| false, "Both").unwrap()).commit;
    for _ in 0..2 {
        assert_eq!(project.repo.push(&next).unwrap(), Pushed::Protected);
    }
    fs::remove_file(hook).unwrap();
    fs::rename(&origin, project.path().join("away.git")).unwrap();
    assert_eq!(project.repo.push(&next).unwrap(), Pushed::Unknown);
    assert!(project.repo.fetch().is_err());
    fs::rename(project.path().join("away.git"), &origin).unwrap();
    assert_eq!(project.repo.push(&next).unwrap(), Pushed::Yes);
    assert!(project.repo.has(&Commit("0123".to_owned())).is_err());
}

#[test]
fn large_files_arrive_before_the_commit() {
    if !has_lfs() {
        return;
    }
    let project = Project::new(&[(".gitattributes", LARGE), ("a.bin", "a large file")]);
    assert_eq!(project.large_files_of_the_server(), 1);
    let head = project.request(1, &[("b.bin", "another large file"), ("c/d.bin", "one more")]);
    assert!(project.read(&head, "b.bin").unwrap().starts_with("version https://git-lfs"));
    let change = &project.repo.changes(&project.main(), &head).unwrap()[0];
    assert_eq!((&*change.path, change.added), ("b.bin", None), "nobody counts the lines of a picture");
    // This server takes no commit before its large files are there.
    let origin = project.path().join("origin.git");
    let wait = "#!/bin/sh\ntest \"$(find lfs/objects -type f | wc -l)\" -eq 3\n";
    write(&origin, &[("hooks/pre-receive", wait)]);
    fs::set_permissions(origin.join("hooks/pre-receive"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    project.land(&head);
    assert_eq!(project.large_files_of_the_server(), 3);
}

#[test]
fn two_versions_of_a_large_file_are_not_joined() {
    if !has_lfs() {
        return;
    }
    let project = Project::new(&[(".gitattributes", LARGE), ("a.bin", "first")]);
    let (one, two) = (project.request(1, &[("a.bin", "second")]), project.request(2, &[("a.bin", "third")]));
    let main = project.land(&one);
    let joined = project.repo.join(&main, &two, &|_| false, "").unwrap();
    assert_eq!(joined, Joined::Clash(vec!["a.bin".to_owned()]));
    project.repo.bring_main(2, &main, &|_| false).unwrap();
    let own = fs::read_to_string(project.repo.request(2).join("a.bin")).unwrap();
    assert_eq!(own, "third", "without marks inside");
}

#[test]
fn a_place_has_the_version_the_large_files_it_asks_for_and_what_it_keeps() {
    if !has_lfs() {
        return;
    }
    let files = [(".gitattributes", LARGE), ("art/a/one.bin", "one"), ("film/two.bin", "two"), ("old.txt", "o")];
    let project = Project::new(&files);
    let first = project.repo.fetch().unwrap();
    fs::remove_file(project.owner().join("old.txt")).unwrap();
    project.owner_pushes(&[("art/a/one.bin", "one again"), ("new.txt", "n")]);
    let second = project.repo.fetch().unwrap();
    let place = Place {
        large: vec!["art/**".to_owned(), "*.bin".to_owned()],
        keep: vec!["Library/".to_owned(), "logs/*.txt".to_owned()],
        ..Place::default()
    };
    let folder = project.repo.place("unity");
    // The owner already has the large files, so they come without the server.
    fs::rename(project.path().join("origin.git"), project.path().join("away.git")).unwrap();
    write(&folder, &[("Library/a/b", "slow to make")]);
    let read = |path: &str| fs::read_to_string(folder.join(path)).unwrap();
    for _ in 0..2 {
        for (version, text) in [(&first, "one"), (&second, "one again"), (&second, "one again")] {
            write(&folder, &[("art/a/one.bin", "somebody"), ("rest/x.tmp", "x"), ("logs/a.txt", "a"), ("logs/b", "b")]);
            write(&folder, &[("sub/Library/c", "not that one")]);
            project.repo.move_place("unity", &place, version).unwrap();
            assert_eq!(
                (&*read("art/a/one.bin"), &*read("Library/a/b"), &*read("logs/a.txt")),
                (text, "slow to make", "a")
            );
            assert!(read("film/two.bin").starts_with("version https://git-lfs"));
            assert!(!folder.join("rest").exists() && !folder.join("sub").exists() && !folder.join("logs/b").exists());
            assert_eq!(folder.join("new.txt").exists(), *version == second);
            assert_eq!(folder.join("old.txt").exists(), *version == first);
        }
    }
    // A download that broke leaves small files behind, and the next time they are mended.
    fs::write(folder.join("art/a/one.bin"), project.read(&second.commit, "art/a/one.bin").unwrap()).unwrap();
    project.repo.move_place("unity", &place, &second).unwrap();
    assert_eq!(read("art/a/one.bin"), "one again");
}

#[test]
fn a_place_cannot_have_the_name_of_something_else() {
    let project = Project::new(&[("boat.txt", "one")]);
    let main = project.repo.fetch().unwrap();
    for name in ["", ".", "..", "../owner", "repo.git", "r12", "a/b"] {
        assert!(project.repo.move_place(name, &Place::default(), &main).is_err(), "{name}");
    }
    for name in [SUM, CHAT, "r-phone", "unity_2"] {
        project.repo.move_place(name, &Place::default(), &main).unwrap();
        assert!(project.repo.place(name).join("boat.txt").exists());
    }
}

#[test]
fn files_of_a_step_go_into_the_sum() {
    if !has_lfs() {
        return;
    }
    let project = Project::new(&[(".gitattributes", LARGE), (".gitignore", "made/\n"), ("boat.txt", "one")]);
    let head = project.request(1, &[("boat.txt", "two")]);
    let main = project.main();
    let sum = clean(project.repo.join(&main, &head, &|_| false, "Two boats\n\nand a pond").unwrap());
    let written = project.path().join("written");
    write(&written, &[("made/map.txt", "a map"), ("made/map.bin", "a large map"), ("other.txt", "o")]);
    let files = ["made/map.txt", "made/map.bin"].map(str::to_owned);
    let with = || project.repo.with_files(&sum, &written, &files).unwrap();
    let all = with();
    assert_eq!(with().tree, all.tree);
    assert_eq!(project.read(&all.commit, "made/map.txt").as_deref(), Some("a map"));
    assert!(project.read(&all.commit, "made/map.bin").unwrap().starts_with("version https://git-lfs"));
    assert_eq!((project.read(&all.commit, "other.txt"), project.parents(&all.commit)), (None, vec![main, head]));
    let message = ask(project.repo.git().args(["show", "-s", "--format=%B", &all.commit.0])).unwrap();
    assert_eq!(message.trim_end(), "Two boats\n\nand a pond");
    assert_eq!(project.repo.with_files(&all, &written, &files).unwrap(), all);
    assert_eq!(project.repo.with_files(&sum, &written, &[]).unwrap(), sum);
    assert!(project.repo.with_files(&sum, &written, &["nothing.txt".to_owned()]).is_err());
}

#[test]
fn the_folder_of_another_program_is_taken_over_and_stays_as_it_is() {
    if !has_lfs() {
        return;
    }
    let files = [(".gitattributes", LARGE), ("boat.txt", "one"), ("old.txt", "x"), ("a.bin", "large")];
    let project = Project::new(&files);
    let main = project.main();
    let folder = project.path().join("other one");
    say(&project.owner(), &["worktree", "add", "-b", "theirs", folder.to_str().unwrap()]);
    write(&folder, &[("saved.bin", "only here"), ("boat.txt", "saved")]);
    say(&folder, &["add", "--all"]);
    say(&folder, &["commit", "-m", "theirs"]);
    let saved = Commit(say(&folder, &["rev-parse", "HEAD"]).trim().to_owned());
    assert_eq!(project.repo.take(&folder).unwrap().commit, saved);

    write(&folder, &[("boat.txt", "staged")]);
    say(&folder, &["add", "--all"]);
    write(&folder, &[("boat.txt", "not saved"), ("new.txt", "n"), ("new.bin", "large and new")]);
    fs::remove_file(folder.join("old.txt")).unwrap();
    let look = || (say(&folder, &["status", "--short"]), say(&folder, &["show-ref"]), say(&folder, &["count-objects"]));
    let index =
        || fs::read(say(&folder, &["rev-parse", "--path-format=absolute", "--git-path", "index"]).trim()).unwrap();
    let (before, index_before) = (look(), index());
    let taken = project.repo.take(&folder).unwrap();
    assert_eq!(project.repo.take(&folder).unwrap().tree, taken.tree);
    assert_eq!(index(), index_before);
    assert_eq!(look(), before);
    assert_eq!(project.parents(&taken.commit), [saved]);
    let read = |path| project.read(&taken.commit, path);
    assert_eq!(
        (read("boat.txt"), read("old.txt"), read("new.txt")),
        (Some("not saved".into()), None, Some("n".into()))
    );

    project.repo.make_folder(7, &taken.commit).unwrap();
    assert_eq!(project.repo.began(&main, &taken.commit).unwrap().commit, main);
    project.land(&taken.commit);
    assert_eq!(project.large_files_of_the_server(), 3, "also the one that only the other folder had");
    assert!(project.repo.take(project.path()).is_err());
}

#[test]
fn the_pull_request_is_opened_once() {
    let project = Project::new(&[("boat.txt", "one")]);
    let script = project.path().join("gh.sh");
    fs::write(&script, include_str!("../../../tests/support/gh.sh")).unwrap();
    let gh = || {
        let mut gh = program("sh");
        gh.arg(&script);
        gh
    };
    let head = project.request(12, &[("boat.txt", "two")]);
    for _ in 0..2 {
        let address = project.repo.open_pull_with(&gh, 12, "Two boats", "They float.\n").unwrap();
        assert_eq!(address, "https://github.com/example/paper-boats/pull/87");
    }
    let asked = fs::read_to_string(project.path().join("gh.asked")).unwrap();
    assert_eq!(asked.matches("pr create --head powercrew/12 --base main --title Two boats").count(), 1, "{asked}");
    assert_eq!(fs::read_to_string(project.path().join("gh.body")).unwrap(), "They float.\n");
    assert_eq!(say(&project.path().join("origin.git"), &["rev-parse", "powercrew/12"]).trim(), head.0);
    let next = project.save(12, &[("boat.txt", "three")]);
    project.repo.open_pull_with(&gh, 12, "Two boats", "").unwrap();
    assert_eq!(say(&project.path().join("origin.git"), &["rev-parse", "powercrew/12"]).trim(), next.0);
    let away = || program("/no/such/gh");
    assert!(project.repo.open_pull_with(&away, 12, "", "").is_err());
}

#[test]
fn changes_have_their_content_and_their_lines() {
    let project = Project::new(&[("a.txt", "1\n2\n"), ("b.txt", "1\n"), ("c.txt", "same\n")]);
    let main = project.main();
    project.repo.make_folder(1, &main).unwrap();
    fs::rename(project.repo.request(1).join("b.txt"), project.repo.request(1).join("moved.txt")).unwrap();
    fs::write(project.repo.request(1).join("z.dat"), [0, 1, 2]).unwrap();
    let head = project.save(1, &[("a.txt", "1\n3\n4\n"), (":odd\tname", "x\n")]);
    let changes = project.repo.changes(&main, &head).unwrap();
    let short = |change: &Change| (change.path.clone(), change.blob.is_some(), change.added, change.removed);
    assert_eq!(
        changes.iter().map(short).collect::<Vec<_>>(),
        [
            (":odd\tname".to_owned(), true, Some(1), Some(0)),
            ("a.txt".to_owned(), true, Some(2), Some(1)),
            ("b.txt".to_owned(), false, Some(0), Some(1)),
            ("moved.txt".to_owned(), true, Some(1), Some(0)),
            ("z.dat".to_owned(), true, None, None),
        ]
    );
    assert!(project.repo.changes(&head, &head).unwrap().is_empty());
    assert_eq!(project.repo.read(&head, "nothing").unwrap(), None);
    assert!(project.repo.read(&Commit("0123".to_owned()), "a.txt").is_err());
}

#[test]
fn what_is_missing_in_git_is_said() {
    let git = |script: &str| {
        let words = ["-c".to_owned(), format!("{script}\nexec git \"$@\""), "git".to_owned()].map(OsString::from);
        move || {
            let mut git = program("sh");
            git.args(&words);
            git
        }
    };
    assert_eq!(missing_in(&git("")), None);
    let old = "case \"$*\" in *merge-tree*) exit 129 ;; esac";
    assert_eq!(missing_in(&git(old)).as_deref(), Some("git 2.38"));
    assert_eq!(missing_in(&git("exit 1")).as_deref(), Some("git"));
    assert_eq!(missing_in(&|| program("/no/such/git")).as_deref(), Some("git"));
    assert_eq!(missing(), None);
}

#[test]
fn a_command_that_hangs_is_ended_with_what_it_started() {
    let folder = tempfile::tempdir().unwrap();
    let start = Instant::now();
    let script = "trap 'echo > asked; kill $!; exit' TERM; sleep 60 & wait";
    let end = run(program("sh").args(["-c", script]).current_dir(&folder), "", Duration::from_millis(500));
    assert!(end.is_err() && start.elapsed() < Duration::from_secs(20));
    assert!(folder.path().join("asked").exists());
}

#[test]
fn what_a_killed_git_left_behind_stops_nobody() {
    let project = Project::new(&[("boat.txt", "one")]);
    project.request(12, &[("boat.txt", "two")]);
    let (bare, admin) = (project.repo.bare(), project.repo.admin("r12"));
    let locks = [branch(12), project.repo.main_ref(), gone(12), "worktrees/r12/index".to_owned()];
    for lock in &locks {
        write(&bare, &[(&format!("{lock}.lock"), "")]);
    }
    write(&admin, &[("index.99999999.0", "half"), ("index.99999999.0.lock", "")]);
    let head = project.save(12, &[("boat.txt", "three")]);
    assert_eq!(project.read(&head, "boat.txt").as_deref(), Some("three"));
    project.main();
    assert!(!admin.join("index.99999999.0").exists());
    project.repo.remove_folder(12).unwrap();
}

/// A whole life, in a process that is killed at any moment and begins again, as the service does.
#[test]
fn chores_that_are_killed_at_any_moment_can_be_repeated() {
    const PLACE: &str = "POWERCREW_TEST_KILLED";
    let life = |repo: &Repository| {
        repo.make_folder(1, &repo.began(&repo.fetch()?.commit, &repo.fetch()?.commit)?.commit)?;
        let folder = repo.request(1);
        for at in 0..3 {
            fs::write(folder.join("boat.txt"), format!("{at}\n"))?;
            fs::write(folder.join(format!("{at}.txt")), "x")?;
            let head = repo.snapshot(1, "work")?.head;
            let main = repo.fetch()?;
            repo.bring_main(1, &main.commit, &|_| false)?;
            repo.move_place(SUM, &Place::default(), &head)?;
            if let Joined::Clean(sum) = repo.join(&main.commit, &head.commit, &|_| false, "sum")? {
                repo.push(&sum.commit)?;
            }
        }
        repo.remove_folder(1)
    };
    if let Some(home) = std::env::var_os(PLACE) {
        let repo = Repository { home: home.into(), main: "main".to_owned() };
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            // Errors are no surprise here: a git of the process before can still be at work.
            let _ = life(&repo);
        }
        return;
    }
    let project = Project::new(&[("boat.txt", "one\n")]);
    // So many that a folder takes its time to come and to go.
    for at in 0..1000 {
        write(&project.owner(), &[(&format!("other/{at}.txt"), "o\n")]);
    }
    project.owner_pushes(&[]);
    let whole =
        |commit: &Commit| (0..1000).step_by(50).all(|at| project.read(commit, &format!("other/{at}.txt")).is_some());
    let name = "crew::git::tests::chores_that_are_killed_at_any_moment_can_be_repeated";
    for round in 0..20 {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", name]).env(PLACE, &project.repo.home).stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = child.spawn().unwrap();
        thread::sleep(Duration::from_millis(40 + round * 37 % 400));
        child.kill().unwrap();
        child.wait().unwrap();
        for name in [project.repo.main_ref(), branch(1)] {
            if let Some(commit) = project.repo.find_ref(&name).unwrap() {
                assert!(whole(&commit), "half a folder was saved");
            }
        }
    }
    thread::sleep(Duration::from_secs(1));
    life(&project.repo).unwrap();
    assert!(!project.repo.request(1).exists());
    let (main, head) = (project.main(), project.repo.version(&branch(1)).unwrap().commit);
    for commit in [&main, &head] {
        assert_eq!(project.read(commit, "boat.txt").as_deref(), Some("2\n"));
        assert!(whole(commit));
    }
    ask(project.repo.git().args(["rev-list", "--objects", "--all"])).unwrap();
}
