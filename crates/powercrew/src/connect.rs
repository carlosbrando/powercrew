//! Puts Powercrew in front of the owner's commands, and takes it out again.
//!
//! Everything it changes outside its own folder is written down first, with a copy of the file as it was. A file that
//! nobody touched since goes back to that copy; from any other, only our part is taken out.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf, absolute};
use std::{env, fs, io};

use anyhow::{Context, Result, anyhow, bail};
use powercrew_core::classify::{AGENTS, SHIMS};
use powercrew_core::governor::Mode;
use powercrew_core::{COMMAND, shell};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::What;
use crate::hook;
use crate::launchd::{login_path, user_shell};
use crate::paths::{Home, claude_folder, is_same, name_of, named_by, user_home, write_atomically};
use crate::text::{self, Lang};

/// `mode` is the one that the service works in now.
pub fn connect(home: &Home, lang: Lang, mode: Mode, what: What, folders: &[PathBuf]) -> Result<i32> {
    let owner = Owner::find()?;
    let done = match what {
        What::Shell | What::Agents => connect_programs(home, &owner, lang, what, &search_path())?,
        What::Claude => connect_claude(home, &owner, lang, &claude_folders(&owner, folders)?, &search_path())?,
    };
    println!("{}", connected(lang, what, &done));
    if !done.names.is_empty() && mode < Mode::Queue {
        let text = lang.pick(
            "For now nothing waits. `powercrew mode queue` makes heavy work wait for its turn.",
            "Por enquanto nada espera. `powercrew mode queue` faz o trabalho pesado esperar a vez.",
        );
        println!("{text}");
    }
    Ok(report(lang, &done))
}

pub fn disconnect(home: &Home, lang: Lang, what: What, folders: &[PathBuf]) -> Result<i32> {
    let owner = Owner::find()?;
    let done = match what {
        What::Shell | What::Agents => disconnect_programs(home, &owner, what)?,
        What::Claude if folders.is_empty() => disconnect_claude(home, &owner, &[])?,
        What::Claude => disconnect_claude(home, &owner, &claude_folders(&owner, folders)?)?,
    };
    println!("{}", disconnected(lang, what, &done));
    Ok(report(lang, &done))
}

/// What is connected now.
#[derive(Debug, PartialEq)]
pub struct Connections {
    pub claude: Vec<ClaudeFolder>,
    pub programs: Vec<Program>,
}

/// A settings folder of Claude Code that was connected.
#[derive(Debug, PartialEq)]
pub struct ClaudeFolder {
    pub folder: String,
    /// Whether the hook is still there.
    pub hooked: bool,
}

/// A program that we stand in front of.
#[derive(Debug, PartialEq)]
pub struct Program {
    pub name: String,
    /// Whether the real one is still where it was.
    pub found: bool,
}

pub fn state(home: &Home) -> Connections {
    state_of(home, &user_home().unwrap_or_default())
}

fn state_of(home: &Home, owner: &Path) -> Connections {
    let changes = Changes::load(home).unwrap_or_default();
    let has = |change: &Change, part: &Part| {
        read_text(&change.path).ok().flatten().is_some_and(|text| part.remove(&text).is_ok_and(|rest| rest != text))
    };
    let of = |what: Owned| changes.files.iter().filter(move |change| change.what == what);
    let claude_part = Part::hook(home);
    Connections {
        claude: of(Owned::Claude)
            .map(|change| ClaudeFolder {
                folder: short(owner, change.path.parent().unwrap_or(&change.path)),
                hooked: claude_part.as_ref().is_ok_and(|part| has(change, part)),
            })
            .collect(),
        programs: load_programs(home)
            .into_iter()
            .map(|(name, path)| Program { name, found: is_program(Path::new(&path)) })
            .collect(),
    }
}

/// Where the owner keeps things.
struct Owner {
    home: PathBuf,
    /// The name of the shell that their terminals open.
    shell: String,
    /// The folder of the zsh files, when it is not the home folder.
    zsh: Option<PathBuf>,
    fish: PathBuf,
    claude: PathBuf,
    applications: PathBuf,
}

