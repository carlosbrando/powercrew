//! The settings of this machine (`~/.powercrew/config.toml`) and of a project (`powercrew.toml`).

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::{fs, io};

use anyhow::{Context, Result, anyhow, bail};
use powercrew_core::governor::{Limits, Mode};
use powercrew_core::kinds::{KindSettings, Kinds};
use powercrew_core::units::{Size, Span, Unreadable};
use powercrew_core::{Millis, SECOND};
use serde::Deserialize;

use crate::paths::{Home, name_of, write_atomically};
use crate::text::{self, Lang, plain};

/// The file a project uses to declare its own heavy commands.
pub const PROJECT_FILE: &str = "powercrew.toml";
/// Nobody writes this much by hand. What it asks for travels in one message, which has a limit too.
const LARGEST_PROJECT_FILE: u64 = 64 << 10;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub mode: Mode,
    pub language: Option<Lang>,
    /// Keep the computer awake while it is plugged in.
    pub keep_awake: bool,
    pub limits: LimitSettings,
    pub waits: Waits,
    pub kinds: BTreeMap<String, KindSettings>,
    #[cfg(feature = "crew")]
    pub crew: CrewSettings,
    /// The file has a mistake, so these are the starting settings.
    #[serde(skip)]
    pub broken: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: Mode::default(),
            language: None,
            keep_awake: true,
            limits: LimitSettings::default(),
            waits: Waits::default(),
            kinds: BTreeMap::new(),
            #[cfg(feature = "crew")]
            crew: CrewSettings::default(),
            broken: false,
        }
    }
}

/// Agents that carry out what is asked for on the phone.
#[cfg(feature = "crew")]
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CrewSettings {
    pub on: bool,
    /// How many agents work at once. Without it, what suits this computer.
    pub rounds: Option<usize>,
    /// Where the clones and the folders of the requests are. `~/` is the home of the owner.
    pub folder: PathBuf,
    /// The port on this computer that Tailscale brings the phone to.
    pub port: u16,
    /// What the phone calls this computer, such as `https://mac.example.ts.net`. Written by `powercrew phone`.
    pub address: Option<String>,
    /// Another agent reads each change.
    pub review: bool,
    /// Hours without notices, such as `["23:00", "08:00"]`.
    pub quiet: Option<[String; 2]>,
}

#[cfg(feature = "crew")]
impl Default for CrewSettings {
    fn default() -> Self {
        CrewSettings {
            on: false,
            rounds: None,
            folder: "~/Powercrew".into(),
            port: 7717,
            address: None,
            review: true,
            quiet: None,
        }
    }
}

/// What to change in the limits that suit this machine.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct LimitSettings {
    pub slack: Option<Size>,
    pub tight_slack: Option<Size>,
    pub disk_floor: Option<Size>,
    pub agents: Option<u32>,
    pub capacity: BTreeMap<String, u32>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Waits {
    /// How long a job waits for the service to come back before it goes on without it.
    pub service: Span,
    /// How long a command started by an agent waits in line before it answers "try again later". Agents give up on
    /// commands that take minutes to say something.
    pub agent: Span,
}

impl Default for Waits {
    fn default() -> Self {
        Waits { service: Span(10 * SECOND), agent: Span(90 * SECOND) }
    }
}

impl Waits {
    pub fn service(&self) -> Millis {
        self.service.0
    }

    pub fn agent(&self) -> Millis {
        self.agent.0
    }
}

impl Settings {
    pub fn load(home: &Home) -> Result<Settings> {
        let path = home.settings();
        let text = read(&path)?;
        let lang = Lang::choose(language_in(&text));
        let settings: Settings =
            toml::from_str(&text).map_err(|error| mistake(lang, &path, &text, error.span(), error.message()))?;
        check_names(lang, &path, &settings.kinds)?;
        Ok(settings)
    }

    /// The settings, or the starting ones with a complaint. A typo must never stop somebody's work.
    pub fn load_or_default(home: &Home) -> Settings {
        Settings::load(home).unwrap_or_else(|error| {
            let settings = Settings::starting(home);
            let for_now = settings.lang().pick(
                "until it is fixed, a service that is running keeps what it had, and one that starts now only observes",
                "até ser consertado, o serviço que já está rodando continua com o que tinha, e um que ligar agora só \
                 observa",
            );
            text::say(format!("{error:#}; {for_now}"));
            settings
        })
    }

