//! Where Powercrew keeps its things: one folder, so that removing it leaves nothing behind.

use std::fmt::Display;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

use anyhow::{Context, Result, bail};
use powercrew_core::classify::{AGENTS, SHIMS};
use powercrew_core::{COMMAND, SERVICE};

use crate::settings;
use crate::text::{Lang, plain};

/// The folder, `~/.powercrew` unless `POWERCREW_HOME` says otherwise.
#[derive(Clone, Debug)]
pub struct Home(PathBuf);

/// macOS refuses socket paths of 104 bytes or more.
const LONGEST_SOCKET: usize = 103;

impl Home {
    pub fn find() -> Result<Home> {
        let said = named_by("POWERCREW_HOME");
        // Whoever starts us may not know about the variable. An installed program knows where it is.
        let around = || env::current_exe().ok().as_deref().and_then(home_of_installed);
        let usual = user_home().map(|user| user.join(".powercrew"));
        let folder = match (said.or_else(around), usual) {
            // It can be a link to another disk, and this is the name that everything else knows it by.
            (Some(folder), Ok(usual)) if is_same(&folder, &usual) => usual,
            (Some(folder), _) => folder,
            (None, usual) => usual?,
        };
        if !folder.is_absolute() {
            bail!(Lang::choose(None).pick(
                "POWERCREW_HOME has to be a whole path, starting with `/`",
                "POWERCREW_HOME precisa ser um caminho completo, que começa com `/`",
            ));
        }
        Ok(Home(folder))
    }

    pub fn at(folder: &Path) -> Home {
        Home(folder.to_owned())
    }

    /// Creates the folder, closed to other users.
    pub fn create(&self) -> Result<()> {
        let failed = || format!("cannot create {}", tilde(self.0.display()));
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.0).with_context(failed)?;
        fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700)).with_context(failed)?;
        Ok(())
    }

    pub fn folder(&self) -> &Path {
        &self.0
    }

    pub fn socket(&self) -> Result<PathBuf> {
        let path = self.0.join("service.sock");
        if path.as_os_str().len() > LONGEST_SOCKET {
            let path = tilde(path.display());
            bail!(settings::language(self).pick(
                format!("the path {path} is too long for a socket; set POWERCREW_HOME to a shorter one"),
                format!("o caminho {path} é longo demais; ponha um mais curto em POWERCREW_HOME"),
            ));
        }
        Ok(path)
    }

    pub fn settings(&self) -> PathBuf {
        self.0.join("config.toml")
    }

    pub fn database(&self) -> PathBuf {
        self.0.join("powercrew.db")
    }

    pub fn log(&self) -> PathBuf {
        self.0.join("service.log")
    }

    /// Held by the service while it runs, so that there is only one.
    pub fn service_lock(&self) -> PathBuf {
        self.0.join("service.lock")
    }

    /// Held by the one heavy job that runs while the service is away.
    pub fn solo_lock(&self) -> PathBuf {
        self.0.join("solo.lock")
    }

    /// Output and results of detached jobs.
    pub fn jobs(&self) -> PathBuf {
        self.0.join("jobs")
    }

    /// The marks that the hook of Claude Code leaves for the commands that may wait. See `patience.rs`.
    pub fn sessions(&self) -> PathBuf {
        self.0.join("sessions")
    }

    /// `powercrew` itself, as a link to the version in use.
    pub fn bin(&self) -> PathBuf {
        self.0.join("bin")
    }

    pub fn versions(&self) -> PathBuf {
        self.0.join("versions")
    }

    /// The folder that goes to the front of `PATH`: links named after real programs, all pointing to `powercrew`.
    pub fn shims(&self) -> PathBuf {
        self.0.join("shims")
    }

    /// The real path of each program behind a shim, one `name = "/path"` per line.
    pub fn programs(&self) -> PathBuf {
        self.0.join("programs.toml")
    }

    /// Read by the owner's shell to put the shims in front of `PATH`.
    pub fn shell_env(&self) -> PathBuf {
        self.0.join("env.sh")
    }

    /// What was changed outside this folder, so that `uninstall` can put it back.
    pub fn changes(&self) -> PathBuf {
        self.0.join("changes.json")
    }

    /// Something in the folder that we did not write, by its place inside of it. `uninstall` removes the folder only
    /// when there is nothing like that.
    pub fn stranger(&self) -> io::Result<Option<PathBuf>> {
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            let name = entry.file_name();
            if !is_written_by_us("", &name.to_string_lossy()) {
                return Ok(Some(name.into()));
            }
            if entry.file_type()?.is_dir() {
                for inner in fs::read_dir(entry.path())? {
                    let inner = inner?.file_name();
                    if !is_written_by_us(&name.to_string_lossy(), &inner.to_string_lossy()) {
                        return Ok(Some(Path::new(&name).join(inner)));
                    }
                }
            }
        }
        Ok(None)
    }
}

