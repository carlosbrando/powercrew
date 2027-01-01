//! The background service as macOS sees it: a LaunchAgent, which starts at login and comes back when it dies.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, thread};

use anyhow::{Context, Result, bail};
use powercrew_core::{COMMAND, SERVICE};

use crate::client::{Greeting, Trouble, greet};
use crate::paths::{self, Home, is_same, tilde, user_home, write_atomically};
use crate::service::show_notification;
use crate::settings::{self, Settings};
use crate::text::Lang;

const HAS_LAUNCHD: bool = cfg!(target_os = "macos");

/// How long the service may take to answer after it was told to start.
const PATIENCE: Duration = Duration::from_secs(15);
/// After an update it gets a little longer: macOS checks a new program the first time it runs.
const PATIENCE_AFTER_RESTART: Duration = Duration::from_secs(20);
/// `launchd` ends a service that ignores the request to stop after some seconds, and only then lets go of it.
const UNLOAD_LIMIT: Duration = Duration::from_secs(20);
/// Right after a service was unloaded, `launchd` refuses to load it again for a moment.
const LOAD_LIMIT: Duration = Duration::from_secs(10);
const PAUSE: Duration = Duration::from_millis(100);
/// For small questions to programs that are not ours and could hang, like a shell that reads its start-up files.
const QUESTION_LIMIT: Duration = Duration::from_secs(5);

/// The answers of `launchctl` when nobody is logged in at the screen.
const NO_SCREEN: [i32; 2] = [112, 125];

pub fn install(home: &Home, lang: Lang) -> Result<i32> {
    require_launchd(lang)?;
    home.create()?;
    let lang = remember_language(home, lang, Path::new("/usr/bin/defaults"));
    let path = login_path(&user_shell()).or_else(|| env::var("PATH").ok()).unwrap_or_default();
    let agent = Agent::of(home, lang)?;
    let is_first = !agent.is_installed();
    let greeting = agent.install(&path)?;
    let answers = said(lang, &greeting);
    println!(
        "{}",
        lang.pick(
            format!("The service is running ({answers}). It starts by itself at every login."),
            format!("O serviço está rodando ({answers}). Ele começa sozinho a cada login."),
        )
    );
    if greeting.mode == "observe" {
        let text = lang.pick(
            "For now it only observes: nothing is held. `powercrew mode` changes that.",
            "Por enquanto ele só observa: nada é segurado. `powercrew mode` muda isso.",
        );
        println!("{text}");
    }
    if is_first {
        // macOS shows notifications of a script in the name of Script Editor, and drops them in silence until that is
        // allowed once.
        show_notification(
            lang.pick("Warnings about memory will look like this.", "Os avisos de memória vão aparecer assim."),
        );
        let text = lang.pick(
            "A test notification was just sent. If you did not see it, open Script Editor, run \
             `display notification \"test\"` there once, and allow it in System Settings > Notifications.",
            "Uma notificação de teste acabou de ser enviada. Se não apareceu, abra o Editor de Script, rode nele uma \
             vez `display notification \"teste\"` e permita em Ajustes do Sistema > Notificações.",
        );
        println!("{text}");
    }
    Ok(0)
}

pub fn start(home: &Home, lang: Lang) -> Result<i32> {
    require_launchd(lang)?;
    let answers = said(lang, &Agent::of(home, lang)?.start()?);
    println!(
        "{}",
        lang.pick(format!("The service is running ({answers})."), format!("O serviço está rodando ({answers})."))
    );
    Ok(0)
}

pub fn stop(home: &Home, lang: Lang) -> Result<i32> {
    require_launchd(lang)?;
    let text = if Agent::of(home, lang)?.stop()? {
        lang.pick(
            "The service is stopped until the next login. Jobs that are already running go on. \
             `powercrew service start` brings it back now.",
            "O serviço está parado até o próximo login. Os trabalhos que já rodam continuam. \
             `powercrew service start` traz ele de volta agora.",
        )
    } else {
        lang.pick("The service was not running.", "O serviço não estava rodando.")
    };
    println!("{text}");
    Ok(0)
}

pub fn status(home: &Home, lang: Lang) -> Result<i32> {
    let agent = Agent::of(home, lang)?;
    let (installed, loaded) = if HAS_LAUNCHD { (agent.is_installed(), agent.loaded_by_us()) } else { (false, None) };
    let greeting = greet(home);
    if HAS_LAUNCHD {
        println!("{}", describe(lang, installed, loaded.as_ref()));
    }
    match &greeting {
        Ok(greeting) => {
            let answers = said(lang, greeting);
            println!("{}", lang.pick(format!("Answers:   yes, {answers}"), format!("Responde:  sim, {answers}")));
        }
        Err(trouble) => {
            let trouble = explain(lang, trouble);
            println!("{}", lang.pick(format!("Answers:   no, {trouble}"), format!("Responde:  não, {trouble}")));
            println!("{}", advice(lang, home, installed, loaded.is_some()));
        }
    }
    Ok(i32::from(greeting.is_err()))
}

/// Whether macOS starts the service of this folder at login.
pub fn is_installed() -> bool {
    let installed = || Ok::<_, anyhow::Error>(Agent::of(&Home::find()?, Lang::En)?.is_installed());
    HAS_LAUNCHD && installed().unwrap_or(false)
}

/// The folder whose service macOS starts at login, when it is not this one.
pub fn other_home(home: &Home) -> Result<Option<PathBuf>> {
    Ok(Agent::of(home, Lang::En)?.other_home())
}

/// What to do about the service of another folder. `refused` says what was not done because of it.
pub fn belongs_to_another(lang: Lang, refused: &str, other: &Path, plist: &Path) -> String {
    let program = tilde(other.join("bin").join(COMMAND).display());
    let file = tilde(plist.display());
    lang.pick(
        format!(
            "{refused}, because the service that is installed belongs to another folder. Remove that one first: \
             `{program} uninstall`. If it is not there any more, delete {file}."
        ),
        format!(
            "{refused}, porque o serviço instalado é de outra pasta. Remova aquela primeiro: `{program} uninstall`. \
             Se ela não existe mais, apague {file}."
        ),
    )
}

