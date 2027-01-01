//! The tools that games are made with: found or not, and which version.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::outside::{self, Answer};
use super::{Check, Exam, Group};
use crate::text::Lang;

const GROUP: Group = Group::Tools;

/// The variables that would answer for the account in use instead of the saved one, and the secrets of the person.
/// No program that is asked something here gets them.
pub const KEYS: [&str; 7] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "CODEX_ACCESS_TOKEN",
];

struct Tool {
    id: &'static str,
    /// What people call it.
    title: &'static str,
    program: &'static str,
    asks: &'static [&'static str],
}

/// Where a program is, and whether a new terminal finds it by its name.
pub struct Place {
    pub path: PathBuf,
    in_shell: bool,
}

/// Finds the real program, not the link that Powercrew puts in front of it.
pub fn locate(exam: &Exam, program: &str) -> Option<Place> {
    let shims = exam.home.shims();
    let path: Vec<PathBuf> =
        exam.login().map(|login| login.path.iter().filter(|folder| **folder != shims).cloned().collect())?;
    if let Some(path) = outside::find(program, &path) {
        return Some(Place { path, in_shell: true });
    }
    outside::find(program, &exam.places.usual).map(|path| Place { path, in_shell: false })
}

/// Asks a tool something, with the `PATH` of a new terminal: some tools are scripts that need another program.
pub fn ask_tool(exam: &Exam, program: &Path, args: &[&str]) -> Answer {
    let mut command = Command::new(program);
    if let Some(path) = exam.login().and_then(|login| std::env::join_paths(&login.path).ok()) {
        command.env("PATH", path);
    }
    KEYS.iter().for_each(|key| {
        command.env_remove(key);
    });
    // Asking for a version must not install one.
    exam.ask(command.args(args).env("RUSTUP_AUTO_INSTALL", "0"))
}

fn missing(lang: Lang, id: &'static str, title: &str) -> Check {
    let said = match lang {
        Lang::En => format!("{title}: not found. That is fine if you do not use it."),
        Lang::Pt => format!("{title}: não encontrado. Tudo bem se você não usa."),
    };
    Check::not_checked(GROUP, id, said)
}

fn found(lang: Lang, id: &'static str, title: &str, version: Option<&str>) -> Check {
    let said = match (version, lang) {
        (Some(version), _) => format!("{title} {version}."),
        (None, Lang::En) => format!("{title}: found. It does not say which version it is."),
        (None, Lang::Pt) => format!("{title}: encontrado. Ele não diz a versão."),
    };
    Check::ok(GROUP, id, said)
}

/// A tool that is there and does not work.
fn sick(lang: Lang, id: &'static str, title: &str, answer: &Answer, by_hand: &str) -> Check {
    let said = match (answer, lang) {
        (Answer::Silent, Lang::En) => format!("{title}: found, but it did not answer in a few seconds."),
        (Answer::Silent, Lang::Pt) => format!("{title}: encontrado, mas não respondeu em alguns segundos."),
        (_, Lang::En) => format!("{title}: found, but it does not start."),
        (_, Lang::Pt) => format!("{title}: encontrado, mas não funciona."),
    };
    let fix = match lang {
        Lang::En => format!("Run `{by_hand}` in the Terminal and read what it says."),
        Lang::Pt => format!("Rode `{by_hand}` no Terminal e veja o que ele diz."),
    };
    Check::attention(GROUP, id, said, fix)
}

fn check(exam: &Exam, tool: &Tool) -> Check {
    let lang = exam.lang;
    let Tool { id, title, program, asks } = *tool;
    let Some(place) = locate(exam, program) else { return missing(lang, id, title) };
    let answer = ask_tool(exam, &place.path, asks);
    let Some(text) = answer.text() else {
        return sick(lang, id, title, &answer, &format!("{program} {}", asks.join(" ")));
    };
    if place.in_shell {
        return found(lang, id, title, outside::version(text));
    }
    let folder = exam.show(place.path.parent().unwrap_or(&place.path));
    let said = match lang {
        Lang::En => format!("{title}: installed, but a new shell does not find it, and neither do agents."),
        Lang::Pt => format!("{title}: instalado, mas um terminal novo não encontra, e os agentes também não."),
    };
    let fix = match lang {
        Lang::En => format!("Put its folder, `{folder}`, in the PATH of your shell."),
        Lang::Pt => format!("Coloque a pasta dele, `{folder}`, no PATH do seu terminal."),
    };
    Check::attention(GROUP, id, said, fix)
}

