//! What happens when `powercrew` is called by the name of another program: it stands in front of it, asks for a turn
//! when the work is heavy, and otherwise steps aside.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, io};

use anyhow::Result;
use powercrew_core::classify::{self, Class};
use powercrew_core::governor::Mode;

use crate::paths::{Home, name_of};
use crate::settings::Settings;
use crate::text::{self, Lang};
use crate::{gate, run};

pub fn main(name: &str, args: Vec<OsString>) -> Result<i32> {
    let Ok(home) = Home::find() else {
        // Nothing of ours may keep a command from running, not even a missing folder.
        let path = env::var_os("PATH").unwrap_or_default();
        return Ok(match in_path(&Home::at(Path::new("")), name, &path) {
            Some(real) => become_program(&real, &args),
            None => not_found(Lang::choose(None), name),
        });
    };
    let settings = Settings::load_or_default(&home);
    let lang = Lang::choose(settings.language);
    let Some(real) = real_program(&home, name) else {
        return Ok(not_found(lang, name));
    };
    if settings.mode == Mode::Off {
        return Ok(become_program(&real, &args));
    }
    let folder = env::current_dir().unwrap_or_default();
    let words: Vec<String> = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match classify::command(&settings.kinds_in(&folder), name, &words) {
        Class::Light { kind: None } => Ok(become_program(&real, &args)),
        Class::Uses { project } => {
            run::tell_open_editor(&home, &folder, project);
            Ok(become_program(&real, &args))
        }
        Class::Light { .. } | Class::Heavy { .. } => {
            run::start(&home, &settings, lang, run::Ask::from_shim(real.into(), args))
        }
        Class::Agent => gate::open(&home, lang, classify::spelled(name, &words), &real, &args),
    }
}

fn not_found(lang: Lang, name: &str) -> i32 {
    text::say(format!("{name}: {}", lang.pick("not found", "não encontrado")));
    127
}

/// The program behind a name.
pub fn real_program(home: &Home, name: &str) -> Option<PathBuf> {
    find(home, name, &env::var_os("PATH").unwrap_or_default())
}

/// The first in `PATH` that is not us, because a project can put its own version of a tool there. What was written down
/// when the shim was made is for programs that were started without the `PATH` of a shell. `Blender` may lead to the shim
/// of `blender`, and the program may have either name.
fn find(home: &Home, name: &str, path: &OsStr) -> Option<PathBuf> {
    let listed = classify::listed(name).unwrap_or(name);
    let noted = || {
        let text = fs::read_to_string(home.programs()).ok()?;
        let mut programs: BTreeMap<String, PathBuf> = toml::from_str(&text).ok()?;
        programs.remove(listed).filter(|path| is_program(path) && !is_us(path))
    };
    in_path(home, name, path).or_else(|| in_path(home, listed, path)).or_else(noted)
}

fn in_path(home: &Home, name: &str, path: &OsStr) -> Option<PathBuf> {
    let shims = home.shims();
    env::split_paths(path)
        .filter(|folder| *folder != shims)
        // An empty entry is the current folder. A name without a slash would be looked for in `PATH`, where we are.
        .map(|folder| if folder.as_os_str().is_empty() { PathBuf::from(".") } else { folder })
        .map(|folder| folder.join(name))
        .find(|path| is_program(path) && !is_us(path))
}

fn is_program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

pub fn is_us(path: &Path) -> bool {
    let real = |path: &Path| fs::canonicalize(path).ok();
    match (real(path), env::current_exe().ok().as_deref().and_then(real)) {
        (Some(one), Some(me)) => one == me,
        _ => false,
    }
}

/// Turns this process into the program. Returns only when that fails, with the exit code a shell would give.
pub fn become_program(program: &Path, args: &[OsString]) -> i32 {
    let error = Command::new(program).args(args).exec();
    text::say(format!("{}: {error}", name_of(program)));
    exit_code(&error)
}

pub fn exit_code(error: &io::Error) -> i32 {
    if error.kind() == io::ErrorKind::NotFound { 127 } else { 126 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_real_program_is_never_ourselves() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(&place.path().join("home"));
        let (first, second) = (place.path().join("first"), place.path().join("second"));
        fs::create_dir_all(home.shims()).unwrap();
        fs::create_dir_all(&first).unwrap();
        let me = env::current_exe().unwrap();
        for folder in [home.shims(), first.clone()] {
            std::os::unix::fs::symlink(&me, folder.join("dotnet")).unwrap();
        }
        program(&second.join("dotnet"));
        let path = env::join_paths([home.shims(), first, second.clone()]).unwrap();
        assert_eq!(in_path(&home, "dotnet", &path), Some(second.join("dotnet")));
        assert_eq!(in_path(&home, "unity", &path), None);
    }

    #[test]
    fn either_spelling_finds_the_program() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(place.path());
        let (tools, noted) = (place.path().join("tools"), place.path().join("Blender.app/Blender"));
        program(&noted);
        fs::write(home.programs(), format!("blender = {noted:?}\n")).unwrap();
        let path = env::join_paths([&tools]).unwrap();
        assert_eq!(find(&home, "Blender", &path), Some(noted));
        program(&tools.join("blender"));
        assert!(find(&home, "BLENDER", &path).is_some_and(|found| found.starts_with(&tools)));
        assert_eq!(find(&home, "Bake", &path), None);
    }

    #[test]
    fn what_path_says_now_wins_over_what_was_written_down() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(place.path());
        let (noted, project) = (place.path().join("global/dotnet"), place.path().join("project/dotnet"));
        program(&noted);
        program(&project);
        fs::write(home.programs(), format!("dotnet = {noted:?}\n")).unwrap();
        let path = env::join_paths([place.path().join("nothing"), place.path().join("project")]).unwrap();
        assert_eq!(find(&home, "dotnet", &path), Some(project.clone()));
        fs::remove_file(&project).unwrap();
        assert_eq!(find(&home, "dotnet", &path), Some(noted.clone()));
        fs::remove_file(&noted).unwrap();
        assert_eq!(find(&home, "dotnet", &path), None);
    }
}