    /// What counts when the file cannot be used.
    pub fn starting(home: &Home) -> Settings {
        Settings { broken: true, language: chosen_language(home), ..Settings::default() }
    }

    /// Whether every file that counts in this folder could be read.
    pub fn were_read(&self, folder: &Path) -> bool {
        !self.broken && project_file(folder).is_none_or(|path| project_kinds(self.lang(), &path).is_ok())
    }

    fn lang(&self) -> Lang {
        Lang::choose(self.language)
    }

    pub fn limits(&self, ram: u64, disk_total: u64) -> Limits {
        let mut limits = Limits::for_machine(ram, disk_total);
        if let Some(Size(slack)) = self.limits.slack {
            limits.slack = slack;
            limits.tight_slack = slack / 2;
        }
        if let Some(Size(slack)) = self.limits.tight_slack {
            limits.tight_slack = slack;
        }
        if let Some(Size(floor)) = self.limits.disk_floor {
            limits.disk_floor = floor;
        }
        limits.agents = self.limits.agents;
        limits.capacity.extend(self.limits.capacity.clone());
        limits
    }

    /// The kinds this machine knows, without those of any project.
    pub fn kinds(&self) -> Kinds {
        let mut kinds = Kinds::default();
        for (name, settings) in &self.kinds {
            kinds.apply(name, settings);
        }
        kinds
    }

    /// The kinds as seen from a folder: the project may add commands and figures, and this machine has the last word.
    pub fn kinds_in(&self, folder: &Path) -> Kinds {
        let mut kinds = Kinds::default();
        if let Some(path) = project_file(folder) {
            match project_kinds(self.lang(), &path) {
                Ok(project) => project.iter().for_each(|(name, settings)| kinds.apply(name, settings)),
                Err(error) => text::say(format!("{error:#}")),
            }
        }
        for (name, settings) in &self.kinds {
            kinds.apply(name, settings);
        }
        kinds
    }
}

/// The language of the owner, for what is said before the settings were read or about them.
pub fn language(home: &Home) -> Lang {
    Lang::choose(chosen_language(home))
}

fn chosen_language(home: &Home) -> Option<Lang> {
    language_in(&read(&home.settings()).ok()?)
}

/// The text of the file, which is empty when there is none.
fn read(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        other => other.with_context(|| cannot_read(Lang::choose(None), &name_of(path))),
    }
}

fn cannot_read(lang: Lang, file: &str) -> String {
    lang.pick(format!("cannot read {file}"), format!("não deu para ler o {file}"))
}

/// The language that a file asks for, even when the rest of it cannot be read. The mistake is then said in it.
fn language_in(text: &str) -> Option<Lang> {
    let settings = text.lines().map_while(|line| (!line.trim_start().starts_with('[')).then_some(line));
    let mut values = settings.filter_map(|line| line.trim().strip_prefix("language")?.trim_start().strip_prefix('='));
    values.find_map(|value| match value.trim_start().get(1..3)? {
        "pt" => Some(Lang::Pt),
        "en" => Some(Lang::En),
        _ => None,
    })
}

fn project_file(folder: &Path) -> Option<PathBuf> {
    folder.ancestors().map(|folder| folder.join(PROJECT_FILE)).find(|path| path.is_file())
}

fn project_kinds(lang: Lang, path: &Path) -> Result<BTreeMap<String, KindSettings>> {
    // Other parts of the file belong to other features, so they are not judged here.
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        kinds: BTreeMap<String, KindSettings>,
    }
    if fs::metadata(path).is_ok_and(|file| file.len() > LARGEST_PROJECT_FILE) {
        let limit = LARGEST_PROJECT_FILE >> 10;
        bail!(lang.pick(
            format!("{PROJECT_FILE} is larger than {limit} KB, so it was not read"),
            format!("o {PROJECT_FILE} passa de {limit} KB, então não foi lido"),
        ));
    }
    let text = fs::read_to_string(path).with_context(|| cannot_read(lang, PROJECT_FILE))?;
    let file: File =
        toml::from_str(&text).map_err(|error| mistake(lang, path, &text, error.span(), error.message()))?;
    check_names(lang, path, &file.kinds)?;
    Ok(file.kinds)
}