impl Owner {
    fn find() -> Result<Owner> {
        let home = user_home()?;
        Ok(Owner {
            shell: name_of(&user_shell()),
            zsh: named_by("ZDOTDIR"),
            fish: named_by("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join("fish"),
            claude: absolute(claude_folder()?)?,
            applications: "/Applications".into(),
            home,
        })
    }

    /// Whether their shell reads the files that we change.
    fn is_covered(&self) -> bool {
        matches!(self.shell.as_str(), "zsh" | "bash" | "fish")
    }

    /// The files that put us in front of `PATH`. In a login shell macOS rearranges it after `.zshenv`, and `.zshrc`
    /// often does so again, which is why one file is not enough.
    fn shell_files(&self) -> Vec<PathBuf> {
        let zsh = self.zsh.as_ref().unwrap_or(&self.home);
        let mut files = vec![zsh.join(".zshenv"), zsh.join(".zprofile"), zsh.join(".zshrc")];
        // The `.zshenv` of the home folder may be the one that says where the others are. Then zsh reads it instead.
        let first = self.home.join(".zshenv");
        if *zsh != self.home && first.exists() {
            files.retain(|file| file.exists() || !file.ends_with(".zshenv"));
            files.insert(0, first);
        }
        // A login shell reads only the first of these, so a new one would hide the others.
        let login = [".bash_profile", ".bash_login", ".profile"].map(|name| self.home.join(name));
        let created = (!login.iter().any(|file| file.exists())).then(|| login[0].clone());
        let bash = login.into_iter().chain([self.home.join(".bashrc")]).filter(|file| file.exists());
        files.extend(bash.chain(created));
        if self.shell == "fish" || self.fish.exists() {
            files.push(self.fish.join("conf.d/powercrew.fish"));
        }
        distinct(files)
    }

    /// Places where a program may be without being in `PATH`.
    fn usual_place(&self, name: &str) -> Option<PathBuf> {
        match name {
            "blender" => Some(self.applications.join("Blender.app/Contents/MacOS/Blender")),
            "unity" => Some(self.home.join(".unity/bin/unity")),
            "cargo" => Some(self.home.join(".cargo/bin/cargo")),
            "claude" => Some(self.home.join(".local/bin/claude")),
            _ => None,
        }
    }
}

/// Without the files that are another name of one before them.
fn distinct(files: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    let is_new = |file: &PathBuf| seen.insert(fs::canonicalize(file).unwrap_or_else(|_| file.clone()));
    files.into_iter().filter(is_new).collect()
}

/// A path as people say it, without the name of the owner in it.
fn short(owner: &Path, path: &Path) -> String {
    match path.strip_prefix(owner) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// What was changed outside our folder.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Changes {
    shell: bool,
    /// What `shell` does, when it was only turned on for the hook of Claude Code.
    shell_for_claude: bool,
    agents: bool,
    files: Vec<Change>,
    /// What other parts of Powercrew keep in the same file.
    #[serde(flatten)]
    others: Map<String, Value>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Change {
    path: PathBuf,
    what: Owned,
    /// The copy of the file as it was. Without one, there was no file.
    backup: Option<String>,
    /// The topmost folder that did not exist either.
    #[serde(default)]
    folder: Option<PathBuf>,
    /// The digest of what we wrote. While the file still has it, nobody touched it since.
    written: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Owned {
    Shell,
    Claude,
}

impl Changes {
    fn load(home: &Home) -> Result<Changes> {
        let path = home.changes();
        match read_text(&path)? {
            Some(text) => serde_json::from_str(&text).with_context(|| format!("{} is damaged", name_of(&path))),
            None => Ok(Changes::default()),
        }
    }

    fn save(&self, home: &Home) -> Result<()> {
        write(&home.changes(), &serde_json::to_string_pretty(self)?)
    }

    /// Whether we stand in front of programs because of this.
    fn are_for(&mut self, what: What) -> &mut bool {
        match what {
            What::Shell => &mut self.shell,
            What::Agents => &mut self.agents,
            What::Claude => &mut self.shell_for_claude,
        }
    }

    fn of(&self, path: &Path) -> Option<&Change> {
        self.files.iter().find(|change| change.path == path)
    }

    /// The name by which a file was changed. It can have others, such as one through a link to its folder.
    fn known_as(&self, path: &Path) -> PathBuf {
        self.files.iter().find(|change| is_same(&change.path, path)).map_or(path, |change| &change.path).to_owned()
    }

    fn has_claude(&self) -> bool {
        self.files.iter().any(|change| change.what == Owned::Claude)
    }

    fn forget(&mut self, path: &Path) {
        self.files.retain(|change| change.path != path);
    }
}

/// What we add to a file.
enum Part {
    /// Lines for a shell, between two marks.
    Lines(String),
    /// The hook of Claude Code, and the socket that commands in its sandbox may use.
    Hook { command: String, socket: String },
}

impl Part {
    fn hook(home: &Home) -> Result<Part> {
        let socket = home.socket()?;
        let socket = socket.to_str().context("the path of the socket is not readable text")?;
        let program = home.bin().join(COMMAND);
        let program = shell::quote(program.to_str().context("the path of powercrew is not readable text")?);
        // Silent when somebody removed our folder by hand.
        let command = format!("[ ! -x {program} ] || {program} hook claude");
        Ok(Part::Hook { command, socket: socket.to_owned() })
    }

    fn owned(&self) -> Owned {
        match self {
            Part::Lines(_) => Owned::Shell,
            Part::Hook { .. } => Owned::Claude,
        }
    }

    /// The text with our part, which it does not have yet.
    fn add(&self, text: &str) -> Result<String> {
        match self {
            Part::Lines(lines) => {
                let gap = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
                Ok(format!("{text}{gap}{BEGIN}\n{lines}{END}\n"))
            }
            Part::Hook { command, socket } => {
                let mut settings = if text.trim().is_empty() { json!({}) } else { serde_json::from_str(text)? };
                let handler = json!({ "type": "command", "command": command, "timeout": HOOK_SECONDS });
                let group = json!({ "matcher": hook::TOOL, "hooks": [handler] });
                list_in(&mut settings, &["hooks", "PreToolUse"])?.push(group);
                list_in(&mut settings, &["sandbox", "network", "allowUnixSockets"])?.push(socket.as_str().into());
                formatted_like(text, &settings)
            }
        }
    }

    /// The text without our part. Without anything of ours in it, it comes back as it was.
    fn remove(&self, text: &str) -> Result<String> {
        if !text.contains(COMMAND) {
            return Ok(text.to_owned());
        }
        match self {
            Part::Lines(_) => Ok(without_lines(text)),
            Part::Hook { command, socket } => {
                let mut settings: Value = serde_json::from_str(text)?;
                let hooks = remove_from(&mut settings, &["hooks", "PreToolUse"], &mut |group| {
                    remove_from(group, &["hooks"], &mut |handler| handler["command"] == command.as_str())
                        && group.get("hooks").is_none()
                });
                let sockets = ["sandbox", "network", "allowUnixSockets"];
                let socket = remove_from(&mut settings, &sockets, &mut |path| *path == socket.as_str());
                if hooks || socket { formatted_like(text, &settings) } else { Ok(text.to_owned()) }
            }
        }
    }
}

const BEGIN: &str = "# >>> powercrew >>>";
const END: &str = "# <<< powercrew <<<";
/// The hook answers at once. This is for a computer in trouble.
const HOOK_SECONDS: u32 = 5;

/// Takes out what is between our marks, as many times as it is there. A mark without its pair stays, so that the
/// owner's lines never go with it.
fn without_lines(text: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut opened = None;
    for line in text.split_inclusive('\n') {
        match (line.trim_end(), opened) {
            (BEGIN, _) => opened = Some(kept.len()),
            (END, Some(start)) => {
                kept.truncate(start);
                opened = None;
                continue;
            }
            _ => {}
        }
        kept.push(line);
    }
    kept.concat()
}

/// The list at the end of these keys, created when missing.
fn list_in<'a>(settings: &'a mut Value, keys: &[&str]) -> Result<&'a mut Vec<Value>> {
    let unexpected = || anyhow!("`{}` is not what it should be", keys.join("."));
    let mut place = settings;
    for (index, key) in keys.iter().enumerate() {
        let empty = if index + 1 == keys.len() { json!([]) } else { json!({}) };
        place = place.as_object_mut().ok_or_else(unexpected)?.entry(*key).or_insert(empty);
    }
    place.as_array_mut().ok_or_else(unexpected)
}

/// Takes what is ours from the list at the end of these keys, with whatever is left empty by that. Whether there was
/// something, which may also be deeper inside a member that stays.
fn remove_from(settings: &mut Value, keys: &[&str], ours: &mut dyn FnMut(&mut Value) -> bool) -> bool {
    let Some((key, rest)) = keys.split_first() else {
        let Some(list) = settings.as_array_mut() else { return false };
        let before = list.clone();
        list.retain_mut(|member| !ours(member));
        return *list != before;
    };
    let Some(inner) = settings.get_mut(*key) else { return false };
    let found = remove_from(inner, rest, ours);
    let empty = inner.as_array().is_some_and(Vec::is_empty) || inner.as_object().is_some_and(Map::is_empty);
    if found
        && empty
        && let Some(settings) = settings.as_object_mut()
    {
        settings.shift_remove(*key);
    }
    found
}

/// Writes settings with the indentation and the last line of the text they came from.
fn formatted_like(text: &str, settings: &Value) -> Result<String> {
    let indented = text.lines().find(|line| line.starts_with([' ', '\t']));
    let indent = indented.map_or("  ", |line| &line[..line.len() - line.trim_start().len()]);
    let mut bytes = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    settings.serialize(&mut serde_json::Serializer::with_formatter(&mut bytes, formatter))?;
    let mut result = String::from_utf8(bytes)?;
    if text.is_empty() || text.ends_with('\n') {
        result.push('\n');
    }
    Ok(result)
}

fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The text of a file, or `None` when there is no file.
fn read_text(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", name_of(path))),
    }
}

fn write(path: &Path, text: &str) -> Result<()> {
    write_atomically(path, text).with_context(|| format!("cannot write {}", name_of(path)))
}

fn backups(home: &Home) -> PathBuf {
    home.folder().join("backups")
}

/// The file as it would be without us, from the copy when nobody touched it since. `None` when there was no file.
fn without_us(home: &Home, change: Option<&Change>, part: &Part, now: Option<&str>) -> Result<Option<String>> {
    let Some(now) = now else { return Ok(None) };
    if let Some(change) = change.filter(|change| change.written == digest(now)) {
        let Some(backup) = &change.backup else { return Ok(None) };
        if let Ok(text) = fs::read_to_string(backups(home).join(backup)) {
            return Ok(Some(text));
        }
    }
    let rest = part.remove(now)?;
    let was_ours = change.is_some_and(|change| change.backup.is_none()) && matches!(rest.trim(), "" | "{}");
    Ok((!was_ours).then_some(rest))
}

/// Adds our part to a file, after keeping a copy and writing down what is about to change.
fn put(home: &Home, changes: &mut Changes, path: &Path, part: &Part) -> Result<()> {
    let path = &changes.known_as(path);
    let now = read_text(path)?;
    let before = without_us(home, changes.of(path), part, now.as_deref())?;
    let wanted = part.add(before.as_deref().unwrap_or_default())?;
    let backup = match &before {
        Some(text) => {
            let name = format!("{}-{}", &digest(&path.to_string_lossy())[..12], name_of(path));
            fs::create_dir_all(backups(home))?;
            write(&backups(home).join(&name), text)?;
            Some(name)
        }
        None => None,
    };
    let folder = match changes.of(path) {
        Some(change) => change.folder.clone(),
        None => path.ancestors().skip(1).take_while(|folder| !folder.exists()).last().map(Path::to_owned),
    };
    changes.forget(path);
    let written = digest(&wanted);
    changes.files.push(Change { path: path.to_owned(), what: part.owned(), backup, folder, written });
    changes.save(home)?;
    path.parent().map_or(Ok(()), fs::create_dir_all)?;
    if now.as_deref() != Some(&wanted) { write(path, &wanted) } else { Ok(()) }
}

