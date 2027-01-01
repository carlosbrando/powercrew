//! Leaves the computer as it was.

use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use powercrew_core::COMMAND;
use powercrew_core::governor::Mode;
use powercrew_core::proto::{Doing, ToService};

use crate::launchd;
use crate::paths::{self, Home, tilde, user_home};
use crate::text::{self, Lang, plain};
use crate::{What, client, connect, settings};

pub fn uninstall(home: &Home, lang: Lang, yes: bool) -> Result<i32> {
    let uninstaller = Uninstaller {
        home,
        lang,
        user_home: user_home()?,
        service_file: launchd::is_installed().then(paths::launch_agent).transpose()?,
        other_home: launchd::other_home(home)?,
        disconnect: &|what| connect::disconnect(home, lang, what, &[]),
        remove_service: &|| launchd::remove(home),
    };
    let stdin = io::stdin();
    let terminal = stdin.is_terminal();
    uninstaller.run(yes, terminal.then(|| stdin.lock()))
}

struct Uninstaller<'a> {
    home: &'a Home,
    lang: Lang,
    user_home: PathBuf,
    /// The LaunchAgent, when it is installed.
    service_file: Option<PathBuf>,
    /// The folder of the LaunchAgent, when it is not this one.
    other_home: Option<PathBuf>,
    disconnect: &'a dyn Fn(What) -> Result<i32>,
    remove_service: &'a dyn Fn() -> Result<()>,
}

