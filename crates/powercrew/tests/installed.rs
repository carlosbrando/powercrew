//! What the installed command says about itself, run as a person would run it, in a home of its own.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

struct User {
    place: tempfile::TempDir,
}

impl User {
    fn new() -> User {
        // Socket paths are short, and the temporary folder of macOS is not.
        let place = tempfile::Builder::new().prefix("pc").tempdir_in("/tmp").unwrap();
        fs::create_dir(place.path().join("real")).unwrap();
        // What an installed program finds out about itself comes without links.
        symlink("real", place.path().join("me")).unwrap();
        User { place }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.place.path().join("me").join(name)
    }

    fn folder(&self) -> PathBuf {
        self.path(".powercrew")
    }

    /// A command of this person, who never heard of our variables.
    fn command(&self, program: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null()).env("HOME", self.place.path().join("me")).env("POWERCREW_LANG", "en");
        for name in ["POWERCREW_HOME", "POWERCREW_JOB", "ZDOTDIR", "CLAUDECODE", "AI_AGENT", "CODEX_THREAD_ID"] {
            command.env_remove(name);
        }
        command
    }

    fn run(&self, language: &str, args: &[&str]) -> (Output, String) {
        let mut command = self.command(Path::new(env!("CARGO_BIN_EXE_powercrew")), args);
        // These tests can run as root, which only a pretended computer allows.
        self.hear(command.env("POWERCREW_LANG", language).env("POWERCREW_PRETEND", self.path("memory")))
    }

    fn hear(&self, command: &mut Command) -> (Output, String) {
        let output = command.output().unwrap();
        let said = [&output.stdout[..], &output.stderr[..]].concat();
        let said = String::from_utf8(said).unwrap();
        assert!(!said.contains(self.place.path().to_str().unwrap()), "the user's folder is shown: {said}");
        (output, said)
    }

    fn write_program(&self, name: &str, text: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Installs this program with install.sh, as on a Linux computer: there it starts no background service.
    fn install(&self, home: Option<&Path>) {
        const ARCHIVE: &str = "powercrew-x86_64-unknown-linux-gnu.tar.gz";
        self.write_program("tools/uname", "case $1 in -s) echo Linux ;; *) echo x86_64 ;; esac");
        self.write_program("tools/id", "echo 501");
        if !self.path("release").exists() {
            fs::create_dir(self.path("release")).unwrap();
            let pack = "tar -cf - -C \"$1\" powercrew | gzip -1 >$2 && \
                        { shasum -a 256 $2 2>/dev/null || sha256sum $2; } >SHA256SUMS";
            let built = Path::new(env!("CARGO_BIN_EXE_powercrew")).parent().unwrap();
            let packed = Command::new("sh")
                .args(["-c", pack, "sh", built.to_str().unwrap(), ARCHIVE])
                .current_dir(self.path("release"))
                .status();
            assert!(packed.unwrap().success());
        }
        let mut command = self.command(Path::new("/bin/sh"), &[]);
        command.stdin(fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/../../install.sh")).unwrap());
        command.env("PATH", format!("{}:/usr/bin:/bin", self.path("tools").display()));
        command.env("POWERCREW_DOWNLOADS", self.path("release")).env_remove("POWERCREW_VERSION");
        home.inspect(|home| {
            command.env("POWERCREW_HOME", home);
        });
        let (output, said) = self.hear(&mut command);
        assert!(output.status.success(), "{said}");
    }

    /// What the link that the installer made answers.
    fn ask(&self, args: &[&str]) -> (Option<i32>, String) {
        let mut command = self.command(&self.path(".local/bin/powercrew"), args);
        // Only its own processes count, and the shell tells where the programs are.
        command.env("POWERCREW_PRETEND", self.path("memory")).env("SHELL", "/bin/sh");
        command.env("PATH", format!("{}:/usr/bin:/bin", self.path("tools").display()));
        let (output, said) = self.hear(&mut command);
        (output.status.code(), said)
    }
}

#[test]
fn status_fails_while_nothing_answers() {
    let user = User::new();
    let (output, said) = user.run("en", &["service", "status"]);
    assert_eq!(output.status.code(), Some(1), "{said}");
    assert!(said.contains("Answers:   no, it is not running"), "{said}");
    let (_, said) = user.run("pt", &["service", "status"]);
    assert!(said.contains("Responde:  não, ele não está rodando"), "{said}");
    assert!(!user.folder().exists(), "asking changes nothing");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn without_launchd_it_says_what_to_do_instead() {
    let user = User::new();
    for action in ["install", "start", "stop"] {
        let (output, said) = user.run("en", &["service", action]);
        assert_eq!(output.status.code(), Some(1), "{said}");
        assert!(said.contains("no launchd") && said.contains("`powercrew service run`"), "{said}");
    }
    assert!(!user.folder().exists());
}

#[test]
fn uninstall_asks_first_and_does_not_guess() {
    let user = User::new();
    fs::create_dir_all(user.folder().join("bin")).unwrap();
    fs::write(user.folder().join("bin/powercrew"), "").unwrap();
    fs::write(user.folder().join("config.toml"), "mode = \"queue\"\n").unwrap();
    let (output, said) = user.run("en", &["uninstall"]);
    assert_eq!(output.status.code(), Some(1), "{said}");
    assert!(said.contains("the folder ~/.powercrew") && said.contains("uninstall --yes"), "{said}");
    assert_eq!(fs::read_to_string(user.folder().join("config.toml")).unwrap(), "mode = \"queue\"\n");
}

/// The installer is told once where to install. The terminals and the agents that come later are not.
#[test]
fn an_installation_in_another_folder_is_found_without_being_told() {
    let user = User::new();
    fs::write(user.path("memory"), "36GB 8GB 80 0").unwrap();
    fs::write(user.path(".zshrc"), "mine\n").unwrap();
    fs::create_dir_all(user.path(".claude")).unwrap();
    fs::create_dir_all(user.path(".local/bin")).unwrap();
    for program in ["tools/dotnet", "tools/claude"] {
        user.write_program(program, "echo real");
    }
    // The folder is on another disk, which the person reaches through a link.
    fs::create_dir(user.path("disk")).unwrap();
    symlink(user.path("disk"), user.path("short")).unwrap();
    user.install(Some(&user.path("short/crew")));
    let crew = user.path("disk/crew");
    fs::write(crew.join("config.toml"), "[waits]\nservice = \"0s\"\n").unwrap();

    let powercrew = user.path(".local/bin/powercrew");
    let mut command = user.command(&powercrew, &["service", "run"]);
    command.env("POWERCREW_PRETEND", user.path("memory")).stdout(Stdio::null());
    let mut service = command.stderr(fs::File::create(crew.join("service.log")).unwrap()).spawn().unwrap();
    let start = Instant::now();
    while user.ask(&["ps"]).0 != Some(0) {
        assert!(start.elapsed() < Duration::from_secs(20), "{}", user.ask(&["ps"]).1);
        sleep(Duration::from_millis(50));
    }
    for args in [
        &["mode", "queue"][..],
        &["connect", "shell"],
        &["connect", "agents"],
        &["connect", "claude"],
        &["run", "--detach", "--", "true"],
    ] {
        let (code, said) = user.ask(args);
        assert_eq!(code, Some(0), "{said}");
    }
    let (_, said) = user.ask(&["update", "--back"]);
    assert!(said.contains("There is no version before"), "{said}");
    let (code, said) = user.ask(&["uninstall", "--yes"]);
    assert!(code == Some(1) && said.contains("still running") && crew.exists(), "{said}");
    service.kill().unwrap();
    service.wait().unwrap();
    // The lock of the one heavy command that runs without the service.
    let (code, said) = user.ask(&["run", "--", "true"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(!user.folder().exists(), "nothing went to the usual folder");

    let (code, said) = user.ask(&["uninstall", "--yes"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(!crew.exists() && powercrew.symlink_metadata().is_err(), "{said}");
    assert_eq!(fs::read_to_string(user.path(".zshrc")).unwrap(), "mine\n");
    assert!(fs::read_dir(user.path(".claude")).unwrap().next().is_none());

    // The usual folder can be a link as well, and then the link goes too.
    fs::create_dir(user.path("disk/usual")).unwrap();
    symlink(user.path("disk/usual"), user.folder()).unwrap();
    user.install(None);
    let (code, said) = user.ask(&["uninstall", "--yes"]);
    assert!(code == Some(0) && said.contains("the folder ~/.powercrew,"), "{said}");
    assert!(!user.path("disk/usual").exists() && user.folder().symlink_metadata().is_err());
}

#[test]
fn a_program_built_from_source_does_not_update_itself() {
    let user = User::new();
    for args in [&["update"][..], &["update", "--back"]] {
        let (output, said) = user.run("en", args);
        assert_eq!(output.status.code(), Some(1), "{said}");
        assert!(said.contains("not installed by install.sh"), "{said}");
    }
}