/// Stops the service of this folder and has macOS forget it. The service of another folder is left alone.
pub fn remove(home: &Home) -> Result<()> {
    if !HAS_LAUNCHD {
        return Ok(());
    }
    let language = Settings::load(home).ok().and_then(|settings| settings.language);
    Agent::of(home, Lang::choose(language))?.remove()
}

/// Starts the service again, with the version `bin/powercrew` points to now, and waits until it answers.
pub fn restart(home: &Home, lang: Lang) -> Result<()> {
    require_launchd(lang)?;
    let agent = Agent { patience: PATIENCE_AFTER_RESTART, ..Agent::of(home, lang)? };
    agent.restart().map(|_| ())
}

fn require_launchd(lang: Lang) -> Result<()> {
    if !HAS_LAUNCHD {
        bail!(no_launchd(lang));
    }
    Ok(())
}

fn no_launchd(lang: Lang) -> &'static str {
    lang.pick(
        "This system has no launchd. Keep `powercrew service run` running with your own supervisor, such as systemd.",
        "Este sistema não tem launchd. Deixe `powercrew service run` rodando com o seu próprio supervisor, como o \
         systemd.",
    )
}

/// One LaunchAgent. The name, the file and `launchctl` can be others, so that no test touches the real one.
struct Agent<'a> {
    home: &'a Home,
    lang: Lang,
    label: String,
    plist: PathBuf,
    launchctl: PathBuf,
    patience: Duration,
}