/// Where the mistake is, what to write there and what the parser says about it. The line itself is not repeated: it
/// can be private, and in a project it can hold orders for the terminal.
fn mistake(lang: Lang, path: &Path, text: &str, span: Option<Range<usize>>, message: &str) -> anyhow::Error {
    let before = text.as_bytes().iter().take(span.map_or(0, |span| span.start));
    let line = 1 + before.filter(|byte| **byte == b'\n').count();
    let (file, correction) = (name_of(path), correction(lang, &plain(message)));
    anyhow!(lang.pick(
        format!("{file} has a mistake in line {line}: {correction}"),
        format!("o {file} tem um erro na linha {line}: {correction}"),
    ))
}

/// What to do about a mistake, followed by the words of the parser, which only knows English.
fn correction(lang: Lang, message: &str) -> String {
    if let Some(wrong) = [Unreadable::Size, Unreadable::Duration].into_iter().find(|wrong| message == wrong.to_string())
    {
        return text::unreadable(lang, wrong).to_owned();
    }
    if message.starts_with("unknown ")
        && let Some((unknown, accepted)) = message.split_once(", expected ")
    {
        let accepted = accepted.trim_start_matches("one of ").replace(" or ", lang.pick(" or ", " ou "));
        return format!("{} {accepted} ({unknown})", lang.pick("this can only be", "aqui só vale"));
    }
    let what_to_do = match message {
        "duplicate key" => lang.pick("this was already written above", "isto já foi escrito mais acima"),
        _ if message.starts_with("string values must be quoted") => {
            lang.pick("the value has to be between quotes, like \"8GB\"", "o valor precisa de aspas, como \"8GB\"")
        }
        // What the parser says about every word that starts with a `t` or an `f`.
        _ if message.starts_with("invalid boolean") => lang.pick(
            "a word has to be between quotes, and only true and false go without",
            "uma palavra precisa de aspas, e só true e false ficam sem",
        ),
        _ if message.ends_with("expected a boolean") => {
            lang.pick("this has to be true or false, without quotes", "aqui só vale true ou false, sem aspas")
        }
        _ if message.ends_with("expected u32") => {
            lang.pick("this has to be a whole number, without quotes", "aqui vai um número inteiro, sem aspas")
        }
        _ => lang.pick("check the quotes, the `=` and the brackets", "confira as aspas, o `=` e os colchetes"),
    };
    format!("{what_to_do} ({message})")
}

/// These names are shown on terminals and written to the database.
fn check_names(lang: Lang, path: &Path, kinds: &BTreeMap<String, KindSettings>) -> Result<()> {
    let is_good = |name: &str| !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "-_.@".contains(c));
    let needs = kinds.values().filter_map(|kind| kind.needs.as_ref()).flatten();
    match kinds.keys().chain(needs).find(|name| !is_good(name)) {
        Some(name) => {
            let (file, name) = (name_of(path), plain(name));
            bail!(lang.pick(
                format!("{file} has a mistake: the name `{name}` can only have letters, digits, `-`, `_`, `.` and `@`"),
                format!("o {file} tem um erro: o nome `{name}` só pode ter letras, números, `-`, `_`, `.` e `@`"),
            ))
        }
        None => Ok(()),
    }
}