/// Only speaks up when the shell is what is wrong, because every other line depends on it.
pub fn shell(exam: &Exam) -> Option<Check> {
    if exam.login().is_some() {
        return None;
    }
    let lang = exam.lang;
    let said = lang.pick(
        "A new shell takes too long to open or fails, so the tools could not be looked up.",
        "Um terminal novo demora demais para abrir ou dá erro, então não deu para procurar as ferramentas.",
    );
    let files = match exam.places.shell.file_name().and_then(|name| name.to_str()) {
        Some("zsh") => "`~/.zprofile`, `~/.zshenv`",
        Some("fish") => "`~/.config/fish`",
        _ => "`~/.bash_profile`, `~/.profile`",
    };
    let fix = match lang {
        Lang::En => format!(
            "Open a new Terminal window and see what it says. The cause is in what the shell reads first: {files}."
        ),
        Lang::Pt => format!(
            "Abra uma janela nova do Terminal e veja o que aparece. A causa está no que ele lê primeiro: {files}."
        ),
    };
    Some(Check::attention(GROUP, "tools.shell", said, fix))
}

fn plain_tool(exam: &Exam, tool: &Tool) -> Option<Check> {
    exam.login()?;
    Some(check(exam, tool))
}

pub fn unity(exam: &Exam) -> Option<Check> {
    let title = exam.lang.pick("Unity command line tool", "Comando `unity`");
    plain_tool(exam, &Tool { id: "tools.unity", title, program: "unity", asks: &["--version"] })
}

pub fn dotnet(exam: &Exam) -> Option<Check> {
    // `--version` starts the SDK, which prepares things in the person's folder the first time. This does not.
    plain_tool(exam, &Tool { id: "tools.dotnet", title: ".NET", program: "dotnet", asks: &["--list-sdks"] })
}

pub fn cargo(exam: &Exam) -> Option<Check> {
    plain_tool(exam, &Tool { id: "tools.cargo", title: "Cargo (Rust)", program: "cargo", asks: &["--version"] })
}

pub fn git_lfs(exam: &Exam) -> Option<Check> {
    plain_tool(exam, &Tool { id: "tools.git_lfs", title: "Git LFS", program: "git-lfs", asks: &["--version"] })
}

pub fn ffmpeg(exam: &Exam) -> Option<Check> {
    plain_tool(exam, &Tool { id: "tools.ffmpeg", title: "FFmpeg", program: "ffmpeg", asks: &["-version"] })
}

pub fn claude(exam: &Exam) -> Option<Check> {
    plain_tool(exam, &Tool { id: "tools.claude", title: "Claude Code", program: "claude", asks: &["--version"] })
}

pub fn codex(exam: &Exam) -> Option<Check> {
    plain_tool(exam, &Tool { id: "tools.codex", title: "Codex", program: "codex", asks: &["--version"] })
}

/// The folder of the developer tools in use.
fn developer_folder(exam: &Exam) -> Option<PathBuf> {
    let answer = exam.ask_system("xcode-select", &["-p"])?;
    let line = answer.text()?.lines().next()?.trim();
    line.starts_with('/').then(|| PathBuf::from(line))
}

/// Without developer tools, the `git` and the `xcodebuild` of macOS are empty: all they do is open a window that offers
/// to install them, and a check must not do that.
fn has_empty_tools(exam: &Exam) -> bool {
    outside::find("xcode-select", &exam.places.system).is_some() && developer_folder(exam).is_none()
}