impl Uninstaller<'_> {
    /// `person` is where somebody can answer, if anybody can.
    fn run(&self, yes: bool, person: Option<impl BufRead>) -> Result<i32> {
        let folder = self.home.folder();
        let stays = self.another_stays();
        if !stays {
            self.refuse_another_service()?;
        }
        if folder.exists() {
            self.refuse_what_is_not_ours()?;
        }
        println!("{}", self.plan(stays));
        if !yes && !self.confirm(person)? {
            println!("{}", self.lang.pick("Nothing was removed.", "Nada foi removido."));
            return Ok(1);
        }
        self.turn_off();
        // What is needed to undo the rest, this command included, goes last and only when the rest is undone.
        let undone = (stays || self.disconnect_all()) & self.check(&self.removal(None), (self.remove_service)());
        if !undone || self.still_answers() {
            let folder = tilde(folder.display());
            println!(
                "{}",
                self.lang.pick(
                    format!(
                        "Not everything could be removed. {folder} is still there, because it is needed to \
                         finish. Solve what is above and run `powercrew uninstall` again."
                    ),
                    format!(
                        "Nem tudo pôde ser removido. A pasta {folder} continua lá, porque é necessária para \
                         terminar. Resolva o que está acima e rode `powercrew uninstall` de novo."
                    ),
                )
            );
            return Ok(1);
        }
        let link = self.link();
        let link_gone = !self.is_our_link(&link) || self.check(&self.removal(Some(&link)), fs::remove_file(&link));
        if !(link_gone & self.check(&self.removal(Some(folder)), remove_folder(folder))) {
            return Ok(1);
        }
        println!(
            "{}",
            if stays {
                self.lang.pick(
                    "This installation was removed. The other one is as it was.",
                    "Esta instalação foi removida. A outra continua como estava.",
                )
            } else {
                self.lang.pick(
                    "Powercrew was removed. Open new terminal windows: the ones that are open may still look for it.",
                    "O Powercrew foi removido. Abra janelas novas do terminal: as que estão abertas ainda podem \
                     procurar por ele.",
                )
            }
        );
        Ok(0)
    }

    /// Saying that Powercrew was removed while its service goes on in another folder would be a lie.
    fn refuse_another_service(&self) -> Result<()> {
        let Some(other) = &self.other_home else { return Ok(()) };
        let refused = self.lang.pick("Nothing was removed", "Nada foi removido");
        bail!(launchd::belongs_to_another(self.lang, refused, other, &paths::launch_agent()?))
    }

    /// Whether this folder is only an installation that was refused, because another one is in use. It changed nothing
    /// outside, so it can go without the other one.
    fn another_stays(&self) -> bool {
        let in_use = |other: &PathBuf| other.join("bin").join(COMMAND).exists();
        let connected = self.home.changes().exists() || self.home.shims().exists();
        self.other_home.as_ref().is_some_and(in_use) && self.home.folder().exists() && !connected
    }

    /// `POWERCREW_HOME` can point anywhere, and what is removed does not come back.
    fn refuse_what_is_not_ours(&self) -> Result<()> {
        let shown = tilde(self.home.folder().display());
        if !looks_like_ours(self.home, &self.user_home) {
            bail!(self.lang.pick(
                format!("{shown} does not look like the Powercrew folder. Nothing was removed."),
                format!("{shown} não parece ser a pasta do Powercrew. Nada foi removido."),
            ));
        }
        if let Some(stranger) = self.home.stranger().with_context(|| format!("cannot look into {shown}"))? {
            let stranger = plain(&stranger.to_string_lossy());
            bail!(self.lang.pick(
                format!(
                    "`{stranger}` in {shown} is not from Powercrew, and would be deleted with the folder. Move it \
                     somewhere else and try again. Nothing was removed."
                ),
                format!(
                    "`{stranger}` em {shown} não é do Powercrew e seria apagado junto com a pasta. Leve para outro \
                     lugar e tente de novo. Nada foi removido."
                ),
            ));
        }
        Ok(())
    }

    /// What is about to be removed, line by line.
    fn plan(&self, stays: bool) -> String {
        let lang = self.lang;
        let mut lines = vec![lang.pick("This will be removed:", "Isto vai ser removido:").to_owned()];
        if !stays {
            lines.push(
                lang.pick(
                    "- what `powercrew connect` changed in the shell, in the agents and in Claude Code",
                    "- o que `powercrew connect` mudou no shell, nos agentes e no Claude Code",
                )
                .to_owned(),
            );
        }
        if let Some(file) = &self.service_file {
            let file = tilde(file.display());
            lines.push(
                lang.pick(format!("- the background service, {file}"), format!("- o serviço em segundo plano, {file}")),
            );
        }
        let link = self.link();
        if self.is_our_link(&link) {
            let link = tilde(link.display());
            lines.push(lang.pick(format!("- the link {link}"), format!("- o link {link}")));
        }
        if self.home.folder().exists() {
            let folder = tilde(self.home.folder().display());
            lines.push(lang.pick(
                format!("- the folder {folder}, with the program, the settings, the history and the logs"),
                format!("- a pasta {folder}, com o programa, as configurações, o histórico e os registros"),
            ));
        }
        match self.running_jobs() {
            0 => {}
            1 => lines.push(
                lang.pick(
                    "One job started through powercrew is running. It goes on, and nobody watches it any more.",
                    "Um trabalho iniciado pelo powercrew está rodando. Ele continua, e ninguém mais cuida dele.",
                )
                .to_owned(),
            ),
            jobs => lines.push(lang.pick(
                format!(
                    "{jobs} jobs started through powercrew are running. They go on, and nobody watches them any \
                     more."
                ),
                format!(
                    "{jobs} trabalhos iniciados pelo powercrew estão rodando. Eles continuam, e ninguém mais cuida \
                     deles."
                ),
            )),
        }
        lines.join("\n")
    }

    /// Jobs that waited start as soon as the mode is off, so they count too. Agents are not watched for memory.
    fn running_jobs(&self) -> usize {
        let Ok(picture) = client::look(self.home) else { return 0 };
        let runs = |state| state != Doing::Warm;
        picture.jobs.iter().filter(|job| !job.adopted && !job.agent && runs(job.state)).count()
    }

    fn confirm(&self, person: Option<impl BufRead>) -> Result<bool> {
        let Some(mut person) = person else {
            bail!(self.lang.pick(
                "There is nobody here to confirm it. Run `powercrew uninstall --yes`. Nothing was removed.",
                "Não há ninguém aqui para confirmar. Rode `powercrew uninstall --yes`. Nada foi removido.",
            ));
        };
        print!("{} ", self.lang.pick("Remove it? [y/N]", "Remover? [s/N]"));
        io::stdout().flush()?;
        let mut answer = String::new();
        person.read_line(&mut answer)?;
        Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes" | "s" | "sim"))
    }

    /// Lets every job go on. It is not a reason to stop: a job that hears nothing more goes on by itself.
    fn turn_off(&self) {
        if self.home.folder().exists() {
            let _ = settings::change(self.home, "mode", Mode::Off.name());
        }
        let _ = client::ask(self.home, &ToService::SetMode { mode: Mode::Off }, Duration::from_secs(5));
    }

    fn disconnect_all(&self) -> bool {
        let mut all = true;
        // Claude Code goes first, because its hook needs the shell part.
        for (what, name) in [(What::Claude, "claude"), (What::Shell, "shell"), (What::Agents, "agents")] {
            let result = (self.disconnect)(what).and_then(|code| match code {
                0 => Ok(()),
                code => bail!(self.lang.pick(format!("it ended with {code}"), format!("terminou com {code}"))),
            });
            all &= self.check(&format!("powercrew disconnect {name}"), result);
        }
        all
    }

    /// The name of a step: the removal of a path, or of the service.
    fn removal(&self, path: Option<&Path>) -> String {
        match path.map(|path| tilde(path.display())) {
            Some(path) => self.lang.pick(format!("the removal of {path}"), format!("a remoção de {path}")),
            None => self.lang.pick("the removal of the service", "a remoção do serviço").to_owned(),
        }
    }

    /// Reports a step that failed and goes on.
    fn check<E: Into<anyhow::Error>>(&self, what: &str, result: Result<(), E>) -> bool {
        let Err(error) = result else { return true };
        let failed = self.lang.pick(format!("{what} failed"), format!("{what} falhou"));
        text::say(format!("{failed}: {:#}", error.into()));
        false
    }

    /// A service that somebody started by hand would write into the folder again.
    fn still_answers(&self) -> bool {
        let answers = client::greet(self.home).is_ok();
        if answers {
            text::say(self.lang.pick(
                "A service started by hand (`powercrew service run`) is still running. Stop it where it was started.",
                "Um serviço iniciado à mão (`powercrew service run`) ainda está rodando. Pare ele onde foi iniciado.",
            ));
        }
        answers
    }

    fn link(&self) -> PathBuf {
        self.user_home.join(".local/bin").join(COMMAND)
    }

    /// Whether it is a link that leads into our folder. The program there can be somebody's own build.
    fn is_our_link(&self, link: &Path) -> bool {
        let Ok(target) = fs::read_link(link) else { return false };
        let target = without_dots(&link.parent().unwrap_or(link).join(target));
        // Both the link and our folder can be written with the name of a link to another disk.
        let real = target.parent().and_then(|folder| fs::canonicalize(folder).ok());
        let inside =
            |folder: &Path| target.starts_with(folder) || real.as_ref().is_some_and(|real| real.starts_with(folder));
        inside(self.home.folder()) || fs::canonicalize(self.home.folder()).is_ok_and(|folder| inside(&folder))
    }
}