impl<'a> Agent<'a> {
    fn of(home: &'a Home, lang: Lang) -> Result<Agent<'a>> {
        Ok(Agent {
            home,
            lang,
            label: SERVICE.to_owned(),
            plist: paths::launch_agent()?,
            launchctl: PathBuf::from("/bin/launchctl"),
            patience: PATIENCE,
        })
    }

    fn domain(&self) -> String {
        format!("gui/{}", powercrew_host::user())
    }

    fn target(&self) -> String {
        format!("{}/{}", self.domain(), self.label)
    }

    fn program(&self) -> PathBuf {
        self.home.bin().join(COMMAND)
    }

    fn launchctl(&self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<Output> {
        let output = Command::new(&self.launchctl).args(args).stdin(Stdio::null()).output();
        output.with_context(|| self.lang.pick("cannot run `launchctl`", "não foi possível rodar o `launchctl`"))
    }

    /// Whether the file that macOS reads at login is there and starts the service of this folder.
    fn is_installed(&self) -> bool {
        self.installed_home().is_some_and(|home| is_same(&home, self.home.folder()))
    }

    /// The folder of the service that the file starts.
    fn installed_home(&self) -> Option<PathBuf> {
        let text = fs::read_to_string(&self.plist).ok()?;
        let (_, arguments) = text.split_once("<key>ProgramArguments</key>")?;
        let (program, _) = arguments.split_once("<string>")?.1.split_once("</string>")?;
        Some(home_of(Path::new(&unescape(program)))?.to_owned())
    }

    /// The folder of the service that the file starts, when it is not this one.
    fn other_home(&self) -> Option<PathBuf> {
        self.installed_home().filter(|other| !is_same(other, self.home.folder()))
    }

    fn is_ours(&self, program: &Path) -> bool {
        home_of(program).is_some_and(|home| is_same(home, self.home.folder()))
    }

    /// What `launchd` knows about the service. `None` when it was not loaded.
    fn loaded(&self) -> Option<Loaded> {
        let output = self.launchctl(["print", &self.target()]).ok()?;
        output.status.success().then(|| parse_print(&String::from_utf8_lossy(&output.stdout)))
    }

    fn loaded_by_us(&self) -> Option<Loaded> {
        self.loaded().filter(|loaded| loaded.program.as_ref().is_none_or(|program| self.is_ours(program)))
    }

    fn install(&self, path: &str) -> Result<Greeting> {
        if !self.program().exists() {
            let program = tilde(self.program().display());
            bail!(self.lang.pick(
                format!("{program} is missing. Install Powercrew with its install.sh, or link your own build there."),
                format!(
                    "Falta {program}. Instale o Powercrew com o install.sh dele, ou crie ali um link para a \
                     versão que você compilou."
                ),
            ));
        }
        self.refuse_to_replace_another()?;
        let path = clean_path(path, &self.home.shims());
        let text = plist(&self.label, self.home, is_default(self.home), &path).with_context(|| {
            self.lang.pick(
                "The path of the Powercrew folder has characters that macOS does not accept in a service.",
                "O caminho da pasta do Powercrew tem caracteres que o macOS não aceita em um serviço.",
            )
        })?;
        self.unload()?;
        self.refuse_a_second_service()?;
        self.write(&text)?;
        self.load()?;
        self.wait_for_answer()
    }

    /// The heavy commands of the other folder would wait for a service that is gone.
    fn refuse_to_replace_another(&self) -> Result<()> {
        if let Some(other) = self.other_home().filter(|other| other.join("bin").join(COMMAND).exists()) {
            let refused = self.lang.pick("The new service was not installed", "O serviço novo não foi instalado");
            bail!(belongs_to_another(self.lang, refused, &other, &self.plist));
        }
        Ok(())
    }

    fn write(&self, text: &str) -> Result<()> {
        let failed = || {
            let plist = tilde(self.plist.display());
            self.lang.pick(format!("cannot write {plist}"), format!("não foi possível gravar {plist}"))
        };
        if let Some(folder) = self.plist.parent() {
            fs::create_dir_all(folder).with_context(failed)?;
        }
        write_atomically(&self.plist, text).with_context(failed)?;
        // `launchd` refuses a file that others could change.
        fs::set_permissions(&self.plist, fs::Permissions::from_mode(0o644)).with_context(failed)
    }

    fn start(&self) -> Result<Greeting> {
        if let Ok(greeting) = greet(self.home) {
            return Ok(greeting);
        }
        if !self.is_installed() {
            bail!(self.lang.pick(
                "The service is not installed. Run `powercrew service install`.",
                "O serviço não está instalado. Rode `powercrew service install`.",
            ));
        }
        // It may be running already and only slow to answer.
        if self.loaded().is_none_or(|loaded| loaded.pid.is_none()) {
            self.unload()?;
            self.load()?;
        }
        self.wait_for_answer()
    }

    /// `false` when there was nothing to stop.
    fn stop(&self) -> Result<bool> {
        let loaded = self.loaded_by_us().is_some();
        if loaded {
            self.unload()?;
        }
        self.refuse_a_second_service()?;
        Ok(loaded)
    }

    /// Not with `kickstart -k`: macOS ties a loaded service to the exact program it was loaded with, and can refuse to
    /// start the one of a newer version.
    fn restart(&self) -> Result<Greeting> {
        self.unload()?;
        self.load()?;
        self.wait_for_answer()
    }

    fn remove(&self) -> Result<()> {
        if self.is_installed()
            || self.loaded().is_some_and(|loaded| loaded.program.is_some_and(|program| self.is_ours(&program)))
        {
            self.unload()?;
        }
        if self.is_installed() {
            fs::remove_file(&self.plist).with_context(|| {
                let plist = tilde(self.plist.display());
                self.lang.pick(format!("cannot remove {plist}"), format!("não foi possível apagar {plist}"))
            })?;
        }
        Ok(())
    }

    /// Stops the service and waits until `launchd` let go of it.
    fn unload(&self) -> Result<()> {
        if self.loaded().is_none() {
            return Ok(());
        }
        // Its complaints say little: what counts is whether the service is still there.
        self.launchctl(["bootout", &self.target()])?;
        let start = Instant::now();
        while self.loaded().is_some() {
            if start.elapsed() > UNLOAD_LIMIT {
                let seconds = UNLOAD_LIMIT.as_secs();
                bail!(self.lang.pick(
                    format!("The service did not stop in {seconds} seconds. Try again."),
                    format!("O serviço não parou em {seconds} segundos. Tente de novo."),
                ));
            }
            thread::sleep(PAUSE);
        }
        Ok(())
    }

    fn load(&self) -> Result<()> {
        let domain = self.domain();
        let start = Instant::now();
        loop {
            let output = self.launchctl(["bootstrap".as_ref(), domain.as_ref(), self.plist.as_os_str()])?;
            if output.status.success() || self.loaded().is_some() {
                return Ok(());
            }
            let nobody_logged_in = output.status.code().is_some_and(|code| NO_SCREEN.contains(&code));
            if nobody_logged_in || start.elapsed() > LOAD_LIMIT {
                bail!(self.refusal(&output));
            }
            thread::sleep(PAUSE);
        }
    }

    fn refusal(&self, output: &Output) -> String {
        if output.status.code().is_some_and(|code| NO_SCREEN.contains(&code)) {
            return self
                .lang
                .pick(
                    "Nobody is logged in at the screen of this Mac. Log in there once and try again.",
                    "Ninguém fez login na tela deste Mac. Faça login nele uma vez e tente de novo.",
                )
                .to_owned();
        }
        let answer = tilde(String::from_utf8_lossy(&output.stderr).trim());
        self.lang.pick(
            format!(
                "macOS did not accept the service ({answer}). Check in System Settings > General > Login Items \
                 that `powercrew` may run in the background, and try again."
            ),
            format!(
                "O macOS não aceitou o serviço ({answer}). Confira em Ajustes do Sistema > Geral > Itens de Início \
                 se o `powercrew` pode rodar em segundo plano e tente de novo."
            ),
        )
    }

    /// Only one service can run per folder. One that was started by hand would keep ours from starting, and we
    /// cannot stop it.
    fn refuse_a_second_service(&self) -> Result<()> {
        if greet(self.home).is_ok() {
            bail!(self.lang.pick(
                "A service started by hand (`powercrew service run`) is running. Stop it where it was started and \
                 try again.",
                "Um serviço iniciado à mão (`powercrew service run`) está rodando. Pare ele onde foi iniciado e \
                 tente de novo.",
            ));
        }
        Ok(())
    }

    fn wait_for_answer(&self) -> Result<Greeting> {
        let start = Instant::now();
        let trouble = loop {
            match greet(self.home) {
                Ok(greeting) => return Ok(greeting),
                Err(trouble) if start.elapsed() > self.patience => break trouble,
                Err(_) => thread::sleep(PAUSE),
            }
        };
        let seconds = self.patience.as_secs();
        let trouble = explain(self.lang, &trouble);
        let log = tilde(self.home.log().display());
        let lines = last_lines(&self.home.log(), 15);
        let lines = if lines.is_empty() { self.lang.pick("(empty)", "(vazio)").to_owned() } else { tilde(lines) };
        bail!(self.lang.pick(
            format!("The service did not answer in {seconds} seconds: {trouble}. The end of its log, {log}:\n{lines}"),
            format!(
                "O serviço não respondeu em {seconds} segundos: {trouble}. O fim do registro dele, {log}:\n{lines}"
            ),
        ))
    }
}

fn said(lang: Lang, greeting: &Greeting) -> String {
    let Greeting { version, mode } = greeting;
    lang.pick(format!("version {version}, mode {mode}"), format!("versão {version}, modo {mode}"))
}

fn explain(lang: Lang, trouble: &Trouble) -> String {
    match trouble {
        Trouble::Away => lang.pick("it is not running", "ele não está rodando").to_owned(),
        Trouble::Slow => lang.pick("it is running and does not answer", "ele está rodando e não responde").to_owned(),
        Trouble::Fenced => lang
            .pick("a sandbox keeps this program from reaching it", "uma sandbox impede este programa de falar com ele")
            .to_owned(),
        Trouble::Failed(message) => tilde(message),
    }
}

fn describe(lang: Lang, installed: bool, loaded: Option<&Loaded>) -> String {
    let yes = lang.pick("yes", "sim");
    let no = lang.pick("no", "não");
    let state = match loaded {
        None => no.to_owned(),
        Some(Loaded { pid: Some(pid), .. }) => {
            lang.pick(format!("yes, running as process {pid}"), format!("sim, rodando como processo {pid}"))
        }
        Some(Loaded { last_exit: Some(code), .. }) => lang.pick(
            format!("yes, but it is not running (it ended with {code})"),
            format!("sim, mas não está rodando (terminou com {code})"),
        ),
        Some(_) => lang.pick("yes, but it is not running", "sim, mas não está rodando").to_owned(),
    };
    let installed = if installed { yes } else { no };
    lang.pick(
        format!("Installed: {installed}\nLoaded:    {state}"),
        format!("Instalado: {installed}\nCarregado: {state}"),
    )
}

/// What to do about a service that does not answer.
fn advice(lang: Lang, home: &Home, installed: bool, loaded: bool) -> String {
    if !HAS_LAUNCHD {
        return no_launchd(lang).to_owned();
    }
    let log = tilde(home.log().display());
    match (installed, loaded) {
        (false, _) => lang.pick("Run `powercrew service install`.", "Rode `powercrew service install`.").to_owned(),
        (true, false) => lang.pick("Run `powercrew service start`.", "Rode `powercrew service start`.").to_owned(),
        (true, true) => lang.pick(
            format!("Its log is in {log}. `powercrew service install` puts everything in place again."),
            format!("O registro dele está em {log}. `powercrew service install` põe tudo no lugar de novo."),
        ),
    }
}

/// What `launchctl print` tells about a service.
#[derive(Debug, Default, PartialEq)]
struct Loaded {
    program: Option<PathBuf>,
    pid: Option<i32>,
    last_exit: Option<String>,
}

/// Reads the lines `name = value` of the service itself and skips those of the blocks inside it.
fn parse_print(text: &str) -> Loaded {
    let mut loaded = Loaded::default();
    let mut depth = 0;
    for line in text.lines().map(str::trim) {
        if line.ends_with('{') {
            depth += 1;
        } else if line == "}" {
            depth -= 1;
        } else if depth == 1
            && let Some((name, value)) = line.split_once(" = ")
        {
            match name {
                "program" => loaded.program = Some(PathBuf::from(value)),
                "pid" => loaded.pid = value.parse().ok(),
                "last exit code" => loaded.last_exit = (!value.starts_with('(')).then(|| value.to_owned()),
                _ => {}
            }
        }
    }
    loaded
}

/// The folder of `bin/powercrew`.
fn home_of(program: &Path) -> Option<&Path> {
    program.parent()?.parent()
}

fn is_default(home: &Home) -> bool {
    user_home().is_ok_and(|user| home.folder() == user.join(".powercrew"))
}

/// The file that describes the service to macOS. `None` when XML cannot hold one of the paths.
fn plist(label: &str, home: &Home, is_default: bool, path: &str) -> Option<String> {
    let string = |value: &str| format!("<string>{}</string>", escape(value));
    let program = string(&plain(&home.bin().join(COMMAND))?);
    let (label, log, path) = (string(label), string(&plain(&home.log())?), string(path));
    let folder = if is_default {
        String::new()
    } else {
        format!("\t\t<key>POWERCREW_HOME</key>\n\t\t{}\n", string(&plain(home.folder())?))
    };
    // Without `Interactive`, macOS slows down the processor and the disk of a background service.
    Some(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	{label}
	<key>ProgramArguments</key>
	<array>
		{program}
		<string>service</string>
		<string>run</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<true/>
	<key>ThrottleInterval</key>
	<integer>5</integer>
	<key>SoftResourceLimits</key>
	<dict>
		<key>NumberOfFiles</key>
		<integer>4096</integer>
	</dict>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>AbandonProcessGroup</key>
	<true/>
	<key>StandardOutPath</key>
	{log}
	<key>StandardErrorPath</key>
	{log}
	<key>EnvironmentVariables</key>
	<dict>
		<key>PATH</key>
		{path}
{folder}	</dict>
</dict>
</plist>
"#
    ))
}

/// A path as text, if XML can hold it.
fn plain(path: &Path) -> Option<String> {
    path.to_str().filter(|text| !text.contains(char::is_control)).map(str::to_owned)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn unescape(text: &str) -> String {
    let text = text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'");
    text.replace("&amp;", "&")
}

/// The folders of `path` in their order, without ours and without what makes no sense for a service, plus the usual
/// ones that are missing.
fn clean_path(path: &str, shims: &Path) -> String {
    const USUAL: [&str; 6] = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"];
    let mut folders: Vec<&str> = Vec::new();
    for folder in path.split(':').chain(USUAL) {
        let makes_sense = folder.starts_with('/') && !folder.contains(char::is_control);
        let repeated = folders.iter().any(|known| Path::new(known) == Path::new(folder));
        if makes_sense && !repeated && Path::new(folder) != shims {
            folders.push(folder);
        }
    }
    folders.join(":")
}

pub fn user_shell() -> PathBuf {
    env::var_os("SHELL").filter(|shell| !shell.is_empty()).unwrap_or_else(|| "/bin/zsh".into()).into()
}

/// Asks a new terminal to run this script. `ask` runs the command, away from the terminal, and returns what it wanted
/// to know.
pub fn ask_shell<T>(shell: &Path, script: &str, ask: impl Fn(&mut Command) -> Option<T>) -> Option<T> {
    // Unity adds its folder in `.zshrc`, which only an interactive shell reads. One that asks questions there is tried
    // again without it.
    ["-ilc", "-lc"].into_iter().find_map(|flags| {
        // The zsh of macOS would save this as a window of the Terminal.
        ask(Command::new(shell).args([flags, script]).env("SHELL_SESSIONS_DISABLE", "1"))
    })
}

/// Gives the command a session of its own. An interactive shell would take the terminal from us.
pub fn leave_terminal(command: &mut Command) -> &mut Command {
    // SAFETY: `setsid` is safe to call between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        })
    }
}

/// The `PATH` that a new terminal would have.
pub fn login_path(shell: &Path) -> Option<String> {
    // The start-up files of the shell may print things of their own around it.
    const MARK: &str = "powercrew-path=";
    ask_shell(shell, &format!("printf '\\n{MARK}%s\\n' \"$PATH\""), |command| {
        let said = said_within(leave_terminal(command), QUESTION_LIMIT).ok()?;
        said.lines().find_map(|line| line.strip_prefix(MARK)).map(str::to_owned)
    })
}

/// Writes down the language of the system, so that the service and the agents speak it too. Returns the one to use.
fn remember_language(home: &Home, lang: Lang, defaults: &Path) -> Lang {
    // A settings file with a mistake was already complained about, and is not ours to change.
    if Settings::load(home).map_or(true, |settings| settings.language.is_some()) {
        return lang;
    }
    let Ok(locale) = said_within(Command::new(defaults).args(["read", "-g", "AppleLocale"]), QUESTION_LIMIT) else {
        return lang;
    };
    let language = Lang::from_locale(locale.trim());
    // Without it everything else works.
    let _ = settings::change(home, "language", language.pick("en", "pt"));
    Lang::choose(Some(language))
}

/// Runs a program and returns what it prints. Fails when it does, and when it takes longer than `limit`.
pub fn said_within(command: &mut Command, limit: Duration) -> io::Result<String> {
    let start = Instant::now();
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut stdout = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.read_to_end(&mut bytes).map(|_| bytes);
        // Nobody listens any more when the time was over.
        let _ = sender.send(result);
    });
    let said = receiver.recv_timeout(limit);
    let status = loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None if said.is_err() || start.elapsed() > limit => break None,
            None => thread::sleep(Duration::from_millis(5)),
        }
    };
    let (Ok(said), Some(status)) = (said, status) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::ErrorKind::TimedOut.into());
    };
    if !status.success() {
        return Err(io::Error::other(format!("it ended with {status}")));
    }
    Ok(String::from_utf8_lossy(&said?).into_owned())
}