/// Takes our part out of a file. Whether there was something to take out.
fn take_out(home: &Home, changes: &mut Changes, path: &Path, part: &Part) -> Result<bool> {
    let path = &changes.known_as(path);
    let now = read_text(path)?;
    let before = without_us(home, changes.of(path), part, now.as_deref())?;
    match &before {
        Some(text) if before != now => write(path, text)?,
        None if now.is_some() => {
            fs::remove_file(path).with_context(|| format!("cannot remove {}", name_of(path)))?;
        }
        _ => {}
    }
    if let Some(change) = changes.of(path).cloned() {
        changes.forget(path);
        changes.save(home)?;
        let ours = |folder: &&Path| change.folder.as_ref().is_some_and(|top| folder.starts_with(top));
        for folder in path.ancestors().skip(1).take_while(ours) {
            let _ = fs::remove_dir(folder);
        }
        if let Some(backup) = change.backup {
            let _ = fs::remove_file(backups(home).join(backup));
            let _ = fs::remove_dir(backups(home));
        }
    }
    Ok(before != now)
}

/// What was done, to be told.
#[derive(Debug, Default)]
struct Done {
    /// Programs or folders.
    names: Vec<String>,
    /// The programs, when the names are folders and this changed too.
    programs: Option<Vec<String>>,
    /// The shell of the owner, when it reads none of our files.
    uncovered: Option<String>,
    /// Whether the hook of Claude Code is left without what it needs.
    alone: bool,
    /// Files that could not be changed, and why.
    failures: Vec<(String, String)>,
}

impl Done {
    fn failed(&mut self, owner: &Owner, path: &Path, error: &anyhow::Error) {
        self.failures.push((short(&owner.home, path), error.root_cause().to_string()));
    }
}

fn names_of(what: What) -> &'static [&'static str] {
    if what == What::Agents { AGENTS } else { SHIMS }
}

/// Refuses before anything changes.
fn check_home(home: &Home, lang: Lang) -> Result<()> {
    if !home.bin().join(COMMAND).is_file() {
        bail!(lang.pick("powercrew is not installed yet", "o powercrew ainda não está instalado"));
    }
    if home.folder().to_str().is_none_or(|folder| folder.contains([':', '\n'])) {
        bail!(lang.pick(
            "a folder with `:` in its name cannot go in PATH; set POWERCREW_HOME to another one",
            "uma pasta com `:` no nome não pode entrar no PATH; aponte POWERCREW_HOME para outra",
        ));
    }
    Ok(())
}

fn connect_programs(home: &Home, owner: &Owner, lang: Lang, what: What, search: &[PathBuf]) -> Result<Done> {
    check_home(home, lang)?;
    let mut changes = Changes::load(home)?;
    let mut programs = load_programs(home);
    let mut done = Done::default();
    fs::create_dir_all(home.shims())?;
    for name in names_of(what) {
        match real_program(home, owner, name, search).and_then(|path| path.into_os_string().into_string().ok()) {
            Some(path) => {
                link(home, name)?;
                programs.insert((*name).to_owned(), path);
                done.names.push((*name).to_owned());
            }
            None => unlink(home, name, &mut programs)?,
        }
    }
    save_programs(home, &programs)?;
    if done.names.is_empty() {
        return Ok(done);
    }
    done.uncovered = (!owner.is_covered()).then(|| owner.shell.clone());
    // Where the others are found, so is the command that they speak of.
    link(home, COMMAND)?;
    write(&home.shell_env(), &shell_env(home, &owner.home)?)?;
    *changes.are_for(what) = true;
    changes.save(home)?;
    for path in owner.shell_files() {
        let is_fish = path.extension().is_some_and(|kind| kind == "fish");
        let part = Part::Lines(if is_fish { fish_lines(home, &owner.home)? } else { shell_lines(home) });
        if let Err(error) = put(home, &mut changes, &path, &part) {
            done.failed(owner, &path, &error);
        }
    }
    Ok(done)
}

/// Works also when the list of changes is lost: our part of a file can be told by itself.
fn disconnect_programs(home: &Home, owner: &Owner, what: What) -> Result<Done> {
    let mut changes = Changes::load(home).unwrap_or_default();
    let mut programs = load_programs(home);
    let mut done = Done::default();
    *changes.are_for(what) = false;
    if what == What::Shell {
        changes.shell_for_claude = false;
    }
    let gone = if what == What::Claude && changes.shell { &[] } else { names_of(what) };
    for name in gone {
        if programs.contains_key(*name) {
            done.names.push((*name).to_owned());
        }
        unlink(home, name, &mut programs)?;
    }
    save_programs(home, &programs)?;
    done.alone = what == What::Shell && changes.has_claude();
    if changes.shell || changes.shell_for_claude || changes.agents {
        changes.save(home)?;
        return Ok(done);
    }
    let part = Part::Lines(shell_lines(home));
    let known: Vec<PathBuf> =
        changes.files.iter().filter(|change| change.what == Owned::Shell).map(|change| change.path.clone()).collect();
    for path in distinct(known.into_iter().chain(owner.shell_files())) {
        // A file that we never changed and cannot read is not our business.
        let known = changes.of(&path).is_some();
        if let (true, Err(error)) = (known, take_out(home, &mut changes, &path, &part)) {
            done.failed(owner, &path, &error);
        }
    }
    remove_if_there(&home.shell_env())?;
    remove_if_there(&home.shims().join(COMMAND))?;
    // Terminals that are still open have this folder in `PATH`, and an absent folder does no harm there.
    let _ = fs::remove_dir(home.shims());
    finish(home, &changes)?;
    Ok(done)
}

/// Leaves no list of changes behind when there are none.
fn finish(home: &Home, changes: &Changes) -> Result<()> {
    let connected = changes.shell || changes.shell_for_claude || changes.agents || !changes.files.is_empty();
    let none = !connected && changes.others.is_empty();
    if none { remove_if_there(&home.changes()) } else { changes.save(home) }
}

fn remove_if_there(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("cannot remove {}", name_of(path)))
        }
        _ => Ok(()),
    }
}

fn link(home: &Home, name: &str) -> Result<()> {
    let (link, target) = (home.shims().join(name), home.bin().join(COMMAND));
    if fs::read_link(&link).is_ok_and(|now| now == target) {
        return Ok(());
    }
    remove_if_there(&link)?;
    symlink(&target, &link).with_context(|| format!("cannot create {}", name_of(&link)))
}

fn unlink(home: &Home, name: &str, programs: &mut BTreeMap<String, String>) -> Result<()> {
    programs.remove(name);
    remove_if_there(&home.shims().join(name))
}

fn load_programs(home: &Home) -> BTreeMap<String, String> {
    let text = fs::read_to_string(home.programs()).unwrap_or_default();
    toml::from_str(&text).unwrap_or_default()
}

fn save_programs(home: &Home, programs: &BTreeMap<String, String>) -> Result<()> {
    if programs.is_empty() {
        remove_if_there(&home.programs())
    } else {
        write(&home.programs(), &toml::to_string(programs)?)
    }
}

fn is_program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

/// The program that a name stands for without us. Not followed through links, because version managers move them.
fn real_program(home: &Home, owner: &Owner, name: &str, search: &[PathBuf]) -> Option<PathBuf> {
    let is_ours = |path: &Path| {
        let real = fs::canonicalize(path).unwrap_or_default();
        real.file_name() == Some(OsStr::new(COMMAND))
            || fs::canonicalize(home.bin().join(COMMAND)).is_ok_and(|us| us == real)
    };
    let folders = search.iter().filter(|folder| folder.is_absolute() && **folder != home.shims());
    folders
        .map(|folder| folder.join(name))
        .chain(owner.usual_place(name))
        .find(|path| is_program(path) && !is_ours(path))
}

/// The folders of `PATH` in a login shell, and then those of this process, which may know more.
fn search_path() -> Vec<PathBuf> {
    let paths = [login_path(&user_shell()).map(OsString::from), env::var_os("PATH")];
    paths.iter().flatten().flat_map(env::split_paths).collect()
}

