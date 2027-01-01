//! Gets new versions, and goes back when one does not start.
//!
//! Each version has its own folder and `bin/powercrew` is a link to the one in use, so changing versions is one
//! atomic step. Heavy jobs do not notice: each `powercrew run` is a process of its own.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use powercrew_core::{COMMAND, REPOSITORY};
use sha2::{Digest, Sha256};

use crate::paths::Home;
use crate::text::{self, Lang};
use crate::{client, launchd};

/// The download that suits this computer, when there is one.
const ASSET: Option<&str> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("powercrew-aarch64-apple-darwin.tar.gz")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")) {
    Some("powercrew-x86_64-unknown-linux-gnu.tar.gz")
} else {
    None
};
const SUMS: &str = "SHA256SUMS";
const CURL: &str = "/usr/bin/curl";

/// Seconds that a small answer and the download itself may take.
const SMALL: u32 = 30;
const LARGE: u32 = 600;
/// macOS checks a new program the first time it runs, which can take a while.
const FIRST_RUN: Duration = Duration::from_secs(30);

pub fn update(home: &Home, lang: Lang, check: bool) -> Result<i32> {
    let service = LaunchAgent { home, lang };
    let updater = Updater { home, lang, curl: PathBuf::from(CURL), service: &service };
    if check {
        return updater.check();
    }
    refuse_own_builds(home, lang)?;
    updater.update()
}

pub fn back(home: &Home, lang: Lang) -> Result<i32> {
    refuse_own_builds(home, lang)?;
    let service = LaunchAgent { home, lang };
    Updater { home, lang, curl: PathBuf::from(CURL), service: &service }.back()
}

fn refuse_own_builds(home: &Home, lang: Lang) -> Result<()> {
    let program = std::env::current_exe().and_then(fs::canonicalize)?;
    if !is_one_of_ours(&program, home) {
        bail!(lang.pick(
            "This powercrew was not installed by install.sh, so it does not update itself. Update it the way you \
             built it.",
            "Este powercrew não foi instalado pelo install.sh, então ele não se atualiza sozinho. Atualize do mesmo \
             jeito que você o compilou.",
        ));
    }
    Ok(())
}

fn is_one_of_ours(program: &Path, home: &Home) -> bool {
    fs::canonicalize(home.versions()).is_ok_and(|versions| program.starts_with(versions))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u32, u32, u32);

impl Version {
    /// Reads `0.2.0`. Anything else is not a version we ever published.
    fn read(text: &str) -> Option<Version> {
        let mut parts = text.split('.').map(|part| part.parse().ok());
        let version = Version(parts.next()??, parts.next()??, parts.next()??);
        (version.to_string() == text).then_some(version)
    }

    fn of_this_program() -> Version {
        Version::read(env!("CARGO_PKG_VERSION")).expect("the version in Cargo.toml is three numbers")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// What an update needs from the background service.
trait Service {
    fn is_installed(&self) -> bool;
    /// Starts it again with the version in use and waits until it answers.
    fn restart(&self) -> Result<()>;
    /// The version that answers now.
    fn version(&self) -> Option<String>;
}

struct LaunchAgent<'a> {
    home: &'a Home,
    lang: Lang,
}

impl Service for LaunchAgent<'_> {
    fn is_installed(&self) -> bool {
        launchd::is_installed()
    }

    fn restart(&self) -> Result<()> {
        launchd::restart(self.home, self.lang)
    }

    fn version(&self) -> Option<String> {
        client::greet(self.home).ok().map(|greeting| greeting.version)
    }
}

/// A published version.
struct Release {
    version: Version,
    /// Its name in the addresses, such as `v0.2.0`.
    tag: String,
}

struct Updater<'a> {
    home: &'a Home,
    lang: Lang,
    curl: PathBuf,
    service: &'a dyn Service,
}