/// The end of a file that can be large.
fn last_lines(path: &Path, count: usize) -> String {
    let read = || -> io::Result<String> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(8 << 10)))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    let text = read().unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

/// Stand-ins for what only a real computer has.
#[cfg(test)]
pub mod fake {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use powercrew_core::proto::{ToClient, ToService};

    use crate::paths::Home;

    /// Writes a program. Another process does it, because a program that this one still has open for writing cannot
    /// be run, and other tests start processes that inherit what is open.
    pub fn program(path: &Path, text: &str) {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        assert!(child.wait().unwrap().success());
    }

    /// Answers on the socket of a folder for as long as `alive` says so.
    pub struct Service {
        over: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Service {
        pub fn new(
            home: &Home,
            alive: impl Fn() -> bool + Send + 'static,
            answer: impl Fn(&ToService) -> ToClient + Send + 'static,
        ) -> Service {
            let over = Arc::new(AtomicBool::new(false));
            let (socket, until) = (home.socket().unwrap(), over.clone());
            let thread = thread::spawn(move || {
                let mut listener = None;
                while !until.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(2));
                    if !alive() {
                        listener = None;
                        let _ = std::fs::remove_file(&socket);
                        continue;
                    }
                    let listener = listener.get_or_insert_with(|| {
                        let listener = UnixListener::bind(&socket).unwrap();
                        listener.set_nonblocking(true).unwrap();
                        listener
                    });
                    let Ok((stream, _)) = listener.accept() else { continue };
                    // It may have died between the connection and now.
                    if !alive() {
                        continue;
                    }
                    stream.set_nonblocking(false).unwrap();
                    for line in BufReader::new(&stream).lines().take(2).map_while(Result::ok) {
                        let question: ToService = serde_json::from_str(&line).unwrap();
                        let _ = writeln!(&stream, "{}", serde_json::to_string(&answer(&question)).unwrap());
                    }
                }
            });
            Service { over, thread: Some(thread) }
        }
    }

    impl Drop for Service {
        fn drop(&mut self) {
            self.over.store(true, Ordering::Relaxed);
            let _ = self.thread.take().unwrap().join();
        }
    }
}