/// Solves `..` by the text alone, because the end of a broken link cannot be asked to the system.
fn without_dots(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            part => clean.push(part),
        }
    }
    clean
}

fn looks_like_ours(home: &Home, user_home: &Path) -> bool {
    let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    // Neither the user's folder nor anything that holds it, up to `/`.
    let is_too_much = real(user_home).starts_with(real(home.folder()));
    !is_too_much && home.bin().join(COMMAND).symlink_metadata().is_ok()
}

fn remove_folder(folder: &Path) -> Result<()> {
    if folder.symlink_metadata().is_err() {
        return Ok(());
    }
    let real = fs::canonicalize(folder).context("it cannot be read")?;
    fs::remove_dir_all(real)?;
    // The folder itself can be a link to another disk.
    if folder.symlink_metadata().is_ok() {
        fs::remove_file(folder)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::os::unix::fs::symlink;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use powercrew_core::governor::Limits;
    use powercrew_core::kinds::Priority;
    use powercrew_core::pressure::{Color, Reading};
    use powercrew_core::proto::{JobView, Picture, ToClient};

    use super::*;
    use crate::launchd::fake;
    use crate::settings::Settings;

    struct User {
        place: tempfile::TempDir,
        home: Home,
        other_home: Option<PathBuf>,
        done: RefCell<Vec<String>>,
    }

    impl User {
        fn new() -> User {
            let place = tempfile::tempdir().unwrap();
            let home = Home::at(&place.path().join(".powercrew"));
            fs::create_dir_all(home.versions().join("0.1.0")).unwrap();
            fs::create_dir_all(home.bin()).unwrap();
            fs::write(home.versions().join("0.1.0/powercrew"), "").unwrap();
            symlink("../versions/0.1.0/powercrew", home.bin().join(COMMAND)).unwrap();
            fs::create_dir_all(place.path().join(".local/bin")).unwrap();
            User { place, home, other_home: None, done: RefCell::default() }
        }

        fn link(&self) -> PathBuf {
            self.place.path().join(".local/bin/powercrew")
        }

        /// Uninstalls, with the outcome of each thing to disconnect and of the removal of the service.
        fn uninstall(
            &self,
            yes: bool,
            answer: Option<&str>,
            disconnect: &dyn Fn(What) -> Result<i32>,
            remove: &dyn Fn() -> Result<()>,
        ) -> Result<i32> {
            let note = |text: String| self.done.borrow_mut().push(text);
            let uninstaller = Uninstaller {
                home: &self.home,
                lang: Lang::En,
                user_home: self.place.path().to_owned(),
                service_file: Some(self.place.path().join("Library/LaunchAgents/x.plist")),
                other_home: self.other_home.clone(),
                disconnect: &|what| {
                    note(format!("{what:?}"));
                    disconnect(what)
                },
                remove_service: &|| {
                    note("service".to_owned());
                    remove()
                },
            };
            uninstaller.run(yes, answer.map(str::as_bytes))
        }

        fn simply(&self, yes: bool, answer: Option<&str>) -> Result<i32> {
            self.uninstall(yes, answer, &|_| Ok(0), &|| Ok(()))
        }
    }

    #[test]
    fn everything_goes_away() {
        let user = User::new();
        symlink(user.home.bin().join(COMMAND), user.link()).unwrap();
        assert_eq!(user.simply(true, None).unwrap(), 0);
        assert_eq!(*user.done.borrow(), ["Claude", "Shell", "Agents", "service"]);
        assert!(!user.home.folder().exists());
        assert!(user.link().symlink_metadata().is_err());
        assert!(user.place.path().join(".local/bin").exists());
        assert_eq!(user.simply(true, None).unwrap(), 0, "a second time there is nothing to do");
        assert!(!user.home.folder().exists());
    }

    #[test]
    fn nothing_happens_without_a_yes() {
        let user = User::new();
        let error = user.simply(false, None).unwrap_err().to_string();
        assert!(error.contains("--yes"), "{error}");
        for answer in ["", "\n", "n\n", "yesterday\n"] {
            assert_eq!(user.simply(false, Some(answer)).unwrap(), 1, "{answer:?}");
        }
        assert!(user.done.borrow().is_empty() && user.home.bin().exists() && !user.home.settings().exists());
        assert_eq!(user.simply(false, Some("Sim\n")).unwrap(), 0);
        assert!(!user.home.folder().exists());
    }

    #[test]
    fn what_is_needed_to_finish_stays_when_something_fails() {
        let user = User::new();
        symlink(user.home.bin().join(COMMAND), user.link()).unwrap();
        let fails = |what| if what == What::Shell { bail!("no") } else { Ok(i32::from(what == What::Agents)) };
        assert_eq!(user.uninstall(true, None, &fails, &|| Ok(())).unwrap(), 1);
        assert_eq!(*user.done.borrow(), ["Claude", "Shell", "Agents", "service"], "it goes on past failures");
        assert!(user.home.bin().join(COMMAND).exists() && user.link().exists());
        assert_eq!(Settings::load(&user.home).unwrap().mode, Mode::Off, "what is left holds nothing");
        assert_eq!(user.uninstall(true, None, &|_| Ok(0), &|| bail!("no")).unwrap(), 1);
        assert!(user.home.folder().exists());
        assert_eq!(user.simply(true, None).unwrap(), 0);
        assert!(!user.home.folder().exists());
    }

    #[test]
    fn a_command_that_is_not_ours_stays() {
        let user = User::new();
        fs::write(user.link(), "my own build").unwrap();
        assert_eq!(user.simply(true, None).unwrap(), 0);
        assert!(user.link().exists());

        let user = User::new();
        symlink("/src/powercrew/target/release/powercrew", user.link()).unwrap();
        assert_eq!(user.simply(true, None).unwrap(), 0);
        assert!(user.link().symlink_metadata().is_ok());

        let user = User::new();
        symlink("../../.powercrew/bin/missing", user.link()).unwrap();
        assert_eq!(user.simply(true, None).unwrap(), 0);
        assert!(user.link().symlink_metadata().is_err(), "a broken link into our folder is ours");

        let user = User::new();
        let short = user.place.path().join("short");
        symlink(user.home.folder(), &short).unwrap();
        symlink(short.join("bin/powercrew"), user.link()).unwrap();
        assert_eq!(user.simply(true, None).unwrap(), 0);
        assert!(user.link().symlink_metadata().is_err(), "it is ours by another way too");
    }

    #[test]
    fn a_folder_that_is_not_ours_is_never_removed() {
        let user = User::new();
        let place = user.place.path();
        assert!(looks_like_ours(&user.home, place));
        // Even with our files in it.
        fs::create_dir(place.join("bin")).unwrap();
        fs::write(place.join("bin/powercrew"), "").unwrap();
        for folder in [place, place.parent().unwrap(), Path::new("/"), &place.join(".powercrew/..")] {
            assert!(!looks_like_ours(&Home::at(folder), place), "{}", folder.display());
        }
        let documents = place.join("Documents");
        fs::create_dir_all(documents.join("bin")).unwrap();
        // Other programs keep their settings in a file with this name too.
        fs::write(documents.join("config.toml"), "mine").unwrap();
        let mistaken = User { home: Home::at(&documents), ..user };
        let error = mistaken.simply(true, None).unwrap_err().to_string();
        assert!(error.contains("does not look like"), "{error}");
        assert_eq!(fs::read_to_string(documents.join("config.toml")).unwrap(), "mine");
        assert!(mistaken.done.borrow().is_empty());
    }

    #[test]
    fn a_folder_with_something_of_the_owner_in_it_stays() {
        let user = User::new();
        fs::create_dir(user.home.jobs()).unwrap();
        for name in ["letter.txt", "bin/my-script", "jobs/novel\u{1b}[2J", ".hidden", "config.toml.old", "backups"] {
            let file = user.home.folder().join(name);
            // A folder called like one of ours can also be somebody else's.
            let inner = file.join("photos");
            if name == "backups" {
                fs::create_dir_all(&inner).unwrap()
            } else {
                fs::write(&file, "mine").unwrap()
            }
            let error = user.simply(true, None).unwrap_err().to_string();
            assert!(error.contains(&plain(name)) && error.contains("Nothing was removed"), "{error}");
            assert!(!error.contains(char::is_control), "{error}");
            assert!(file.exists() && user.home.bin().join(COMMAND).exists() && user.done.borrow().is_empty());
            if name == "backups" { fs::remove_dir_all(&file).unwrap() } else { fs::remove_file(&file).unwrap() }
        }
        assert_eq!(user.simply(true, None).unwrap(), 0);
    }

    #[test]
    fn nothing_is_removed_while_the_service_belongs_to_another_folder() {
        let mut user = User::new();
        user.other_home = Some("/disk/crew".into());
        for folder in [user.home.folder().to_owned(), user.place.path().join("missing")] {
            user.home = Home::at(&folder);
            let error = user.simply(true, None).unwrap_err().to_string();
            assert!(error.contains("`/disk/crew/bin/powercrew uninstall`"), "{error}");
        }
        assert!(user.done.borrow().is_empty() && user.place.path().join(".powercrew/bin/powercrew").exists());
    }

    #[test]
    fn an_installation_that_was_refused_goes_without_the_one_in_use() {
        let mut user = User::new();
        let other = user.place.path().join("crew");
        fs::create_dir_all(other.join("bin")).unwrap();
        fs::write(other.join("bin").join(COMMAND), "").unwrap();
        user.other_home = Some(other.clone());
        symlink(user.home.bin().join(COMMAND), user.link()).unwrap();
        fs::create_dir(user.home.shims()).unwrap();
        assert!(user.simply(true, None).is_err(), "what was connected leads here");
        fs::remove_dir(user.home.shims()).unwrap();
        assert_eq!(user.simply(true, None).unwrap(), 0);
        assert!(!user.home.folder().exists() && user.link().symlink_metadata().is_err());
        assert!(other.join("bin").join(COMMAND).exists());
        assert_eq!(*user.done.borrow(), ["service"], "what the other one changed stays");
    }

    #[test]
    fn a_folder_kept_on_another_disk_goes_too() {
        let mut user = User::new();
        let link = user.place.path().join("short");
        symlink(user.home.folder(), &link).unwrap();
        let real = user.home.folder().to_owned();
        user.home = Home::at(&link);
        assert_eq!(user.simply(true, None).unwrap(), 0);
        assert!(!real.exists() && link.symlink_metadata().is_err());
    }

    fn job(id: u64, state: Doing, agent: bool, adopted: bool) -> JobView {
        JobView {
            id,
            kind: "unity".into(),
            label: "unity test".into(),
            project: None,
            priority: Priority::Request,
            state,
            state_for: 0,
            name: None,
            adopted,
            agent,
            parent: None,
            waited: 0,
            ran: 0,
            reserve: 0,
            used: 0,
            peak: 0,
            place: None,
            block: None,
            attempt: 0,
        }
    }

    #[test]
    fn running_jobs_are_announced_and_a_service_that_stays_is_noticed() {
        let user = User::new();
        let picture = Picture {
            version: "0.1.0".into(),
            mode: Mode::Queue,
            up: 1,
            reading: Reading::default(),
            color: Color::Green,
            swap_growing: false,
            limits: Limits::for_machine(16 << 30, 500 << 30),
            background: 0,
            committed: 0,
            free: 0,
            on_power: None,
            jobs: vec![
                job(1, Doing::Running, false, false),
                job(2, Doing::Waiting, false, false),
                job(3, Doing::Running, true, false),
                job(4, Doing::Running, false, true),
                job(5, Doing::Warm, false, false),
            ],
            outside: Vec::new(),
        };
        let off = Arc::new(AtomicBool::new(false));
        let was_told = off.clone();
        let _service = fake::Service::new(
            &user.home,
            || true,
            move |question| match question {
                ToService::Look => ToClient::Picture(Box::new(picture.clone())),
                ToService::SetMode { mode: Mode::Off } => {
                    was_told.store(true, Ordering::Relaxed);
                    ToClient::Done
                }
                _ => ToClient::Beat,
            },
        );
        while client::greet(&user.home).is_err() {
            thread::yield_now();
        }
        let uninstaller = Uninstaller {
            home: &user.home,
            lang: Lang::En,
            user_home: user.place.path().to_owned(),
            service_file: None,
            other_home: None,
            disconnect: &|_| Ok(0),
            remove_service: &|| Ok(()),
        };
        let plan = uninstaller.plan(false);
        assert!(plan.contains("2 jobs started through powercrew are running"), "{plan}");
        assert!(!plan.contains("the background service"), "{plan}");
        assert_eq!(user.simply(true, None).unwrap(), 1, "somebody started a service by hand");
        assert!(off.load(Ordering::Relaxed), "every job was let go");
        assert!(user.home.folder().exists());
    }
}