/// Whether we write something with this name in this part of the folder, where `""` is the folder itself. Whatever
/// starts to write something new there adds it here, or `uninstall` takes it for something of the owner.
fn is_written_by_us(part: &str, name: &str) -> bool {
    // An interrupted `write_atomically` leaves its copy behind.
    let copied = name.strip_suffix(".tmp").and_then(|name| name.rsplit_once('.'));
    let name = match copied {
        Some((name, process)) if process.parse::<u32>().is_ok() => name,
        _ => name,
    };
    match (part, name) {
        // macOS leaves it wherever somebody looks.
        (_, ".DS_Store") => true,
        ("", "config.toml" | "programs.toml" | "env.sh" | "changes.json" | "solo.lock" | "update.lock") => true,
        ("", "service.sock" | "service.lock" | "service.log") => true,
        ("", "powercrew.db" | "powercrew.db-wal" | "powercrew.db-shm" | "powercrew.db-journal") => true,
        ("", "powercrew.damaged" | "powercrew.damaged-wal" | "powercrew.damaged-shm") => true,
        ("", "bin" | "versions" | "shims" | "jobs" | "sessions" | "backups" | "update") => true,
        ("bin", "powercrew" | ".powercrew.new") => true,
        // Those with a dot are of an installation that was cut short.
        ("versions", name) => name.starts_with(|c: char| c.is_ascii_digit()) || name.starts_with(".new."),
        ("shims", name) => name == COMMAND || SHIMS.contains(&name) || AGENTS.contains(&name),
        ("sessions", name) => name.chars().all(|letter| letter.is_ascii_alphanumeric() || letter == '-'),
        ("jobs", name) => name.starts_with("job-"),
        #[cfg(feature = "crew")]
        ("", "crew.db" | "crew.db-wal" | "crew.db-shm" | "crew" | "accounts" | "push.key") => true,
        #[cfg(feature = "crew")]
        ("crew", "rounds" | "steps" | "files") => true,
        #[cfg(feature = "crew")]
        ("accounts", name) => name.starts_with("claude-") || name.starts_with("codex-"),
        // The digest of a path and the name of the file.
        ("backups", name) => name.get(12..13) == Some("-"),
        // `powercrew update` empties it by itself.
        ("update", _) => true,
        _ => false,
    }
}

/// The folder of a program that is in `versions/<version>/powercrew`.
fn home_of_installed(program: &Path) -> Option<PathBuf> {
    let program = fs::canonicalize(program).ok()?;
    let versions = program.parent()?.parent()?;
    let home = versions.parent()?;
    (versions.file_name()? == "versions" && home.join("bin").is_dir()).then(|| home.to_owned())
}

/// Whether two paths lead to the same place, which one of them may reach through a link.
pub fn is_same(one: &Path, other: &Path) -> bool {
    one == other || fs::canonicalize(one).is_ok_and(|one| fs::canonicalize(other).is_ok_and(|other| one == other))
}

/// The name of a file without its folders, which say who the owner is and what they work on.
pub fn name_of(path: &Path) -> String {
    plain(&path.file_name().unwrap_or_default().to_string_lossy())
}

/// The folder that a variable names.
pub fn named_by(variable: &str) -> Option<PathBuf> {
    env::var_os(variable).filter(|value| !value.is_empty()).map(PathBuf::from)
}