/// The lines that go in the files of the shell.
fn shell_lines(home: &Home) -> String {
    let file = shell::quote(&home.shell_env().to_string_lossy());
    format!("[ ! -r {file} ] || . {file}\n")
}

/// The same for fish, which reads this file before others that put their own folders first. What a command gets in a
/// `PATH` of its own stays as it is.
fn fish_lines(home: &Home, owner: &Path) -> Result<String> {
    let shims = quoted(&home.shims())?;
    let own_folder = own_folder(home, owner, "    set -gx POWERCREW_HOME ")?;
    Ok(format!(
        r#"# Written by powercrew. `powercrew disconnect shell` takes it out.
if test -d {shims}
    function _powercrew_first --on-variable PATH
        set -l shims {shims}
        if not set -q _powercrew_busy; and test "$PATH[1]" != $shims
            set -g _powercrew_busy
            set PATH $shims (string match --invert -- $shims $PATH)
            set -e _powercrew_busy
        end
    end
    _powercrew_first
{own_folder}end
"#
    ))
}

fn quoted(path: &Path) -> Result<String> {
    path.to_str().map(shell::quote).context("the path of our folder is not readable text")
}

/// The line that says where we are, when it is not the usual place.
fn own_folder(home: &Home, owner: &Path, before: &str) -> Result<String> {
    if home.folder() == owner.join(".powercrew") {
        return Ok(String::new());
    }
    Ok(format!("{before}{}\n", quoted(home.folder())?))
}