pub fn git(exam: &Exam) -> Option<Check> {
    let tool = Tool { id: "tools.git", title: "Git", program: "git", asks: &["--version"] };
    exam.login()?;
    let from_system = locate(exam, "git")
        .is_some_and(|place| exam.places.system.iter().any(|folder| place.path.parent() == Some(folder)));
    if from_system && has_empty_tools(exam) {
        return Some(missing(exam.lang, tool.id, tool.title));
    }
    Some(check(exam, &tool))
}

pub fn xcode(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "tools.xcode");
    let app = exam.places.applications.join("Xcode.app");
    let Some(folder) = developer_folder(exam) else {
        return Some(if app.is_dir() { not_chosen(lang) } else { missing(lang, id, "Xcode") });
    };
    if folder.ends_with("CommandLineTools") {
        if app.is_dir() {
            return Some(not_chosen(lang));
        }
        let said = lang.pick(
            "Xcode: only its small command line part is installed. iPhone builds need the whole Xcode, from the App Store.",
            "Xcode: só a parte pequena, de linha de comando, está instalada. Build de iPhone precisa do Xcode inteiro, \
             da App Store.",
        );
        return Some(Check::not_checked(GROUP, id, said));
    }
    let version = exam.ask_system("xcodebuild", &["-version"])?;
    let Some(text) = version.text() else {
        return Some(sick(lang, id, "Xcode", &version, "xcodebuild -version"));
    };
    if let Some(Answer::Said { code, .. }) = exam.ask_system("xcodebuild", &["-license", "check"])
        && code != Some(0)
    {
        let said = lang.pick(
            "Xcode: its licence was not accepted yet, so builds stop.",
            "Xcode: a licença ainda não foi aceita, então os builds param.",
        );
        let fix = lang.pick(
            "Run `sudo xcodebuild -license accept` in the Terminal. It asks for the password of the Mac.",
            "Rode `sudo xcodebuild -license accept` no Terminal. Ele pede a senha do Mac.",
        );
        return Some(Check::attention(GROUP, id, said, fix));
    }
    Some(found(lang, id, "Xcode", outside::version(text)))
}

fn not_chosen(lang: Lang) -> Check {
    let said = lang.pick(
        "Xcode: installed, but the Mac is not using it for builds.",
        "Xcode: instalado, mas o Mac não está usando ele para os builds.",
    );
    let fix = lang.pick(
        "Run `sudo xcode-select -s /Applications/Xcode.app` in the Terminal. It asks for the password of the Mac.",
        "Rode `sudo xcode-select -s /Applications/Xcode.app` no Terminal. Ele pede a senha do Mac.",
    );
    Check::attention(GROUP, "tools.xcode", said, fix)
}

pub fn editors(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "tools.unity_editors");
    let folder = exam.places.applications.join("Unity/Hub/Editor");
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut versions: Vec<String> = entries
        .filter(|entry| entry.path().join("Unity.app").is_dir())
        .filter_map(|entry| outside::version(entry.file_name().to_str()?).map(str::to_owned))
        .collect();
    versions.sort();
    if versions.is_empty() {
        return Some(missing(lang, id, lang.pick("Unity Editor", "Editor do Unity")));
    }
    let said = match lang {
        Lang::En => format!("Unity Editor: {}.", versions.join(", ")),
        Lang::Pt => format!("Editor do Unity: {}.", versions.join(", ")),
    };
    Some(Check::ok(GROUP, id, said))
}

pub fn blender(exam: &Exam) -> Option<Check> {
    let (lang, id) = (exam.lang, "tools.blender");
    // Its application is not in the `PATH`, and whoever uses it knows where it is.
    let app = exam.places.applications.join("Blender.app/Contents/MacOS/Blender");
    let path = locate(exam, "blender").map(|place| place.path).or_else(|| outside::is_program(&app).then_some(app));
    let Some(path) = path else { return Some(missing(lang, id, "Blender")) };
    let answer = ask_tool(exam, &path, &["--version"]);
    Some(match answer.text() {
        Some(text) => found(lang, id, "Blender", outside::version(text)),
        None => sick(lang, id, "Blender", &answer, "blender --version"),
    })
}