#[cfg(test)]
mod tests {
    use powercrew_core::governor::Mode;
    use powercrew_core::proto::{PROTOCOL, ToClient};

    use super::*;
    use std::io::{BufRead, BufReader, Write};

    /// A `launchctl` that keeps its state in the folder it is in: `pid` is there while the service is loaded and
    /// `refusals` holds how many times it says no.
    const LAUNCHCTL: &str = r#"#!/bin/sh
state=$(dirname "$0")
echo "$1 $2" >> "$state/calls"
case "$1" in
print)
    [ -f "$state/pid" ] || { echo "Could not find service" >&2; exit 113; }
    printf '%s = {\n\tstate = running\n\tprogram = %s\n\tpid = %s\n}\n' "$2" "$(cat "$state/program")" "$(cat "$state/pid")"
    ;;
bootstrap)
    [ -f "$3" ] || exit 2
    left=$(cat "$state/refusals")
    if [ "$left" -gt 0 ]; then
        echo $((left - 1)) > "$state/refusals"
        echo "Bootstrap failed: 5: Input/output error" >&2
        exit "$(cat "$state/refusal")"
    fi
    echo $$ > "$state/new" && mv "$state/new" "$state/pid"
    ;;
bootout) rm "$state/pid" ;;
esac
"#;

    struct Mac {
        place: tempfile::TempDir,
        home: Home,
    }

    impl Mac {
        fn new() -> Mac {
            let place = tempfile::tempdir().unwrap();
            let home = Home::at(&place.path().join("home"));
            fs::create_dir_all(home.bin()).unwrap();
            fs::write(home.bin().join(COMMAND), "").unwrap();
            let mac = Mac { place, home };
            fs::create_dir(mac.state("")).unwrap();
            fake::program(&mac.state("launchctl"), LAUNCHCTL);
            fs::write(mac.state("refusals"), "0").unwrap();
            fs::write(mac.state("refusal"), "5").unwrap();
            fs::write(mac.state("program"), mac.home.bin().join(COMMAND).to_str().unwrap()).unwrap();
            mac
        }

        fn state(&self, name: &str) -> PathBuf {
            self.place.path().join("state").join(name)
        }

        fn agent(&self) -> Agent<'_> {
            Agent {
                home: &self.home,
                lang: Lang::En,
                label: "test.powercrew".to_owned(),
                plist: self.place.path().join("LaunchAgents/test.powercrew.plist"),
                launchctl: self.state("launchctl"),
                patience: Duration::from_secs(10),
            }
        }

        /// A service that answers while `launchctl` has it loaded.
        fn service(&self) -> fake::Service {
            let pid = self.state("pid");
            fake::Service::new(&self.home, move || pid.exists(), |_| welcome("0.1.0"))
        }

        fn calls(&self, name: &str) -> usize {
            let calls = fs::read_to_string(self.state("calls")).unwrap_or_default();
            calls.lines().filter(|line| line.starts_with(name)).count()
        }
    }

    fn welcome(version: &str) -> ToClient {
        ToClient::Welcome { protocol: PROTOCOL, version: version.to_owned(), mode: Mode::Observe }
    }

    #[test]
    fn installing_waits_for_the_answer_and_can_be_repeated() {
        let mac = Mac::new();
        let _service = mac.service();
        let agent = mac.agent();
        fs::write(mac.state("refusals"), "2").unwrap();
        let greeting = agent.install("/usr/bin").unwrap();
        assert_eq!((greeting.version.as_str(), greeting.mode.as_str()), ("0.1.0", "observe"));
        assert!(agent.is_installed() && agent.loaded_by_us().is_some());
        assert_eq!(fs::metadata(&agent.plist).unwrap().permissions().mode() & 0o777, 0o644);
        assert_eq!((mac.calls("bootstrap"), mac.calls("bootout")), (3, 0));
        agent.install("/usr/bin").unwrap();
        assert_eq!((mac.calls("bootstrap"), mac.calls("bootout")), (4, 1));
    }

    #[test]
    fn a_service_that_does_not_answer_shows_the_end_of_its_log() {
        let mac = Mac::new();
        let agent = Agent { patience: Duration::from_millis(50), ..mac.agent() };
        let log: String = (1..=40).map(|line| format!("line {line}\n")).collect();
        fs::write(mac.home.log(), log).unwrap();
        let error = agent.install("/usr/bin").unwrap_err().to_string();
        assert!(error.contains("did not answer") && error.ends_with("line 39\nline 40"), "{error}");
        assert!(!error.contains("line 5\n"), "{error}");
    }

    #[test]
    fn without_a_login_at_the_screen_it_says_so_at_once() {
        let mac = Mac::new();
        fs::write(mac.state("refusals"), "99").unwrap();
        fs::write(mac.state("refusal"), "125").unwrap();
        let error = mac.agent().install("/usr/bin").unwrap_err().to_string();
        assert!(error.contains("Log in there"), "{error}");
        assert_eq!(mac.calls("bootstrap"), 1);
    }

    #[test]
    fn without_the_program_nothing_is_installed() {
        let mac = Mac::new();
        fs::remove_file(mac.home.bin().join(COMMAND)).unwrap();
        let agent = mac.agent();
        assert!(agent.install("/usr/bin").unwrap_err().to_string().contains("install.sh"));
        assert!(!agent.plist.exists() && mac.calls("") == 0);
    }

    #[test]
    fn a_service_started_by_hand_is_not_disturbed() {
        let mac = Mac::new();
        let _service = fake::Service::new(&mac.home, || true, |_| welcome("0.1.0"));
        while greet(&mac.home).is_err() {}
        let agent = mac.agent();
        assert!(agent.install("/usr/bin").unwrap_err().to_string().contains("started by hand"));
        assert!(agent.stop().unwrap_err().to_string().contains("started by hand"));
        assert_eq!(mac.calls("bootstrap"), 0);
    }

    #[test]
    fn it_stops_starts_and_starts_again() {
        let mac = Mac::new();
        let _service = mac.service();
        let agent = mac.agent();
        assert!(agent.start().unwrap_err().to_string().contains("not installed"));
        agent.install("/usr/bin").unwrap();
        assert!(agent.stop().unwrap());
        assert!(!agent.stop().unwrap(), "there was nothing left to stop");
        assert!(greet(&mac.home).is_err());
        agent.start().unwrap();
        let before = agent.loaded().unwrap().pid;
        agent.restart().unwrap();
        assert_ne!(agent.loaded().unwrap().pid, before);
        agent.stop().unwrap();
        agent.restart().unwrap();
        assert!(agent.loaded().is_some(), "it is loaded again when it was not");
    }

    #[test]
    fn removing_leaves_the_service_of_another_folder_alone() {
        let mac = Mac::new();
        let _service = mac.service();
        let agent = mac.agent();
        agent.install("/usr/bin").unwrap();
        let other = Home::at(&mac.place.path().join("other"));
        let stranger = Agent { home: &other, ..mac.agent() };
        assert!(!stranger.is_installed());
        assert!(!stranger.stop().unwrap());
        stranger.remove().unwrap();
        assert!(agent.is_installed() && agent.loaded().is_some());
        agent.remove().unwrap();
        assert!(!agent.plist.exists() && agent.loaded().is_none());
        agent.remove().unwrap();
    }

    #[test]
    fn installing_does_not_take_the_service_away_from_a_folder_that_still_has_its_program() {
        let mac = Mac::new();
        let _service = mac.service();
        let agent = mac.agent();
        agent.install("/usr/bin").unwrap();
        let other = Home::at(&mac.place.path().join("other"));
        fs::create_dir_all(other.bin()).unwrap();
        fs::write(other.bin().join(COMMAND), "").unwrap();
        let second = Agent { home: &other, patience: Duration::from_millis(50), ..mac.agent() };
        let error = second.install("/usr/bin").unwrap_err().to_string();
        assert!(error.contains("belongs to another folder"), "{error}");
        assert!(error.contains(&format!("`{} uninstall`", agent.program().display())), "{error}");
        assert!(agent.is_installed() && greet(&mac.home).is_ok() && mac.calls("bootout") == 0);

        fs::remove_file(agent.program()).unwrap();
        let error = second.install("/usr/bin").unwrap_err().to_string();
        assert!(error.contains("did not answer"), "there is no service of this made-up folder: {error}");
        assert!(second.is_installed());
    }

    #[test]
    fn the_same_folder_is_known_through_a_link_and_another_one_is_told_apart() {
        let mac = Mac::new();
        let _service = mac.service();
        let link = mac.place.path().join("<a & b>");
        std::os::unix::fs::symlink(mac.home.folder(), &link).unwrap();
        let linked = Home::at(&link);
        fs::write(mac.state("program"), linked.bin().join(COMMAND).to_str().unwrap()).unwrap();
        Agent { home: &linked, ..mac.agent() }.install("/usr/bin").unwrap();
        let agent = mac.agent();
        assert_eq!(agent.installed_home(), Some(link));
        assert!(agent.is_installed() && agent.loaded_by_us().is_some());
        assert!(!is_same(&agent.installed_home().unwrap(), mac.place.path()));
        agent.remove().unwrap();
        assert!(!agent.plist.exists() && agent.loaded().is_none());
        assert_eq!(agent.installed_home(), None);
    }

    #[test]
    fn a_newer_service_is_understood() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(place.path());
        assert!(matches!(greet(&home), Err(Trouble::Away)));
        let listener = std::os::unix::net::UnixListener::bind(home.socket().unwrap()).unwrap();
        let service = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            assert_eq!(BufReader::new(&stream).lines().take(2).count(), 2);
            let answer = r#"{"say":"hint","text":"?"}
{"say":"welcome","protocol":9,"version":"9.0.0","mode":"dream","moon":"full"}"#;
            writeln!(&stream, "{answer}").unwrap();
        });
        assert_eq!(greet(&home).unwrap(), Greeting { version: "9.0.0".into(), mode: "dream".into() });
        service.join().unwrap();
    }

    fn strange_home() -> Home {
        Home::at(Path::new("/Users/one/<Tom & \"Jerry's\">"))
    }

    #[test]
    fn the_description_says_what_macos_needs() {
        let text = plist("io.test", &strange_home(), false, "/a&b:/usr/bin").unwrap();
        let folder = "/Users/one/&lt;Tom &amp; &quot;Jerry&apos;s&quot;&gt;";
        for expected in [
            "<key>Label</key>\n\t<string>io.test</string>".to_owned(),
            format!("<string>{folder}/bin/powercrew</string>\n\t\t<string>service</string>\n\t\t<string>run</string>"),
            "<key>KeepAlive</key>\n\t<true/>".to_owned(),
            "<key>RunAtLoad</key>\n\t<true/>".to_owned(),
            "<key>AbandonProcessGroup</key>\n\t<true/>".to_owned(),
            "<key>ProcessType</key>\n\t<string>Interactive</string>".to_owned(),
            "<key>ThrottleInterval</key>\n\t<integer>5</integer>".to_owned(),
            // The usual limit is 256, and every job in line keeps a connection open.
            "<key>NumberOfFiles</key>\n\t\t<integer>4096</integer>".to_owned(),
            format!("<key>StandardOutPath</key>\n\t<string>{folder}/service.log</string>"),
            format!("<key>StandardErrorPath</key>\n\t<string>{folder}/service.log</string>"),
            "<key>PATH</key>\n\t\t<string>/a&amp;b:/usr/bin</string>".to_owned(),
            format!("<key>POWERCREW_HOME</key>\n\t\t<string>{folder}</string>"),
        ] {
            assert!(text.contains(&expected), "{expected}\n{text}");
        }
        assert!(!plist("io.test", &strange_home(), true, "/usr/bin").unwrap().contains("POWERCREW_HOME"));
        assert_eq!(unescape(&escape("<a & 'b'> \"&amp;\"")), "<a & 'b'> \"&amp;\"");
        assert_eq!(plist("io.test", &Home::at(Path::new("/bad\u{1}")), false, "/usr/bin"), None);
    }

    #[test]
    fn the_path_keeps_its_order_and_gains_the_usual_folders() {
        let shims = Path::new("/Users/one/.powercrew/shims");
        assert_eq!(
            clean_path("/Users/one/.powercrew/shims/:/Users/one/bin::./here:/usr/bin:/usr/bin/:/bad\u{7}", shims),
            "/Users/one/bin:/usr/bin:/opt/homebrew/bin:/usr/local/bin:/bin:/usr/sbin:/sbin"
        );
        assert_eq!(clean_path("", shims), "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin");
    }

    #[test]
    fn the_answer_of_launchctl_is_read_without_its_inner_blocks() {
        let text = "gui/501/io.test = {\n\tactive count = 1\n\tpath = /x/io.test.plist\n\tstate = running\n\n\
            \tprogram = /Users/one/.powercrew/bin/powercrew\n\targuments = {\n\t\tpid = 7\n\t}\n\n\
            \tendpoints = {\n\t\t\"io.test\" = {\n\t\t\tpid = 8\n\t\t}\n\t}\n\n\
            \truns = 3\n\tpid = 4242\n\tlast exit code = 1\n}\n";
        let loaded = parse_print(text);
        assert_eq!(loaded.program.as_deref(), Some(Path::new("/Users/one/.powercrew/bin/powercrew")));
        assert_eq!((loaded.pid, loaded.last_exit.as_deref()), (Some(4242), Some("1")));
        let waiting = "gui/501/io.test = {\n\tstate = waiting\n\tlast exit code = (never exited)\n}";
        assert_eq!(parse_print(waiting), Loaded::default());
        assert_eq!(parse_print("something else"), Loaded::default());
    }

    #[test]
    fn the_state_is_said_in_both_languages() {
        let running = Loaded { pid: Some(7), ..Loaded::default() };
        let ended = Loaded { last_exit: Some("1".into()), ..Loaded::default() };
        assert_eq!(describe(Lang::En, true, Some(&running)), "Installed: yes\nLoaded:    yes, running as process 7");
        assert!(describe(Lang::Pt, true, Some(&ended)).contains("terminou com 1"));
        assert_eq!(describe(Lang::Pt, false, None), "Instalado: não\nCarregado: não");
    }

    #[test]
    fn the_path_comes_from_the_shell_whatever_else_it_prints() {
        let place = tempfile::tempdir().unwrap();
        let shell = place.path().join("shell");
        fake::program(
            &shell,
            "#!/bin/sh\necho Good morning\nprintf 'no end of line'\nPATH=/from/shell:$PATH\neval \"$2\"\necho Bye\n",
        );
        let path = login_path(&shell).unwrap();
        assert!(path.starts_with("/from/shell:"), "{path}");
        assert_eq!(login_path(&place.path().join("missing")), None);
        fake::program(&shell, "#!/bin/sh\n[ \"$1\" = -lc ] || exit 1\nPATH=/plain\neval \"$2\"\n");
        assert_eq!(login_path(&shell).as_deref(), Some("/plain"));
    }

    #[test]
    fn a_program_that_hangs_or_fails_is_given_up() {
        let start = Instant::now();
        for script in ["exec sleep 30", "exec >&-; exec sleep 30"] {
            let error = said_within(Command::new("sh").args(["-c", script]), Duration::from_millis(200)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        }
        assert!(start.elapsed() < Duration::from_secs(20));
        assert!(said_within(Command::new("sh").args(["-c", "echo no; exit 3"]), QUESTION_LIMIT).is_err());
        let long = said_within(Command::new("sh").args(["-c", "yes | head -c 300000"]), Duration::from_secs(20));
        assert_eq!(long.unwrap().len(), 300_000);
    }

    #[test]
    fn the_language_of_the_system_is_written_down_once() {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(&place.path().join("home"));
        let defaults = place.path().join("defaults");
        let language = || Settings::load(&home).unwrap().language;
        fake::program(&defaults, "#!/bin/sh\nexit 1\n");
        remember_language(&home, Lang::En, &defaults);
        assert_eq!(language(), None);
        fake::program(&defaults, "#!/bin/sh\n[ \"$*\" = 'read -g AppleLocale' ] && echo pt_BR\n");
        remember_language(&home, Lang::En, &defaults);
        assert_eq!(language(), Some(Lang::Pt));
        fake::program(&defaults, "#!/bin/sh\necho en_US\n");
        remember_language(&home, Lang::En, &defaults);
        assert_eq!(language(), Some(Lang::Pt), "what the owner chose stays");

        fs::remove_file(home.settings()).unwrap();
        fs::create_dir(home.folder().join(format!("config.toml.{}.tmp", std::process::id()))).unwrap();
        fake::program(&defaults, "#!/bin/sh\necho pt_BR\n");
        remember_language(&home, Lang::En, &defaults);
        assert_eq!(language(), None, "the file could not be written");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_accepts_the_description() {
        let place = tempfile::tempdir().unwrap();
        let file = place.path().join("io.test.plist");
        fs::write(&file, plist("io.test", &strange_home(), false, "/a&b:/usr/bin").unwrap()).unwrap();
        let output = Command::new("/usr/bin/plutil").arg("-lint").arg(&file).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    }

    /// The program that `cargo test --workspace` or `cargo build` leaves above the tests.
    #[cfg(target_os = "macos")]
    fn built_program() -> PathBuf {
        let test = env::current_exe().unwrap();
        let found = test.ancestors().map(|folder| folder.join(COMMAND)).find(|path| path.is_file());
        found.expect("run `cargo build -p powercrew` first")
    }

    /// Loads a real service under another name, with a folder and a file of its own.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "it needs somebody logged in at the screen of a Mac"]
    fn macos_starts_restarts_and_forgets_the_real_service() {
        struct Cleanup<'a>(Agent<'a>);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.0.remove();
            }
        }

        let place = tempfile::tempdir().unwrap();
        let home = Home::at(&place.path().join("home"));
        home.create().unwrap();
        fs::create_dir(home.bin()).unwrap();
        std::os::unix::fs::symlink(built_program(), home.bin().join(COMMAND)).unwrap();
        let label = format!("{SERVICE}.test-{}", std::process::id());
        let plist = place.path().join(format!("{label}.plist"));
        let agent = Cleanup(Agent { label, plist, ..Agent::of(&home, Lang::En).unwrap() });
        let agent = &agent.0;

        let greeting = agent.install("/usr/bin:/bin").unwrap();
        assert_eq!((greeting.version.as_str(), greeting.mode.as_str()), (env!("CARGO_PKG_VERSION"), "observe"));
        let first = agent.loaded_by_us().unwrap().pid;
        assert!(first.is_some() && agent.is_installed());

        agent.restart().unwrap();
        let second = agent.loaded_by_us().unwrap().pid;
        assert!(second.is_some() && second != first, "{first:?} {second:?}");

        assert!(agent.stop().unwrap());
        assert!(agent.loaded().is_none() && greet(&home).is_err());
        agent.start().unwrap();

        agent.install("/usr/bin:/bin").unwrap();
        agent.remove().unwrap();
        assert!(agent.loaded().is_none() && !agent.plist.exists() && greet(&home).is_err());
    }
}