/// Puts our folder first in `PATH`, wherever it was. For sh, bash and zsh, as many times as it is read.
fn shell_env(home: &Home, owner: &Path) -> Result<String> {
    let own_folder = own_folder(home, owner, "export POWERCREW_HOME=")?;
    let shims = quoted(&home.shims())?;
    Ok(format!(
        r#"# Written by powercrew. `powercrew disconnect shell` takes it out.
_powercrew_shims={shims}
_powercrew_path=":${{PATH-}}:"
while :; do
    case "$_powercrew_path" in
        *":$_powercrew_shims:"*)
            _powercrew_path=${{_powercrew_path%%":$_powercrew_shims:"*}}:${{_powercrew_path#*":$_powercrew_shims:"}}
            ;;
        *) break ;;
    esac
done
_powercrew_path=${{_powercrew_path#:}}
_powercrew_path=${{_powercrew_path%:}}
PATH=$_powercrew_shims${{_powercrew_path:+:$_powercrew_path}}
export PATH
unset _powercrew_shims _powercrew_path
{own_folder}"#
    ))
}

/// The settings folders that were asked for, or the usual one.
fn claude_folders(owner: &Owner, asked: &[PathBuf]) -> Result<Vec<PathBuf>> {
    if asked.is_empty() {
        return Ok(vec![owner.claude.clone()]);
    }
    asked.iter().map(|folder| absolute(folder).context("a folder without a name")).collect()
}

fn connect_claude(home: &Home, owner: &Owner, lang: Lang, folders: &[PathBuf], search: &[PathBuf]) -> Result<Done> {
    check_home(home, lang)?;
    let part = Part::hook(home)?;
    // Every folder is checked before the first one is changed.
    for folder in folders {
        let path = folder.join("settings.json");
        let file = short(&owner.home, &path);
        if !folder.is_dir() {
            bail!(lang.pick(
                format!("there is no Claude Code folder at {}", short(&owner.home, folder)),
                format!("não há uma pasta do Claude Code em {}", short(&owner.home, folder)),
            ));
        }
        let text = read_text(&path)?.unwrap_or_default();
        part.remove(&text).and_then(|text| part.add(&text)).with_context(|| {
            lang.pick(
                format!("{file} has a mistake, so it was left as it is"),
                format!("{file} tem um erro, então ficou como está"),
            )
        })?;
    }
    let mut changes = Changes::load(home)?;
    let mut done = Done::default();
    for folder in folders {
        let path = folder.join("settings.json");
        match put(home, &mut changes, &path, &part) {
            Ok(()) => done.names.push(short(&owner.home, folder)),
            Err(error) => done.failed(owner, &path, &error),
        }
    }
    // The hook only sends the work to the background. What waits there is the program in front of it.
    if !done.names.is_empty() && !changes.shell {
        let shell = connect_programs(home, owner, lang, What::Claude, search)?;
        done.programs = (!changes.shell_for_claude).then_some(shell.names);
        done.uncovered = shell.uncovered;
        done.failures.extend(shell.failures);
    }
    Ok(done)
}

/// Without folders, all that were connected, and the usual ones.
fn disconnect_claude(home: &Home, owner: &Owner, folders: &[PathBuf]) -> Result<Done> {
    let part = Part::hook(home)?;
    let mut changes = Changes::load(home).unwrap_or_default();
    let mut done = Done::default();
    let mut files: Vec<PathBuf> = folders.iter().map(|folder| folder.join("settings.json")).collect();
    if folders.is_empty() {
        let ours = changes.files.iter().filter(|change| change.what == Owned::Claude);
        files.extend(ours.map(|change| change.path.clone()));
        files.extend([&owner.claude, &owner.home.join(".claude")].map(|folder| folder.join("settings.json")));
    }
    for path in distinct(files) {
        let known = changes.of(&path).is_some() || !folders.is_empty();
        match take_out(home, &mut changes, &path, &part) {
            Ok(true) => done.names.push(short(&owner.home, path.parent().unwrap_or(&path))),
            Err(error) if known => done.failed(owner, &path, &error),
            _ => {}
        }
    }
    finish(home, &changes)?;
    if changes.shell_for_claude && !changes.has_claude() {
        let shell = disconnect_programs(home, owner, What::Claude)?;
        done.programs = (!shell.names.is_empty()).then_some(shell.names);
        done.failures.extend(shell.failures);
    }
    Ok(done)
}

/// `a, b and c`
fn listed(lang: Lang, names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{}{}{last}", first.join(", "), lang.pick(" and ", " e ")),
    }
}

fn connected(lang: Lang, what: What, done: &Done) -> String {
    let names = listed(lang, &done.names);
    if done.names.is_empty() {
        let wanted = names_of(what).join(", ");
        return match what {
            What::Claude => lang.pick("Nothing was changed.", "Nada foi mudado.").to_owned(),
            _ => lang.pick(
                format!("None of these is installed, so nothing was changed: {wanted}."),
                format!("Nenhum destes está instalado, então nada foi mudado: {wanted}."),
            ),
        };
    }
    let mut said = vec![match what {
        What::Shell if done.uncovered.is_some() => lang.pick(
            format!("Powercrew now stands in front of {names} for your agents."),
            format!("O powercrew agora fica na frente de {names} para os agentes."),
        ),
        What::Shell => lang.pick(
            format!("Powercrew now stands in front of {names}, for you and for your agents."),
            format!("O powercrew agora fica na frente de {names}, tanto para você quanto para os agentes."),
        ),
        What::Agents => lang.pick(
            format!("Powercrew now stands in front of {names}, and refuses a new agent when memory is short."),
            format!("O powercrew agora fica na frente de {names} e recusa um agente novo quando falta memória."),
        ),
        What::Claude => lang.pick(
            format!(
                "Claude Code ({names}) now sends heavy commands to the background, where they wait for their turn."
            ),
            format!(
                "O Claude Code ({names}) agora manda os comandos pesados para o segundo plano, onde esperam a vez."
            ),
        ),
    }];
    match &done.programs {
        Some(programs) if programs.is_empty() => {
            let wanted = names_of(what).join(", ");
            said.push(lang.pick(
                format!("None of these is installed yet: {wanted}. After installing one, run this again."),
                format!("Nenhum destes está instalado ainda: {wanted}. Depois de instalar um, rode isto de novo."),
            ));
        }
        Some(programs) => {
            let programs = listed(lang, programs);
            said.push(lang.pick(
                format!("For that, Powercrew now also stands in front of {programs}, as with `powercrew connect shell`."),
                format!("Para isso, o powercrew agora também fica na frente de {programs}, como com `powercrew connect shell`."),
            ));
        }
        None => {}
    }
    if let Some(shell) = &done.uncovered {
        said.push(lang.pick(
            format!("Your shell, `{shell}`, is not covered. There, put `powercrew run --` in front of the command."),
            format!("O seu shell, `{shell}`, fica de fora. Nele, coloque `powercrew run --` na frente do comando."),
        ));
    }
    if what != What::Claude || done.programs.as_ref().is_some_and(|programs| !programs.is_empty()) {
        said.push(
            lang.pick(
                "Close and reopen your terminals and agents so that they notice.",
                "Feche e abra de novo os terminais e os agentes para que percebam.",
            )
            .to_owned(),
        );
    }
    said.join("\n")
}

fn disconnected(lang: Lang, what: What, done: &Done) -> String {
    let names = listed(lang, &done.names);
    if done.names.is_empty() {
        return lang.pick("There was nothing to take out.", "Não havia nada para desfazer.").to_owned();
    }
    let gone = |names: &str| {
        lang.pick(
            format!("Powercrew no longer stands in front of {names}. Open terminals keep working."),
            format!("O powercrew saiu da frente de {names}. Os terminais abertos continuam funcionando."),
        )
    };
    let mut said = match what {
        What::Claude => vec![lang.pick(
            format!("Claude Code ({names}) runs its commands by itself again."),
            format!("O Claude Code ({names}) voltou a rodar os comandos sozinho."),
        )],
        _ => vec![gone(&names)],
    };
    said.extend(done.programs.as_ref().map(|programs| gone(&listed(lang, programs))));
    if done.alone {
        said.push(
            lang.pick(
                "The heavy commands of Claude Code no longer wait for their turn either. `powercrew connect shell` \
                 brings that back, and `powercrew disconnect claude` takes out the rest.",
                "Os comandos pesados do Claude Code também não esperam mais a vez. `powercrew connect shell` faz isso \
                 voltar, e `powercrew disconnect claude` tira o resto.",
            )
            .to_owned(),
        );
    }
    said.join("\n")
}

/// Tells what could not be changed. The exit code.
fn report(lang: Lang, done: &Done) -> i32 {
    for (file, why) in &done.failures {
        text::say(lang.pick(format!("could not change {file}: {why}"), format!("não consegui mudar {file}: {why}")));
    }
    i32::from(!done.failures.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// A person's computer: their home folder, a few programs and an installed Powercrew.
    struct Place {
        _folder: tempfile::TempDir,
        home: Home,
        owner: Owner,
        programs: PathBuf,
    }

    fn program(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\necho \"real ${0##*/}\"\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    impl Place {
        fn new() -> Place {
            let folder = tempfile::tempdir().unwrap();
            let person = fs::canonicalize(folder.path()).unwrap().join("it's me");
            let programs = person.join("tools");
            ["dotnet", "cargo", "claude"].iter().for_each(|name| program(&programs.join(name)));
            let home = Home::at(&person.join(".powercrew"));
            program(&home.bin().join(COMMAND));
            let owner = Owner {
                shell: "zsh".into(),
                zsh: None,
                fish: person.join(".config/fish"),
                claude: person.join(".claude"),
                applications: person.join("Applications"),
                home: person,
            };
            Place { _folder: folder, home, owner, programs }
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.owner.home.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.owner.home.join(name)).unwrap()
        }

        fn connect(&self, what: What) -> Done {
            connect_programs(&self.home, &self.owner, Lang::En, what, &[self.home.shims(), self.programs.clone()])
                .unwrap()
        }

        fn disconnect(&self, what: What) -> Done {
            disconnect_programs(&self.home, &self.owner, what).unwrap()
        }

        fn connect_claude(&self) -> Result<Done> {
            let folders = claude_folders(&self.owner, &[]).unwrap();
            connect_claude(&self.home, &self.owner, Lang::En, &folders, std::slice::from_ref(&self.programs))
        }

        fn disconnect_claude(&self) -> Done {
            disconnect_claude(&self.home, &self.owner, &[]).unwrap()
        }

        /// Every file and link below the person's folder, with its content or target.
        fn everything(&self) -> BTreeMap<PathBuf, Vec<u8>> {
            let mut found = BTreeMap::new();
            let mut folders = vec![self.owner.home.clone()];
            while let Some(folder) = folders.pop() {
                for entry in fs::read_dir(folder).unwrap() {
                    let path = entry.unwrap().path();
                    if let Ok(target) = fs::read_link(&path) {
                        found.insert(path, target.into_os_string().into_encoded_bytes());
                    } else if path.is_dir() {
                        found.insert(path.clone(), Vec::new());
                        folders.push(path);
                    } else {
                        let content = fs::read(&path).unwrap();
                        found.insert(path, content);
                    }
                }
            }
            found
        }

        /// What a shell of this person answers, or `None` when the shell is not installed here.
        fn shell(&self, shell: &str, options: &str, line: &str) -> Option<String> {
            let output = Command::new(shell)
                .args([options, line])
                .env_clear()
                .env("HOME", &self.owner.home)
                .env("PATH", format!("{}:/usr/bin:/bin", self.programs.display()))
                .stdin(Stdio::null())
                .output()
                .ok()?;
            Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        }
    }

    /// What macOS and package managers do to `PATH` in a login shell.
    fn rearranges(place: &Place) -> String {
        format!("export PATH=\"{}:/usr/bin:$PATH\"", place.programs.display())
    }

    #[test]
    fn a_connected_shell_finds_us_first_and_a_disconnected_one_is_as_it_was() {
        let place = Place::new();
        place.write(".zprofile", &format!("# mine\n{}\n", rearranges(&place)));
        place.write(".zshrc", &rearranges(&place));
        place.write(".bash_profile", &format!("{}\n", rearranges(&place)));
        place.write(".bashrc", "");
        place.write(".profile", &format!("{}\n\n\n", rearranges(&place)));
        let before = place.everything();

        assert_eq!(place.connect(What::Shell).names, ["dotnet", "cargo"]);
        let after = place.everything();
        place.connect(What::Shell);
        assert_eq!(place.everything(), after, "twice is the same as once");

        let shim = place.home.shims().join("dotnet").display().to_string();
        for (shell, options) in [
            ("zsh", "-c"),
            ("zsh", "-lc"),
            ("zsh", "-ic"),
            ("zsh", "-lic"),
            ("bash", "-lc"),
            ("bash", "-ic"),
            ("sh", "-lc"),
        ] {
            let Some(found) = place.shell(shell, options, "command -v dotnet") else { continue };
            assert_eq!(found, shim, "{shell} {options}");
            let path = place.shell(shell, options, "echo \"$PATH\"").unwrap();
            assert_eq!(path.matches("/.powercrew/shims").count(), 1, "{path}");
        }

        assert_eq!(place.disconnect(What::Shell).names, ["dotnet", "cargo"]);
        assert_eq!(place.everything(), before);
        assert_eq!(place.disconnect(What::Shell).names, [""; 0]);
        assert_eq!(place.everything(), before);
    }

    #[test]
    fn the_shell_lines_do_no_harm_wherever_they_are_read() {
        let place = Place::new();
        place.connect(What::Shell);
        let file = shell::quote(place.home.shell_env().to_str().unwrap());
        let shims = place.home.shims().display().to_string();
        for shell in ["sh", "bash", "zsh"] {
            let path = |before: &str| {
                let line = format!("set -eu; {before}; . {file}; . {file}; printf '%s|' \"$PATH\"; set");
                place.shell(shell, "-c", &line)
            };
            for (before, expected) in [
                ("PATH=/a:/b", format!("{shims}:/a:/b|")),
                ("PATH=\"/a:$PATH:/b\"; PATH=/a::/b:", format!("{shims}:/a::/b:|")),
                ("PATH=", format!("{shims}|")),
                ("unset PATH", format!("{shims}|")),
            ] {
                let Some(said) = path(before) else { continue };
                assert!(said.starts_with(&expected), "{shell}, {before}: {said}");
                assert!(!said.contains("_powercrew_"), "{shell} keeps our variables");
            }
            let twice = format!("PATH=\"$1:/a:$1:$1:/b:$1\"; . {file}; echo \"$PATH\"");
            let line = format!("set -- {}; {twice}", shell::quote(&shims));
            place.shell(shell, "-c", &line).inspect(|said| assert_eq!(*said, format!("{shims}:/a:/b"), "{shell}"));
        }
        // Somebody removed our folder by hand.
        fs::remove_dir_all(place.home.folder()).unwrap();
        for shell in ["sh", "bash", "zsh"] {
            place.shell(shell, "-lc", "echo $?").inspect(|said| assert_eq!(said, "0", "{shell}"));
        }
    }

    #[test]
    fn what_the_person_wrote_since_stays() {
        let place = Place::new();
        place.write(".zshrc", "one");
        place.connect(What::Shell);
        let edited = format!("zero\n{}two\n", place.read(".zshrc"));
        place.write(".zshrc", &edited);
        place.connect(What::Shell);
        let text = place.read(".zshrc");
        assert!(text.starts_with("zero\none\ntwo\n# >>>") && text.ends_with("<<<\n"), "we stay last: {text}");
        assert_eq!(text.matches(BEGIN).count(), 1);
        place.write(".zshenv", &format!("{}export A=1\n", place.read(".zshenv")));
        place.write(".zshrc", &format!("{text}three\n"));
        place.disconnect(What::Shell);
        assert_eq!(place.read(".zshrc"), "zero\none\ntwo\nthree\n");
        assert_eq!(place.read(".zshenv"), "export A=1\n", "we created it, but it is theirs now");
        assert!(!place.owner.home.join(".zprofile").exists());
    }

    #[test]
    fn a_lone_mark_never_takes_the_lines_of_the_person() {
        let text = format!("{BEGIN}\nmine\n{BEGIN}\nours\n{END}\nmine too\n{END}\n");
        assert_eq!(without_lines(&text), format!("{BEGIN}\nmine\nmine too\n{END}\n"));
        assert_eq!(without_lines("no newline"), "no newline");
    }

    #[test]
    fn fish_gets_a_file_when_it_is_in_use() {
        let mut place = Place::new();
        let file = place.owner.fish.join("conf.d/powercrew.fish");
        assert!(!place.owner.shell_files().contains(&file));
        for shell in ["fish", "zsh"] {
            place.owner.shell = shell.into();
            let before = place.everything();
            place.connect(What::Shell);
            let text = fs::read_to_string(&file).unwrap();
            assert!(text.starts_with(BEGIN) && text.ends_with(&format!("{END}\n")));
            place.disconnect(What::Shell);
            assert_eq!(place.everything(), before, "the folders that we created are gone too");
            fs::create_dir_all(&place.owner.fish).unwrap();
        }
    }

    #[test]
    fn fish_finds_us_first_whatever_it_reads_later() {
        let mut place = Place::new();
        place.owner.shell = "fish".into();
        place.connect(What::Shell);
        let later = format!("set PATH {} $PATH", shell::quote(place.programs.to_str().unwrap()));
        let shims = place.home.shims().display().to_string();
        for (line, expected) in [
            ("command -v dotnet; command -v powercrew", format!("{shims}/dotnet\n{shims}/powercrew")),
            (&format!("{later}; command -v dotnet"), format!("{shims}/dotnet")),
            (&format!("{later}; count (string match -- {} $PATH)", shell::quote(&shims)), "1".into()),
            ("begin; set -lx PATH /x /y; echo $PATH; end", "/x /y".into()),
            ("set -e PATH; echo ok", "ok".into()),
            ("echo \"$POWERCREW_HOME\"", String::new()),
        ] {
            place.shell("fish", "-c", line).inspect(|said| assert_eq!(*said, expected, "{line}"));
        }
    }

    #[test]
    fn a_shell_that_we_do_not_know_is_named() {
        let mut place = Place::new();
        place.owner.shell = "nu".into();
        let said = connected(Lang::En, What::Shell, &place.connect(What::Shell));
        assert!(said.contains("`nu`") && !said.contains("for you and"), "{said}");
        let said = connected(Lang::En, What::Shell, &Place::new().connect(What::Shell));
        assert!(said.contains("for you and for your agents"), "{said}");
    }

    #[test]
    fn a_bash_without_files_of_its_own_gets_one() {
        let place = Place::new();
        let before = place.everything();
        place.connect(What::Shell);
        let shim = place.home.shims().join("dotnet").display().to_string();
        place.shell("bash", "-lc", "command -v dotnet").inspect(|found| assert_eq!(*found, shim));
        place.disconnect(What::Shell);
        assert_eq!(place.everything(), before);

        for name in [".bash_login", ".profile"] {
            place.write(name, "A=1\n");
            place.connect(What::Shell);
            assert!(!place.owner.home.join(".bash_profile").exists(), "bash would read it instead of {name}");
            assert!(place.read(name).contains(BEGIN));
            place.disconnect(What::Shell);
            fs::remove_file(place.owner.home.join(name)).unwrap();
        }
    }

    #[test]
    fn a_file_with_two_names_is_changed_once() {
        for names in [&[".zshenv", ".zprofile"][..], &[".zprofile", ".zshrc", ".bashrc"]] {
            let place = Place::new();
            place.write("dotfiles/z", "a=1");
            for name in names {
                symlink("dotfiles/z", place.owner.home.join(name)).unwrap();
            }
            let before = place.everything();
            place.connect(What::Shell);
            place.connect(What::Shell);
            assert_eq!(place.read("dotfiles/z").matches(BEGIN).count(), 1);
            place.disconnect(What::Shell);
            assert_eq!(place.everything(), before);
        }
    }

    #[test]
    fn a_shell_that_finds_us_first_finds_powercrew_too() {
        let place = Place::new();
        place.connect(What::Agents);
        let line = "powercrew";
        place.shell("bash", "-lc", line).inspect(|said| assert_eq!(said, "real powercrew"));
        place.shell("zsh", "-c", line).inspect(|said| assert_eq!(said, "real powercrew"));
        assert_eq!(place.home.stranger().unwrap(), None);
    }

    #[test]
    fn shell_and_agents_are_connected_apart() {
        let place = Place::new();
        let before = place.everything();
        assert_eq!(place.connect(What::Agents).names, ["claude"]);
        assert!(!place.home.shims().join("dotnet").is_symlink());
        place.connect(What::Shell);
        place.disconnect(What::Agents);
        assert!(!place.home.shims().join("claude").is_symlink() && place.home.shims().join("dotnet").is_symlink());
        assert!(place.read(".zshrc").contains(BEGIN));
        place.disconnect(What::Shell);
        assert_eq!(place.everything(), before);
    }

    #[test]
    fn the_real_programs_are_found_without_us_and_without_following_links() {
        let place = Place::new();
        let managed = place.owner.home.join("versions/9/dotnet");
        program(&managed);
        let (first, second) = (place.owner.home.join("first"), place.owner.home.join("second"));
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(first.join("dotnet"), "not a program").unwrap();
        symlink(place.home.bin().join(COMMAND), first.join("cargo")).unwrap();
        symlink(&managed, second.join("dotnet")).unwrap();
        program(&place.owner.home.join(".cargo/bin/cargo"));
        program(&place.owner.applications.join("Blender.app/Contents/MacOS/Blender"));
        place.connect(What::Shell);
        let search = [place.home.shims(), "relative".into(), first, second.clone()];
        let done = connect_programs(&place.home, &place.owner, Lang::En, What::Shell, &search).unwrap();
        assert_eq!(done.names, ["blender", "dotnet", "cargo"]);
        let programs = load_programs(&place.home);
        assert_eq!(Path::new(&programs["dotnet"]), second.join("dotnet"));
        assert_eq!(Path::new(&programs["cargo"]), place.owner.home.join(".cargo/bin/cargo"));
        assert!(programs["blender"].ends_with("/Contents/MacOS/Blender"));
        assert_eq!(fs::read_link(place.home.shims().join("blender")).unwrap(), place.home.bin().join(COMMAND));

        fs::remove_file(managed).unwrap();
        let found: Vec<(String, bool)> = state_of(&place.home, &place.owner.home)
            .programs
            .into_iter()
            .map(|program| (program.name, program.found))
            .collect();
        assert_eq!(found, [("blender".into(), true), ("cargo".into(), true), ("dotnet".into(), false)]);
    }

    #[test]
    fn nothing_is_touched_without_programs_or_without_an_installation() {
        let place = Place::new();
        let before = place.everything();
        let none = connect_programs(&place.home, &place.owner, Lang::En, What::Shell, &[]).unwrap();
        assert!(none.names.is_empty() && connected(Lang::En, What::Shell, &none).contains("dotnet"));
        let _ = fs::remove_dir(place.home.shims());
        assert_eq!(place.everything(), before);
        fs::remove_file(place.home.bin().join(COMMAND)).unwrap();
        assert!(
            connect_programs(&place.home, &place.owner, Lang::En, What::Shell, std::slice::from_ref(&place.programs))
                .is_err()
        );
        assert!(place.connect_claude().is_err());
    }

    #[test]
    fn zsh_files_may_be_in_another_folder() {
        let mut place = Place::new();
        let other = place.owner.home.join(".config/zsh");
        fs::create_dir_all(&other).unwrap();
        place.owner.zsh = Some(other.clone());
        assert_eq!(place.owner.shell_files()[..3], [".zshenv", ".zprofile", ".zshrc"].map(|name| other.join(name)));
        place.write(".zshenv", &format!("export ZDOTDIR={}\n", shell::quote(other.to_str().unwrap())));
        place.write(".config/zsh/.zprofile", &rearranges(&place));
        let before = place.everything();
        place.connect(What::Shell);
        assert!(!other.join(".zshenv").exists());
        for options in ["-c", "-lc", "-lic"] {
            let shim = place.home.shims().join("cargo").display().to_string();
            place.shell("zsh", options, "command -v cargo").inspect(|found| assert_eq!(*found, shim, "{options}"));
        }
        place.owner.zsh = None;
        place.disconnect(What::Shell);
        assert_eq!(place.everything(), before);
    }

    #[test]
    fn one_file_that_cannot_be_changed_does_not_stop_the_others() {
        let place = Place::new();
        fs::write(place.owner.home.join(".zshrc"), b"# caf\xe9\n").unwrap();
        symlink("/nowhere/zprofile", place.owner.home.join(".zprofile")).unwrap();
        fs::write(place.owner.home.join("dotfile"), "a\n").unwrap();
        symlink("dotfile", place.owner.home.join(".bashrc")).unwrap();
        let before = place.everything();
        let done = place.connect(What::Shell);
        let failed: Vec<&str> = done.failures.iter().map(|(file, _)| file.as_str()).collect();
        assert_eq!(failed, ["~/.zprofile", "~/.zshrc"]);
        assert_eq!(report(Lang::En, &done), 1);
        assert!(place.read(".zshenv").contains(BEGIN) && place.read("dotfile").contains(BEGIN));
        assert!(place.disconnect(What::Shell).failures.is_empty());
        assert_eq!(place.everything(), before);
    }

    const SETTINGS: &str = r#"{
    "model": "x",
    "permissions": {
        "allow": [
            "Bash(git *)"
        ]
    },
    "hooks": {
        "Stop": [],
        "PreToolUse": [
            {
                "matcher": "Edit",
                "hooks": [
                    {
                        "type": "command",
                        "command": "mine"
                    }
                ]
            }
        ]
    },
    "alpha": 1.50
}
"#;

    #[test]
    fn claude_gets_the_hook_and_the_socket_and_loses_only_them() {
        let place = Place::new();
        place.write(".claude/settings.json", SETTINGS);
        let before = place.everything();
        assert_eq!(place.connect_claude().unwrap().names, ["~/.claude"]);
        let text = place.read(".claude/settings.json");
        place.connect_claude().unwrap();
        assert_eq!(place.read(".claude/settings.json"), text, "twice is the same as once");

        let settings: Value = serde_json::from_str(&text).unwrap();
        let group = &settings["hooks"]["PreToolUse"][1];
        assert_eq!((&group["matcher"], &group["hooks"][0]["type"]), (&json!("Bash"), &json!("command")));
        let command = group["hooks"][0]["command"].as_str().unwrap();
        assert_eq!(place.shell("sh", "-c", command).as_deref(), Some("real powercrew"));
        let sockets = &settings["sandbox"]["network"]["allowUnixSockets"];
        assert_eq!(*sockets, json!([place.home.socket().unwrap()]));
        assert!(settings["sandbox"].get("enabled").is_none());
        let keys: Vec<&String> = settings.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["model", "permissions", "hooks", "alpha", "sandbox"]);
        assert!(text.starts_with(&SETTINGS[..100]), "{text}");
        let state = state_of(&place.home, &place.owner.home);
        assert_eq!(state.claude, [ClaudeFolder { folder: "~/.claude".into(), hooked: true }]);

        assert_eq!(place.disconnect_claude().names, ["~/.claude"]);
        assert_eq!(place.everything(), before);
        assert!(place.disconnect_claude().names.is_empty());
        fs::remove_dir_all(place.home.folder()).unwrap();
        assert_eq!(place.shell("sh", "-c", &format!("{command}; echo $?")).as_deref(), Some("0"));
    }

    #[test]
    fn what_changed_in_the_claude_settings_since_stays() {
        let place = Place::new();
        place.write(".claude/settings.json", SETTINGS);
        place.connect_claude().unwrap();
        let mut settings: Value = serde_json::from_str(&place.read(".claude/settings.json")).unwrap();
        settings["model"] = "y".into();
        settings["hooks"]["PreToolUse"][1]["hooks"].as_array_mut().unwrap().push(json!({ "command": "theirs" }));
        place.write(".claude/settings.json", &settings.to_string());
        place.disconnect_claude();
        let mut expected: Value = serde_json::from_str(SETTINGS).unwrap();
        expected["model"] = "y".into();
        let kept = json!({ "matcher": "Bash", "hooks": [{ "command": "theirs" }] });
        expected["hooks"]["PreToolUse"].as_array_mut().unwrap().push(kept);
        assert_eq!(serde_json::from_str::<Value>(&place.read(".claude/settings.json")).unwrap(), expected);
    }

    #[test]
    fn a_claude_settings_file_is_created_and_removed() {
        let place = Place::new();
        fs::create_dir_all(place.owner.home.join(".claude")).unwrap();
        let before = place.everything();
        place.connect_claude().unwrap();
        // Claude Code wrote something and took it back, so the text is no longer ours to the letter.
        place.write(".claude/settings.json", &place.read(".claude/settings.json").replace("  ", " "));
        place.disconnect_claude();
        assert_eq!(place.everything(), before);
    }

    #[test]
    fn settings_that_cannot_be_understood_are_refused_before_anything_changes() {
        let place = Place::new();
        place.write("good/settings.json", "{}");
        let folders = [place.owner.home.join("good"), place.owner.home.join(".claude")];
        let connect = || connect_claude(&place.home, &place.owner, Lang::En, &folders, &[]);
        assert!(connect().unwrap_err().to_string().contains("~/.claude"));
        for wrong in
            ["{ // a comment\n}", "[]", "{\"hooks\": []}", "{\"hooks\": {\"PreToolUse\": {}}}", "{\"sandbox\": true}"]
        {
            place.write(".claude/settings.json", wrong);
            let before = place.everything();
            assert!(connect().unwrap_err().to_string().contains("~/.claude/settings.json"), "{wrong}");
            assert_eq!(place.everything(), before, "{wrong}");
        }
        assert!(place.disconnect_claude().failures.is_empty(), "it is not our file");
    }

    #[test]
    fn claude_brings_the_shell_part_and_every_order_gives_the_files_back() {
        type Step = (fn(&Place), &'static str);
        let steps: [Step; 6] = [
            (|place| drop(place.connect_claude().unwrap()), "+claude"),
            (|place| drop(place.connect(What::Shell)), "+shell"),
            (|place| drop(place.connect(What::Agents)), "+agents"),
            (|place| drop(place.disconnect_claude()), "-claude"),
            (|place| drop(place.disconnect(What::Shell)), "-shell"),
            (|place| drop(place.disconnect(What::Agents)), "-agents"),
        ];
        // Any three steps, and then everything is taken out.
        let orders = (0..6usize.pow(3)).map(|order| [order % 6, order / 6 % 6, order / 36, 3, 4, 5]);
        for order in orders {
            let place = Place::new();
            place.write(".claude/settings.json", SETTINGS);
            place.write(".zshrc", "mine");
            let before = place.everything();
            let (mut shell, mut agents, mut claude, mut brought) = (false, false, false, false);
            for step in order {
                steps[step].0(&place);
                match steps[step].1 {
                    "+claude" => (claude, brought) = (true, brought || !shell),
                    "+shell" => shell = true,
                    "+agents" => agents = true,
                    "-claude" => (claude, brought) = (false, false),
                    "-shell" => (shell, brought) = (false, false),
                    _ => agents = false,
                }
                let order = order.map(|step| steps[step].1);
                let shims = place.home.shims();
                assert_eq!(shims.join("cargo").is_symlink(), shell || brought, "{order:?}");
                assert_eq!(shims.join("claude").is_symlink(), agents, "{order:?}");
                assert_eq!(place.read(".zshrc") != "mine", shell || brought || agents, "{order:?}");
                assert_eq!(place.read(".claude/settings.json") != SETTINGS, claude, "{order:?}");
            }
            assert_eq!(place.everything(), before, "{:?}", order.map(|step| steps[step].1));
        }
    }

    #[test]
    fn what_the_hook_needs_is_said_when_it_comes_and_when_it_goes() {
        let place = Place::new();
        fs::create_dir_all(&place.owner.claude).unwrap();
        let first = connected(Lang::En, What::Claude, &place.connect_claude().unwrap());
        assert!(first.contains("in front of dotnet and cargo, as with `powercrew connect shell`"), "{first}");
        let again = connected(Lang::En, What::Claude, &place.connect_claude().unwrap());
        assert!(!again.contains("connect shell"), "{again}");
        let gone = disconnected(Lang::En, What::Claude, &place.disconnect_claude());
        assert!(gone.contains("(~/.claude)") && gone.contains("in front of dotnet and cargo"), "{gone}");

        place.connect_claude().unwrap();
        let alone = disconnected(Lang::En, What::Shell, &place.disconnect(What::Shell));
        assert!(alone.contains("no longer wait"), "{alone}");
        place.disconnect_claude();
        place.connect(What::Shell);
        assert!(!disconnected(Lang::En, What::Shell, &place.disconnect(What::Shell)).contains("Claude Code"));

        let folders = [place.owner.claude.clone()];
        let none = connect_claude(&place.home, &place.owner, Lang::En, &folders, &[]).unwrap();
        assert!(connected(Lang::En, What::Claude, &none).contains("None of these is installed yet"));
    }

    #[test]
    fn claude_code_may_keep_its_settings_elsewhere() {
        let mut place = Place::new();
        place.write(".claude/settings.json", "{}");
        place.write(".config/claude/settings.json", "{}");
        let before = place.everything();
        place.owner.claude = place.owner.home.join(".config/claude");
        assert_eq!(place.connect_claude().unwrap().names, ["~/.config/claude"]);
        assert_eq!(place.read(".claude/settings.json"), "{}");
        place.owner.claude = place.owner.home.join(".claude");
        assert_eq!(place.disconnect_claude().names, ["~/.config/claude"]);
        assert_eq!(place.everything(), before);
    }

    #[test]
    fn other_claude_folders_are_remembered() {
        let place = Place::new();
        let work = place.owner.home.join(".claude-work");
        fs::create_dir_all(&work).unwrap();
        connect_claude(&place.home, &place.owner, Lang::En, std::slice::from_ref(&work), &[]).unwrap();
        assert_eq!(place.disconnect_claude().names, ["~/.claude-work"]);
        assert!(!work.join("settings.json").exists());
    }

    #[test]
    fn a_claude_file_with_two_names_comes_back_to_the_letter() {
        let folder_link: fn(&Place) = |place| symlink(".claude", place.owner.home.join(".claude-x")).unwrap();
        let file_link: fn(&Place) = |place| {
            fs::create_dir(place.owner.home.join(".claude-x")).unwrap();
            symlink("../.claude/settings.json", place.owner.home.join(".claude-x/settings.json")).unwrap();
        };
        let steps: [(&[&str], &[&str]); 6] = [
            (&[".claude-x"], &[]),
            (&[".claude"], &[".claude-x"]),
            (&[".claude-x", ".claude"], &[]),
            (&[".claude", ".claude-x"], &[".claude-x", ".claude"]),
            (&[".claude-x", ".claude", ".claude-x"], &[".claude"]),
            (&[".claude", ".claude-x"], &[]),
        ];
        for link in [folder_link, file_link] {
            for (names, gone) in steps {
                let place = Place::new();
                place.write(".claude/settings.json", r#"{"model":"x","permissions":{"allow":["Bash(git *)"]}}"#);
                link(&place);
                let before = place.everything();
                let folders = |names: &[&str]| names.iter().map(|name| place.owner.home.join(name)).collect::<Vec<_>>();
                // All at once, and then one by one.
                for some in [names].into_iter().chain(names.chunks(1)) {
                    let search = std::slice::from_ref(&place.programs);
                    connect_claude(&place.home, &place.owner, Lang::En, &folders(some), search).unwrap();
                }
                disconnect_claude(&place.home, &place.owner, &folders(gone)).unwrap();
                assert_eq!(place.everything(), before, "{names:?} {gone:?}");
            }
        }
    }

    #[test]
    fn what_others_keep_in_the_list_of_changes_stays() {
        let place = Place::new();
        fs::write(place.home.changes(), "{\"service\": {\"a\": 1}}").unwrap();
        place.connect(What::Shell);
        place.disconnect(What::Shell);
        let changes: Value = serde_json::from_str(&fs::read_to_string(place.home.changes()).unwrap()).unwrap();
        assert_eq!(changes["service"], json!({ "a": 1 }));
    }

    #[test]
    fn it_can_be_taken_out_even_without_the_list_of_changes() {
        let place = Place::new();
        place.write(".zshrc", "mine\n");
        place.write(".claude/settings.json", SETTINGS);
        for damage in [Some("{ half"), None] {
            place.connect(What::Shell);
            place.connect_claude().unwrap();
            fs::remove_dir_all(backups(&place.home)).unwrap();
            match damage {
                Some(text) => fs::write(place.home.changes(), text).unwrap(),
                None => fs::remove_file(place.home.changes()).unwrap(),
            }
            place.disconnect(What::Shell);
            place.disconnect_claude();
            assert_eq!(place.read(".zshrc"), "mine\n");
            let settings: Value = serde_json::from_str(&place.read(".claude/settings.json")).unwrap();
            assert_eq!(settings, serde_json::from_str::<Value>(SETTINGS).unwrap());
        }
    }

    #[test]
    fn the_state_tells_when_the_hook_is_gone() {
        let place = Place::new();
        let state = || state_of(&place.home, &place.owner.home);
        assert_eq!(state(), Connections { claude: vec![], programs: vec![] });
        place.write(".claude/settings.json", "{}");
        place.connect_claude().unwrap();
        assert_eq!(state().claude, [ClaudeFolder { folder: "~/.claude".into(), hooked: true }]);
        place.write(".claude/settings.json", "{}");
        assert_eq!(state().claude, [ClaudeFolder { folder: "~/.claude".into(), hooked: false }]);
    }

    #[test]
    fn everything_is_said_in_both_languages_without_the_name_of_the_person() {
        let done = Done { names: vec!["~/.claude".into(), "b".into(), "c".into()], ..Done::default() };
        let more = Done {
            names: vec!["a".into()],
            programs: Some(vec!["cargo".into()]),
            uncovered: Some("nu".into()),
            alone: true,
            ..Done::default()
        };
        for what in [What::Shell, What::Agents, What::Claude] {
            for done in [&done, &more, &Done::default()] {
                assert_ne!(connected(Lang::En, what, done), connected(Lang::Pt, what, done));
                assert_ne!(disconnected(Lang::En, what, done), disconnected(Lang::Pt, what, done));
            }
        }
        assert!(connected(Lang::Pt, What::Shell, &done).contains(" ~/.claude, b e c, "));
        assert_eq!(short(Path::new("/home/me"), Path::new("/home/me/.claude")), "~/.claude");
    }
}