impl Updater<'_> {
    fn check(&self) -> Result<i32> {
        let current = self.in_use().unwrap_or_else(Version::of_this_program);
        let latest = self.latest()?.version;
        if latest > current {
            println!(
                "{}",
                self.lang.pick(
                    format!("There is a new version, {latest} (this is {current}). Get it with `powercrew update`."),
                    format!("Há uma versão nova, {latest} (esta é a {current}). Instale com `powercrew update`."),
                )
            );
            return Ok(0);
        }
        self.say_up_to_date(current, latest);
        Ok(self.look_at_service(current))
    }

    fn update(&self) -> Result<i32> {
        let _lock = self.lock()?;
        let current = self.in_use_or_fail()?;
        let latest = self.latest()?;
        let version = latest.version;
        if version <= current {
            self.say_up_to_date(current, version);
            return Ok(self.look_at_service(current));
        }
        println!("{}", self.lang.pick(format!("Downloading {version}…"), format!("Baixando a {version}…")));
        self.fetch_release(&latest).with_context(|| self.lang.pick("Nothing was changed", "Nada foi alterado"))?;
        if !self.switch(current, version)? {
            // It would otherwise pass for the version before the next one.
            let _ = fs::remove_dir_all(self.folder(version));
            return Ok(1);
        }
        self.remove_all_but([current, version]);
        println!(
            "{}",
            self.lang.pick(
                format!("Updated from {current} to {version}. `powercrew update --back` undoes it."),
                format!("Atualizado da {current} para a {version}. `powercrew update --back` desfaz."),
            )
        );
        self.warn_about_old_service(version);
        Ok(0)
    }

    fn back(&self) -> Result<i32> {
        let _lock = self.lock()?;
        let current = self.in_use_or_fail()?;
        let Some(before) = self.before(current) else {
            bail!(self.lang.pick(
                format!("There is no version before {current} on this computer."),
                format!("Não há versão anterior à {current} neste computador."),
            ));
        };
        if !self.switch(current, before)? {
            return Ok(1);
        }
        println!(
            "{}",
            self.lang.pick(
                format!("Back from {current} to {before}. `powercrew update` gets the latest one again."),
                format!("De volta da {current} para a {before}. `powercrew update` instala a mais nova outra vez."),
            )
        );
        self.warn_about_old_service(before);
        Ok(0)
    }

    fn say_up_to_date(&self, current: Version, latest: Version) {
        let text = if current > latest {
            self.lang.pick(
                format!("This is {current}, newer than the latest published version, {latest}. Nothing to do."),
                format!("Esta é a {current}, mais nova que a última publicada, {latest}. Nada a fazer."),
            )
        } else {
            self.lang.pick(
                format!("This is the latest version, {current}."),
                format!("Esta é a versão mais nova, {current}."),
            )
        };
        println!("{text}");
    }

    /// A service that does not start can be the reason for asking, and then there is nothing newer to repair it.
    /// Returns the exit code.
    fn look_at_service(&self, current: Version) -> i32 {
        if !self.service.is_installed() || self.service.version().is_some() {
            return 0;
        }
        println!("{}", self.no_answer(self.before(current)));
        1
    }

    fn no_answer(&self, before: Option<Version>) -> String {
        match before {
            Some(before) => self.lang.pick(
                format!(
                    "But its service does not answer. Try `powercrew service start`. If that does not help, \
                     `powercrew update --back` returns to {before}."
                ),
                format!(
                    "Mas o serviço dela não responde. Tente `powercrew service start`. Se não adiantar, \
                     `powercrew update --back` volta para a {before}."
                ),
            ),
            None => self
                .lang
                .pick(
                    "But its service does not answer. Try `powercrew service start`.",
                    "Mas o serviço dela não responde. Tente `powercrew service start`.",
                )
                .to_owned(),
        }
    }

    /// Without the LaunchAgent, somebody else keeps the service running and has to start it again.
    fn warn_about_old_service(&self, version: Version) {
        if let Some(running) = self.service.version().filter(|running| *running != version.to_string()) {
            println!(
                "{}",
                self.lang.pick(
                    format!("The service that is running is still {running}. Start it again where you started it."),
                    format!("O serviço que está rodando ainda é o da {running}. Reinicie ele onde você o iniciou."),
                )
            );
        }
    }

    /// Two updates at the same time would delete each other's files.
    fn lock(&self) -> Result<Lock> {
        let path = self.home.folder().join("update.lock");
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        if file.try_lock().is_err() {
            bail!(self.lang.pick("Another update is running.", "Outra atualização está em andamento."));
        }
        Ok(Lock(file))
    }

    fn folder(&self, version: Version) -> PathBuf {
        self.home.versions().join(version.to_string())
    }

    /// The version `bin/powercrew` points to.
    fn in_use(&self) -> Option<Version> {
        let program = fs::canonicalize(self.home.bin().join(COMMAND)).ok()?;
        Version::read(program.parent()?.file_name()?.to_str()?)
    }

    fn in_use_or_fail(&self) -> Result<Version> {
        self.in_use().with_context(|| {
            self.lang.pick(
                "The installation is damaged: `bin/powercrew` does not point to any version. Run install.sh again.",
                "A instalação está danificada: `bin/powercrew` não aponta para nenhuma versão. Rode o install.sh de \
                 novo.",
            )
        })
    }

    /// The versions on this computer.
    fn versions(&self) -> Vec<Version> {
        let entries = fs::read_dir(self.home.versions()).into_iter().flatten().flatten();
        let versions = entries.filter_map(|entry| Version::read(entry.file_name().to_str()?));
        versions.filter(|version| self.folder(*version).join(COMMAND).is_file()).collect()
    }

    /// The latest one on this computer that is older than this.
    fn before(&self, current: Version) -> Option<Version> {
        self.versions().into_iter().filter(|version| *version < current).max()
    }

    fn remove_all_but(&self, keep: [Version; 2]) {
        for version in self.versions().into_iter().filter(|version| !keep.contains(version)) {
            if fs::remove_dir_all(self.folder(version)).is_err() {
                text::say(self.lang.pick(
                    format!("could not remove the old version {version}"),
                    format!("não foi possível apagar a versão antiga {version}"),
                ));
            }
        }
    }

    /// Runs `curl` and returns what it prints. It ignores the owner's `~/.curlrc`, which could turn off checks or
    /// add headers.
    fn curl(&self, limit: u32, options: &[&OsStr], address: &str) -> Result<String> {
        let output = Command::new(&self.curl)
            .args(["--disable", "--fail", "--silent", "--show-error", "--location"])
            .args(["--proto", "=https", "--tlsv1.2", "--max-time", &limit.to_string()])
            .args(options)
            .arg(address)
            .stdin(Stdio::null())
            .output()
            .with_context(|| self.lang.pick("cannot run `curl`", "não foi possível rodar o `curl`"))?;
        if !output.status.success() {
            let error = String::from_utf8_lossy(&output.stderr);
            let error = error.trim();
            bail!(self.lang.pick(
                format!("Could not download from GitHub ({error}). Check the connection and try again."),
                format!("Não foi possível baixar do GitHub ({error}). Confira a conexão e tente de novo."),
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Asks which version is the latest by following the link that GitHub keeps to it. The other way of asking has
    /// a limit per hour that is shared by everybody behind the same address.
    fn latest(&self) -> Result<Release> {
        let options = ["--head", "--output", "/dev/null", "--write-out", "%{url_effective}"].map(OsStr::new);
        let page = self.curl(SMALL, &options, &format!("https://github.com/{REPOSITORY}/releases/latest"))?;
        let tag = page.trim().rsplit_once("/releases/tag/").map(|(_, tag)| tag.to_owned());
        let release = tag.and_then(|tag| {
            let version = Version::read(tag.strip_prefix('v').unwrap_or(&tag))?;
            Some(Release { version, tag })
        });
        release.with_context(|| {
            self.lang.pick("There is no published version yet.", "Ainda não há nenhuma versão publicada.")
        })
    }

    /// Downloads a version, checks it and puts it next to the others. It is not in use yet.
    fn fetch_release(&self, release: &Release) -> Result<()> {
        let asset = ASSET.with_context(|| {
            self.lang.pick(
                "There is no ready-made version for this kind of computer.",
                "Não há uma versão pronta para este tipo de computador.",
            )
        })?;
        let address = format!("https://github.com/{REPOSITORY}/releases/download/{}", release.tag);
        let sums = self.curl(SMALL, &[], &format!("{address}/{SUMS}"))?;
        let workshop = Workshop::open(self.home.folder().join("update"))?;
        let archive = workshop.0.join(asset);
        self.curl(LARGE, &["--output".as_ref(), archive.as_os_str()], &format!("{address}/{asset}"))?;
        if expected_sum(&sums, asset) != Some(sum(&fs::read(&archive)?)) {
            bail!(
                self.lang
                    .pick("The download arrived damaged. Try again.", "O download chegou danificado. Tente de novo.",)
            );
        }
        let unpacked = workshop.0.join("unpacked");
        fs::create_dir(&unpacked)?;
        let program = self.unpack(&archive, &unpacked)?;
        let said = launchd::said_within(Command::new(program).arg("--version"), FIRST_RUN);
        if !said.is_ok_and(|said| said.trim() == format!("{COMMAND} {}", release.version)) {
            bail!(self.lang.pick(
                format!("The new version, {}, does not start on this computer.", release.version),
                format!("A versão nova, {}, não abre neste computador.", release.version),
            ));
        }
        let folder = self.folder(release.version);
        if folder.exists() {
            fs::remove_dir_all(&folder)?;
        }
        fs::rename(&unpacked, &folder)?;
        Ok(())
    }

    /// Takes the program out of the archive, and nothing else.
    fn unpack(&self, archive: &Path, folder: &Path) -> Result<PathBuf> {
        let output = Command::new("/usr/bin/tar")
            .arg("-xzf")
            .arg(archive)
            .arg("-C")
            .arg(folder)
            .args(["--no-same-owner", COMMAND])
            .stdin(Stdio::null())
            .output()?;
        let program = folder.join(COMMAND);
        let is_file = program.symlink_metadata().is_ok_and(|entry| entry.is_file());
        if !output.status.success() || !is_file {
            bail!(self.lang.pick(
                "The download does not hold what was expected.",
                "O download não contém o que era esperado.",
            ));
        }
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        Ok(program)
    }

    /// Puts a version in use. When the service does not come back with it, returns to the one before and answers
    /// `false`.
    fn switch(&self, from: Version, to: Version) -> Result<bool> {
        let _deaf = Deaf::new();
        self.put_in_use(to)?;
        let Err(error) = self.start_service(to) else { return Ok(true) };
        // Everything is repaired before anything is said, because maybe nobody is listening any more.
        let returned = self.put_in_use(from);
        let recovered = self.start_service(from);
        text::say(format!("{error:#}"));
        returned?;
        text::say(self.lang.pick(
            format!("The service did not start with {to}, so {from} is in use again."),
            format!("O serviço não iniciou com a {to}, então a {from} voltou a ser usada."),
        ));
        if let Err(error) = recovered {
            text::say(self.lang.pick(
                format!("The service of {from} did not come back either: {error:#}"),
                format!("O serviço da {from} também não voltou: {error:#}"),
            ));
        }
        Ok(false)
    }

    fn put_in_use(&self, version: Version) -> Result<()> {
        let link = self.home.bin().join(COMMAND);
        let new = self.home.bin().join(format!(".{COMMAND}.new"));
        let _ = fs::remove_file(&new);
        // A relative link still works when the folder is moved.
        symlink(format!("../versions/{version}/{COMMAND}"), &new)?;
        fs::rename(&new, &link)?;
        Ok(())
    }

    fn start_service(&self, version: Version) -> Result<()> {
        if !self.service.is_installed() {
            return Ok(());
        }
        self.service.restart()?;
        match self.service.version() {
            Some(running) if running == version.to_string() => Ok(()),
            other => {
                let running = other.unwrap_or_else(|| "?".to_owned());
                bail!(self.lang.pick(
                    format!("The service answers as version {running} instead of {version}."),
                    format!("O serviço responde como versão {running} em vez da {version}."),
                ))
            }
        }
    }
}

/// While it lives, neither Ctrl-C nor a terminal that closes ends this process. They would leave a version in use that
/// does not start, with nobody to go back.
struct Deaf([(libc::c_int, libc::sighandler_t); 3]);

impl Deaf {
    fn new() -> Deaf {
        Deaf([libc::SIGHUP, libc::SIGINT, libc::SIGTERM].map(|signal| {
            // SAFETY: it only changes what this process does with the signal, and SIG_IGN runs no code of ours.
            (signal, unsafe { libc::signal(signal, libc::SIG_IGN) })
        }))
    }
}

impl Drop for Deaf {
    fn drop(&mut self) {
        for (signal, before) in self.0 {
            // SAFETY: `before` is what `signal` said that was there.
            unsafe { libc::signal(signal, before) };
        }
    }
}

struct Lock(File);

impl Drop for Lock {
    /// Closing the file is not enough: a program that is just being started can still hold a copy of it.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// A folder for the download, closed to other users, that goes away by itself.
struct Workshop(PathBuf);

impl Workshop {
    fn open(folder: PathBuf) -> io::Result<Workshop> {
        // What an interrupted update left behind.
        if folder.exists() {
            fs::remove_dir_all(&folder)?;
        }
        DirBuilder::new().mode(0o700).create(&folder)?;
        Ok(Workshop(folder))
    }
}

impl Drop for Workshop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sum(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The sum of a file in a list written by `shasum -a 256`: the sum, a space, a space or a star, and the name.
fn expected_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (sum, file) = line.split_once(' ')?;
        let file = file.strip_prefix([' ', '*'])?;
        (file == name && sum.len() == 64).then(|| sum.to_ascii_lowercase())
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::env;

    use super::*;
    use crate::launchd::fake;

    /// A `curl` that serves the files next to it: `latest` holds the address GitHub leads to, `files/<tag>/` the
    /// downloads, and `offline` cuts the network.
    const CURL: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/calls"
if [ -f "$here/offline" ]; then echo "curl: (6) Could not resolve host: github.com" >&2; exit 6; fi
while [ $# -gt 0 ]; do
    case "$1" in
    --output) output=$2; shift ;;
    --proto | --max-time | --write-out) shift ;;
    --*) ;;
    *) address=$1 ;;
    esac
    shift
done
case "$address" in
https://github.com/*/releases/latest) cat "$here/latest" ;;
https://github.com/*/releases/download/*)
    file="$here/files/${address#*/releases/download/}"
    if [ ! -f "$file" ]; then echo "curl: (22) The requested URL returned error: 404" >&2; exit 22; fi
    if [ -n "$output" ]; then cp "$file" "$output"; else cat "$file"; fi
    ;;
*) exit 3 ;;
esac
"#;

    /// A service that runs whatever `bin/powercrew` points to when it is started again.
    struct FakeService {
        link: PathBuf,
        installed: bool,
        /// The versions that do not start.
        broken: Vec<&'static str>,
        running: RefCell<Option<String>>,
        restarts: RefCell<Vec<String>>,
        /// The person closes the terminal and insists while it starts.
        interrupted: bool,
    }

    const INTERRUPTIONS: [libc::c_int; 3] = [libc::SIGHUP, libc::SIGINT, libc::SIGTERM];

    impl Service for FakeService {
        fn is_installed(&self) -> bool {
            self.installed
        }

        fn restart(&self) -> Result<()> {
            let program = fs::canonicalize(&self.link)?;
            let version = program.parent().unwrap().file_name().unwrap().to_str().unwrap().to_owned();
            self.restarts.borrow_mut().push(version.clone());
            for signal in INTERRUPTIONS.into_iter().filter(|_| self.interrupted) {
                // SAFETY: it sends a signal to this thread, which is of a process that runs only this test.
                unsafe { libc::raise(signal) };
            }
            let starts = !self.broken.contains(&version.as_str());
            *self.running.borrow_mut() = starts.then_some(version);
            if starts { Ok(()) } else { bail!("it did not answer") }
        }

        fn version(&self) -> Option<String> {
            self.running.borrow().clone()
        }
    }

    struct Computer {
        place: tempfile::TempDir,
        home: Home,
        service: FakeService,
    }

    impl Computer {
        /// With these versions on it. The last one is in use and its service runs.
        fn with(versions: &[&str]) -> Computer {
            let place = tempfile::tempdir().unwrap();
            let home = Home::at(&place.path().join("home"));
            fs::create_dir_all(home.bin()).unwrap();
            for version in versions {
                let folder = home.versions().join(version);
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join(COMMAND), "").unwrap();
            }
            let current = *versions.last().unwrap();
            let link = home.bin().join(COMMAND);
            symlink(home.versions().join(current).join(COMMAND), &link).unwrap();
            fake::program(&place.path().join("curl"), CURL);
            let service = FakeService {
                link,
                installed: true,
                broken: Vec::new(),
                running: RefCell::new(Some(current.to_owned())),
                restarts: RefCell::default(),
                interrupted: false,
            };
            Computer { place, home, service }
        }

        fn updater(&self) -> Updater<'_> {
            let curl = self.place.path().join("curl");
            Updater { home: &self.home, lang: Lang::En, curl, service: &self.service }
        }

        fn publish(&self, version: &str, program: &str) {
            let source = self.place.path().join("source");
            fs::create_dir_all(&source).unwrap();
            fs::write(source.join(COMMAND), program).unwrap();
            self.publish_folder(version, &source, COMMAND);
        }

        /// Publishes one entry of a folder as if it were the program.
        fn publish_folder(&self, version: &str, source: &Path, entry: &str) {
            let tag = format!("v{version}");
            let archive = self.published(&tag);
            fs::create_dir_all(archive.parent().unwrap()).unwrap();
            let tar = Command::new("/usr/bin/tar").arg("-czf").arg(&archive).arg("-C").arg(source).arg(entry).status();
            assert!(tar.unwrap().success());
            let other = format!("{}  another-file.tar.gz\n", "0".repeat(64));
            let sums = format!("{other}{}  {}\n", sum(&fs::read(&archive).unwrap()), ASSET.unwrap());
            fs::write(archive.with_file_name(SUMS), sums).unwrap();
            self.point_latest_to(&format!("https://github.com/{REPOSITORY}/releases/tag/{tag}"));
        }

        fn published(&self, tag: &str) -> PathBuf {
            self.place.path().join("files").join(tag).join(ASSET.unwrap())
        }

        fn point_latest_to(&self, address: &str) {
            fs::write(self.place.path().join("latest"), address).unwrap();
        }

        fn calls(&self) -> Vec<String> {
            let calls = fs::read_to_string(self.place.path().join("calls")).unwrap_or_default();
            calls.lines().map(str::to_owned).collect()
        }

        fn in_use(&self) -> String {
            self.updater().in_use().unwrap().to_string()
        }

        fn versions(&self) -> Vec<String> {
            let mut versions = self.updater().versions();
            versions.sort();
            versions.iter().map(Version::to_string).collect()
        }

        fn assert_untouched(&self, version: &str, all: &[&str]) {
            assert_eq!(
                (self.in_use().as_str(), self.versions()),
                (version, all.iter().map(|v| v.to_string()).collect())
            );
            assert!(self.service.restarts.borrow().is_empty());
            assert!(!self.home.folder().join("update").exists(), "the download was left behind");
        }
    }

    fn program(version: &str) -> String {
        format!("#!/bin/sh\necho {COMMAND} {version}\n")
    }

    #[test]
    fn a_new_version_takes_over_and_the_one_before_stays() {
        let computer = Computer::with(&["0.0.8", "0.0.9", "0.1.0"]);
        computer.publish("0.2.0", &program("0.2.0"));
        assert_eq!(computer.updater().update().unwrap(), 0);
        assert_eq!((computer.in_use(), computer.versions()), ("0.2.0".into(), vec!["0.1.0".into(), "0.2.0".into()]));
        assert_eq!(computer.service.version().as_deref(), Some("0.2.0"));
        let installed = computer.home.versions().join("0.2.0").join(COMMAND);
        assert_eq!(fs::metadata(installed).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::read_dir(computer.home.bin()).unwrap().count(), 1);
        assert!(!computer.home.folder().join("update").exists());
        let calls = computer.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        for call in calls {
            assert!(call.starts_with("--disable --fail"), "{call}");
            assert!(call.contains("--proto =https --tlsv1.2 --max-time"), "{call}");
        }
    }

    #[test]
    fn nothing_happens_when_there_is_nothing_newer() {
        let computer = Computer::with(&["0.9.0", "0.10.0"]);
        for published in ["0.10.0", "0.9.9"] {
            computer.publish(published, &program(published));
            assert_eq!(computer.updater().update().unwrap(), 0);
            assert_eq!(computer.updater().check().unwrap(), 0);
        }
        assert!(computer.calls().iter().all(|call| call.ends_with("/releases/latest")));
        computer.assert_untouched("0.10.0", &["0.9.0", "0.10.0"]);
    }

    #[test]
    fn asking_does_not_install() {
        let computer = Computer::with(&["0.1.0"]);
        computer.publish("0.2.0", &program("0.2.0"));
        assert_eq!(computer.updater().check().unwrap(), 0);
        computer.assert_untouched("0.1.0", &["0.1.0"]);
    }

    /// The update stops before it changes anything, and the reason says this.
    fn assert_refused(computer: &Computer, reason: &str) {
        let error = format!("{:#}", computer.updater().update().unwrap_err());
        assert!(error.contains(reason), "{error}");
        computer.assert_untouched("0.1.0", &["0.1.0"]);
    }

    #[test]
    fn a_download_that_is_not_what_was_published_is_never_opened() {
        let computer = Computer::with(&["0.1.0"]);
        let ran = computer.place.path().join("ran");
        computer.publish("0.2.0", &format!("#!/bin/sh\ntouch {}\n", ran.display()));
        let archive = computer.published("v0.2.0");
        let sums = archive.with_file_name(SUMS);
        let (good_archive, good_sums) = (fs::read(&archive).unwrap(), fs::read_to_string(&sums).unwrap());

        fs::write(&archive, &good_archive[..good_archive.len() / 2]).unwrap();
        assert_refused(&computer, "damaged");
        fs::write(&archive, "").unwrap();
        assert_refused(&computer, "damaged");
        fs::write(&archive, &good_archive).unwrap();
        fs::write(&sums, format!("{}  {}\n", "a".repeat(64), ASSET.unwrap())).unwrap();
        assert_refused(&computer, "damaged");
        fs::write(&sums, good_sums.replace(ASSET.unwrap(), "something-else.tar.gz")).unwrap();
        assert_refused(&computer, "damaged");
        fs::remove_file(&sums).unwrap();
        assert_refused(&computer, "404");
        assert!(!ran.exists(), "it was run");
    }

    #[test]
    fn an_archive_without_the_program_is_refused() {
        let computer = Computer::with(&["0.1.0"]);
        let source = computer.place.path().join("odd");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("other"), "").unwrap();
        computer.publish_folder("0.2.0", &source, "other");
        assert_refused(&computer, "what was expected");
        symlink("/bin/sh", source.join(COMMAND)).unwrap();
        computer.publish_folder("0.2.0", &source, COMMAND);
        assert_refused(&computer, "what was expected");
    }

    #[test]
    fn a_program_that_does_not_start_is_refused() {
        let computer = Computer::with(&["0.1.0"]);
        for text in ["#!/bin/sh\nexit 1\n", &program("0.3.0"), "not a program"] {
            computer.publish("0.2.0", text);
            assert_refused(&computer, "does not start");
        }
    }

    #[test]
    fn without_network_or_releases_it_says_so() {
        let computer = Computer::with(&["0.1.0"]);
        for address in ["https://github.com/x/y/releases", "https://github.com/x/y/releases/tag/nightly", ""] {
            computer.point_latest_to(address);
            assert_refused(&computer, "no published version");
        }
        fs::write(computer.place.path().join("offline"), "").unwrap();
        assert_refused(&computer, "Could not resolve host");
        assert!(computer.updater().check().is_err());
    }

    #[test]
    fn it_goes_back_when_the_service_does_not_start() {
        let mut computer = Computer::with(&["0.0.9", "0.1.0"]);
        computer.service.broken = vec!["0.2.0"];
        computer.publish("0.2.0", &program("0.2.0"));
        assert_eq!(computer.updater().update().unwrap(), 1);
        assert_eq!((computer.in_use(), computer.versions()), ("0.1.0".into(), vec!["0.0.9".into(), "0.1.0".into()]));
        assert_eq!(*computer.service.restarts.borrow(), ["0.2.0", "0.1.0"]);
        assert_eq!(computer.service.version().as_deref(), Some("0.1.0"));
    }

    #[test]
    fn a_terminal_that_closes_does_not_leave_a_broken_version_in_use() {
        const ALONE: &str = "POWERCREW_TEST_ALONE";
        if env::var_os(ALONE).is_none() {
            // Signals are for the whole process, where the other tests run too.
            let name = "update::tests::a_terminal_that_closes_does_not_leave_a_broken_version_in_use";
            let mut test = Command::new(env::current_exe().unwrap())
                .args(["--exact", name, "--nocapture"])
                .env(ALONE, "1")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            drop(test.stderr.take());
            assert!(test.wait().unwrap().success());
            return;
        }
        let mut computer = Computer::with(&["0.1.0"]);
        computer.service.interrupted = true;
        computer.service.broken = vec!["0.2.0"];
        computer.publish("0.2.0", &program("0.2.0"));
        assert_eq!(computer.updater().update().unwrap(), 1);
        assert_eq!((computer.in_use(), computer.service.version()), ("0.1.0".into(), Some("0.1.0".into())));
        for signal in INTERRUPTIONS {
            // SAFETY: it says what was there and leaves what is there from the start.
            assert_eq!(unsafe { libc::signal(signal, libc::SIG_DFL) }, libc::SIG_DFL, "Ctrl-C works again");
        }
    }

    #[test]
    fn the_latest_version_with_a_service_that_does_not_answer_has_a_way_out() {
        let mut computer = Computer::with(&["0.0.9", "0.1.0", "0.2.0"]);
        computer.publish("0.2.0", &program("0.2.0"));
        *computer.service.running.borrow_mut() = None;
        assert_eq!((computer.updater().update().unwrap(), computer.updater().check().unwrap()), (1, 1));
        computer.assert_untouched("0.2.0", &["0.0.9", "0.1.0", "0.2.0"]);
        let updater = computer.updater();
        let said = updater.no_answer(updater.before(Version(0, 2, 0)));
        assert!(said.contains("`powercrew update --back` returns to 0.1.0"), "{said}");
        assert_eq!(updater.back().unwrap(), 0);
        assert_eq!((computer.in_use(), computer.service.version()), ("0.1.0".into(), Some("0.1.0".into())));
        assert!(!updater.no_answer(updater.before(Version(0, 0, 9))).contains("--back"));

        computer.service.installed = false;
        *computer.service.running.borrow_mut() = None;
        computer.publish("0.1.0", &program("0.1.0"));
        assert_eq!(computer.updater().update().unwrap(), 0, "nobody expects an answer");
    }

    #[test]
    fn without_the_background_service_only_the_link_changes() {
        let mut computer = Computer::with(&["0.1.0"]);
        computer.service.installed = false;
        computer.publish("0.2.0", &program("0.2.0"));
        assert_eq!(computer.updater().update().unwrap(), 0);
        assert_eq!(computer.in_use(), "0.2.0");
        assert!(computer.service.restarts.borrow().is_empty());
    }

    #[test]
    fn the_version_before_can_be_used_again() {
        let mut computer = Computer::with(&["0.1.0"]);
        computer.publish("0.2.0", &program("0.2.0"));
        computer.updater().update().unwrap();
        assert_eq!(computer.updater().back().unwrap(), 0);
        assert_eq!((computer.in_use(), computer.service.version()), ("0.1.0".into(), Some("0.1.0".into())));
        let error = computer.updater().back().unwrap_err().to_string();
        assert!(error.contains("no version before 0.1.0"), "{error}");
        assert_eq!(computer.updater().update().unwrap(), 0, "and the new one again");
        computer.service.broken = vec!["0.1.0"];
        assert_eq!(computer.updater().back().unwrap(), 1);
        assert_eq!((computer.in_use(), computer.service.version()), ("0.2.0".into(), Some("0.2.0".into())));
        assert_eq!(computer.versions(), ["0.1.0", "0.2.0"]);
    }

    #[test]
    fn two_updates_do_not_mix() {
        let computer = Computer::with(&["0.1.0"]);
        computer.publish("0.2.0", &program("0.2.0"));
        let updater = computer.updater();
        let lock = updater.lock().unwrap();
        assert!(updater.update().unwrap_err().to_string().contains("Another update"));
        drop(lock);
        assert_eq!(updater.update().unwrap(), 0);
    }

    #[test]
    fn only_an_installed_program_updates_itself() {
        let computer = Computer::with(&["0.1.0"]);
        let installed = fs::canonicalize(computer.home.versions().join("0.1.0").join(COMMAND)).unwrap();
        assert!(is_one_of_ours(&installed, &computer.home));
        assert!(!is_one_of_ours(Path::new("/src/target/debug/powercrew"), &computer.home));
        assert!(!is_one_of_ours(&installed, &Home::at(Path::new("/no/such/folder"))));
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        let version = |text| Version::read(text).unwrap();
        assert!(version("0.10.0") > version("0.9.9") && version("1.0.0") > version("0.99.99"));
        for text in ["", "1.2", "1.2.3.4", "v1.2.3", "1.2.3-beta", "01.2.3", "../../x", "1..2", "+1.2.3"] {
            assert_eq!(Version::read(text), None, "{text}");
        }
        Version::of_this_program();
    }

    #[test]
    fn the_sum_is_found_by_the_exact_name() {
        let (one, two) = ("A".repeat(64), "b".repeat(64));
        let sums = format!("{two}  x.tar.gz.old\n{two}  other/x.tar.gz\n{one} *x.tar.gz\nshort  y\n");
        assert_eq!(expected_sum(&sums, "x.tar.gz"), Some(one.to_lowercase()));
        assert_eq!(expected_sum(&sums, "y"), None);
        assert_eq!(expected_sum("", "x.tar.gz"), None);
        assert_eq!(sum(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