pub fn user_home() -> Result<PathBuf> {
    named_by("HOME").context("HOME is not set")
}

/// The settings folder of Claude Code.
pub fn claude_folder() -> Result<PathBuf> {
    named_by("CLAUDE_CONFIG_DIR").map_or_else(|| Ok(user_home()?.join(".claude")), Ok)
}

/// The text with `~` for the user's folder, whose name is often the name of a person.
pub fn tilde(text: impl Display) -> String {
    let text = text.to_string();
    let Ok(user) = user_home() else { return text };
    // The folder of an installed program comes without links, and the user's folder can be reached through one. The
    // real path goes first, because it may have the other one inside of it.
    let real = fs::canonicalize(&user).unwrap_or_else(|_| user.clone());
    shorten(&shorten(&text, &real), &user)
}

fn shorten(text: &str, user_home: &Path) -> String {
    match user_home.to_str().map(|user| user.trim_end_matches('/')) {
        Some(user) if !user.is_empty() => text.replace(&format!("{user}/"), "~/"),
        _ => text.to_owned(),
    }
}

/// The description of the background service that macOS reads.
pub fn launch_agent() -> Result<PathBuf> {
    Ok(user_home()?.join("Library/LaunchAgents").join(format!("{SERVICE}.plist")))
}

/// Replaces a file in one step: a crash leaves the old content or the new one, never half of it. Keeps the
/// permissions of the old file, and follows a link instead of replacing it.
pub fn write_atomically(path: &Path, content: &str) -> io::Result<()> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mut temporary = path.clone().into_os_string();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let replace = || {
        fs::write(&temporary, content)?;
        if let Ok(old) = fs::metadata(&path) {
            fs::set_permissions(&temporary, old.permissions())?;
        }
        fs::rename(&temporary, &path)
    };
    replace().inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_private() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(&place.path().join("a/b"));
        home.create().unwrap();
        home.create().unwrap();
        assert_eq!(fs::metadata(home.folder()).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn a_long_socket_path_is_refused_with_a_way_out() {
        let error = Home::at(Path::new(&format!("/{}", "x".repeat(120)))).socket().unwrap_err();
        assert!(error.to_string().contains("POWERCREW_HOME"));
    }

    #[test]
    fn a_file_is_replaced_whole_and_through_its_link() {
        let place = tempfile::tempdir().unwrap();
        let (file, link) = (place.path().join("file"), place.path().join("link"));
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        write_atomically(&link, "new").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(place.path()).unwrap().count(), 2, "nothing is left behind");
    }

    #[test]
    fn the_folder_of_the_user_is_not_shown() {
        let user = Path::new("/Users/one");
        assert_eq!(
            shorten("no /Users/one/.powercrew here, /Users/oneself/x", user),
            "no ~/.powercrew here, /Users/oneself/x"
        );
        assert_eq!(shorten("/a/b", Path::new("/")), "/a/b");
    }

    #[test]
    fn an_installed_program_knows_its_folder() {
        let place = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(place.path()).unwrap();
        let program = root.join("versions/1.0.0/powercrew");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(&program, "").unwrap();
        assert_eq!(home_of_installed(&program), None, "any folder may be called that");
        fs::create_dir(root.join("bin")).unwrap();
        std::os::unix::fs::symlink("../versions/1.0.0/powercrew", root.join("bin/powercrew")).unwrap();
        assert_eq!(home_of_installed(&root.join("bin/powercrew")), Some(root));
    }

    #[cfg(feature = "crew")]
    #[test]
    fn what_the_crew_keeps_is_ours_and_what_it_does_not_know_is_not() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(place.path());
        for folder in ["crew/rounds", "crew/steps", "crew/files", "accounts/claude-work", "accounts/codex-work"] {
            fs::create_dir_all(home.folder().join(folder)).unwrap();
        }
        for file in ["crew.db", "crew.db-wal", "crew.db-shm", "push.key"] {
            fs::write(home.folder().join(file), "").unwrap();
        }
        assert_eq!(home.stranger().unwrap(), None);
        fs::write(home.folder().join("crew/notes.txt"), "").unwrap();
        assert!(home.stranger().unwrap().is_some());
    }
}