/// Changes one setting and leaves the rest of the file, comments included, as it is.
pub fn change(home: &Home, key: &str, value: impl Into<toml_edit::Value>) -> Result<()> {
    home.create()?;
    let path = home.settings();
    let text = read(&path)?;
    let lang = Lang::choose(language_in(&text));
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error: toml_edit::TomlError| mistake(lang, &path, &text, error.span(), error.message()))?;
    let mut value = value.into();
    match document.get_mut(key).and_then(toml_edit::Item::as_value_mut) {
        Some(old) => {
            // The comment at the end of the line belongs to the value.
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None => document[key] = toml_edit::value(value),
    }
    write_atomically(&path, &document.to_string())
        .with_context(|| format!("{} {}", lang.pick("cannot write", "não deu para escrever o"), name_of(&path)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use powercrew_core::units::GB;

    fn home() -> (tempfile::TempDir, Home) {
        let place = tempfile::tempdir().unwrap();
        let home = Home::at(place.path());
        (place, home)
    }

    #[test]
    fn without_a_file_it_only_observes() {
        let (_place, home) = home();
        let settings = Settings::load(&home).unwrap();
        assert_eq!(settings, Settings::default());
        assert_eq!(settings.mode, Mode::Observe);
    }

    #[test]
    fn a_full_file_is_read() {
        let (_place, home) = home();
        let text = "mode = \"full\"\nlanguage = \"pt\"\nkeep_awake = false\n\
            [limits]\nslack = \"6GB\"\nagents = 4\ncapacity = { unity = 2 }\n\
            [waits]\nservice = \"2s\"\nagent = 30\n\
            [kinds.unity]\nmemory = \"10GB\"\n";
        fs::write(home.settings(), text).unwrap();
        let settings = Settings::load(&home).unwrap();
        assert_eq!((settings.mode, settings.language, settings.keep_awake), (Mode::Full, Some(Lang::Pt), false));
        assert_eq!((settings.waits.service(), settings.waits.agent()), (2_000, 30_000));
        let limits = settings.limits(64 * GB, 1000 * GB);
        assert_eq!((limits.slack, limits.tight_slack, limits.agents), (6 * GB, 3 * GB, Some(4)));
        assert_eq!(limits.capacity["unity"], 2);
        assert_eq!(settings.kinds().get("unity").memory, 10 * GB);
    }

    #[test]
    fn a_mistake_names_the_file_and_never_stops_the_work() {
        let (_place, home) = home();
        fs::write(home.settings(), "mdoe = \"full\"").unwrap();
        assert!(format!("{:#}", Settings::load(&home).unwrap_err()).contains("config.toml"));
        assert_eq!(Settings::load_or_default(&home), Settings { broken: true, ..Settings::default() });
    }

    #[test]
    fn a_mistake_is_said_by_its_line_and_never_repeated() {
        let (_place, home) = home();
        let said = |text: &str| {
            fs::write(home.settings(), text).unwrap();
            let read = format!("{:#}", Settings::load(&home).unwrap_err());
            assert!(!read.contains(['\n', '\u{1b}']) && !read.contains("secret"), "{read}");
            assert!(read.starts_with("config.toml has a mistake"), "the folder is not shown: {read}");
            read
        };
        let unfinished = "keep_awake = true\n\nlanguage = \"secret \u{1b}[2J";
        assert!(said(unfinished).contains("in line 3: "), "{}", said(unfinished));
        let change = format!("{:#}", change(&home, "mode", "off").unwrap_err());
        assert!(change.starts_with("config.toml has a mistake in line 3: ") && !change.contains("secret"), "{change}");
        let unknown = said("\n\"\\u001b[2J\" = 1");
        assert!(unknown.contains("in line 2: ") && unknown.contains("(unknown field `?[2J`)"), "{unknown}");
        assert!(said("mode = \"off\"\n[kinds.x]\nmemory = \"8 cats\"").contains("in line 3: "));
    }

    #[test]
    fn a_mistake_is_said_in_the_language_of_the_file() {
        let (_place, home) = home();
        fs::write(home.settings(), "# mine\nlanguage = \"pt\" # sim\nmode = full\n[limits]\n").unwrap();
        let said = format!("{:#}", Settings::load(&home).unwrap_err());
        assert!(said.starts_with("o config.toml tem um erro na linha 3: "), "{said}");
        assert_eq!(Settings::load_or_default(&home).language, Some(Lang::Pt));
        for (text, language) in [
            ("language='en'\nx", Some(Lang::En)),
            ("language = \"", None),
            ("[x]\nlanguage = \"pt\"", None),
            ("language = çé", None),
            ("languages = \"pt\"", None),
        ] {
            assert_eq!(language_in(text), language, "{text}");
        }
    }

    /// What to write comes before the words of the parser, which are always in English.
    #[test]
    fn a_mistake_says_what_to_write_in_its_place() {
        let (_place, home) = home();
        for (text, portuguese) in [
            ("mode = \"fila\"", "aqui só vale `off`, `observe`, `queue`, `full` (unknown variant `fila`)"),
            ("mode = full", "uma palavra precisa de aspas, e só true e false ficam sem (invalid boolean"),
            ("limits.slack = 8GB", "o valor precisa de aspas, como \"8GB\" (string values must be quoted"),
            ("keep_awake = \"sim\"", "aqui só vale true ou false, sem aspas (invalid type"),
            ("limits.agents = \"6\"", "aqui vai um número inteiro, sem aspas (invalid type"),
            ("limits.slack = \"10 gigas\"", "isto não é um tamanho; escreva como \"8GB\" ou \"512MB\""),
            ("limits.slack = true", "isto não é um tamanho; escreva como \"8GB\" ou \"512MB\""),
            ("waits.agent = \"já\"", "isto não é um tempo; escreva como \"90s\" ou \"10m\""),
            ("language = \"en\"", "isto já foi escrito mais acima (duplicate key)"),
            ("[limits", "confira as aspas, o `=` e os colchetes (unclosed table, expected `]`)"),
        ] {
            fs::write(home.settings(), format!("language = \"pt\"\n{text}")).unwrap();
            let said = format!("{:#}", Settings::load(&home).unwrap_err());
            assert!(said.starts_with("o config.toml tem um erro na linha 2: "), "{text}: {said}");
            assert!(said.contains(portuguese), "{text}: {said}");
        }
        assert_eq!(
            correction(Lang::Pt, "unknown variant `fr`, expected `en` or `pt`"),
            "aqui só vale `en` ou `pt` (unknown variant `fr`)"
        );
    }

    #[test]
    fn names_that_could_do_more_than_name_something_are_refused() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join(PROJECT_FILE);
        let read = |text: &str| {
            fs::write(&path, text).unwrap();
            project_kinds(Lang::En, &path).map_err(|error| format!("{error:#}"))
        };
        for wrong in
            ["[kinds.\"\\u001b[2Jx\"]", "[kinds.\"a b\"]", "[kinds.\"\"]", "[kinds.x]\nneeds = [\"gpu\", \"\\u0007\"]"]
        {
            let error = read(wrong).unwrap_err();
            assert!(error.starts_with("powercrew.toml has a mistake: the name `"), "{error}");
            assert!(!error.contains(char::is_control), "{error}");
        }
        let kinds = read("[kinds.\"bake-2_a.b\"]\nneeds = [\"unity@project\", \"câmera\"]").unwrap();
        assert_eq!(kinds.len(), 1);
    }

    #[test]
    fn a_project_file_that_is_too_large_is_left_out() {
        let (_place, home) = home();
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join(PROJECT_FILE);
        let text = |size: usize| format!("[kinds.bake]\nmemory = \"3GB\"\n#{}", "x".repeat(size));
        fs::write(&path, text(60 << 10)).unwrap();
        assert!(Settings::load(&home).unwrap().kinds_in(project.path()).contains("bake"));
        fs::write(&path, text(64 << 10)).unwrap();
        assert!(!Settings::load(&home).unwrap().kinds_in(project.path()).contains("bake"));
        assert_eq!(
            project_kinds(Lang::En, &path).unwrap_err().to_string(),
            "powercrew.toml is larger than 64 KB, so it was not read"
        );
    }

    #[test]
    fn changing_a_setting_keeps_the_comments() {
        let (_place, home) = home();
        fs::write(home.settings(), "# mine\nkeep_awake = false # at night\n\n[limits]\nagents = 2\n").unwrap();
        change(&home, "mode", "queue").unwrap();
        change(&home, "keep_awake", true).unwrap();
        let text = fs::read_to_string(home.settings()).unwrap();
        assert!(text.contains("# mine") && text.contains("# at night"), "{text}");
        let settings = Settings::load(&home).unwrap();
        assert_eq!((settings.mode, settings.keep_awake, settings.limits.agents), (Mode::Queue, true, Some(2)));
    }

    #[test]
    fn a_project_adds_its_commands_and_the_machine_has_the_last_word() {
        let (_place, home) = home();
        let project = tempfile::tempdir().unwrap();
        let inner = project.path().join("Assets/Art");
        fs::create_dir_all(&inner).unwrap();
        let text = "[game]\nname = \"One\"\n[kinds.bake]\ncommands = [\"tools/bake\"]\nmemory = \"3GB\"\n";
        fs::write(project.path().join(PROJECT_FILE), text).unwrap();
        fs::write(home.settings(), "[kinds.bake]\nmemory = \"5GB\"\n").unwrap();
        let kinds = Settings::load(&home).unwrap().kinds_in(&inner);
        assert_eq!(kinds.get("bake").memory, 5 * GB);
        assert_eq!(kinds.get("bake").commands, ["tools/bake"]);
    }

    #[cfg(feature = "crew")]
    #[test]
    fn the_crew_is_off_until_somebody_turns_it_on() {
        let (_place, home) = home();
        assert!(!Settings::load(&home).unwrap().crew.on);
        let text = "[crew]\non = true\nrounds = 4\nfolder = \"/games\"\nquiet = [\"23:00\", \"08:00\"]\n";
        fs::write(home.settings(), text).unwrap();
        let crew = Settings::load(&home).unwrap().crew;
        assert_eq!((crew.on, crew.rounds, crew.port, crew.review), (true, Some(4), 7717, true));
        assert_eq!((crew.folder, crew.quiet), ("/games".into(), Some(["23:00".to_owned(), "08:00".to_owned()])));
    }
}
