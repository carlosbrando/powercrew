//! One more phone: a code that works once, and `powercrew phone`, which shows it.

use std::io::{self, BufRead, IsTerminal, Write};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use fast_qr::QRBuilder;
use hyper::StatusCode;
use powercrew_core::crew::tools::{FromCrew, Order, ToCrew};
use powercrew_core::proto::{ToClient, ToService};
use ring::rand::{SecureRandom, SystemRandom};
use toml_edit::DocumentMut;

use super::authority;
use super::tailscale::{Name, Route, Tailscale};
use crate::client;
use crate::paths::{Home, write_atomically};
use crate::settings::{self, Settings};
use crate::text::Lang;

const LIVES: Duration = Duration::from_secs(10 * 60);
const TRIES: u32 = 5;
/// Nothing that looks like something else, because somebody may have to type it.
const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// The doors that Tailscale has for HTTPS. The first one does not show in the address.
const DOORS: [u16; 2] = [443, 8443];

/// The code that counts at this moment, if there is one. It lives for ten minutes, for one phone and for five tries, and
/// is never written down.
#[derive(Default)]
pub struct Codes(Mutex<Option<Code>>);

struct Code {
    letters: String,
    /// By the clock on the wall, which goes on while the computer sleeps.
    made: SystemTime,
    tries: u32,
}

impl Codes {
    /// Makes one and forgets the one from before.
    pub fn new_code(&self) -> String {
        let mut random = [0; 12];
        SystemRandom::new().fill(&mut random).expect("the system has random numbers");
        let letters: String = random.iter().map(|byte| LETTERS[usize::from(byte % 32)] as char).collect();
        let shown = format!("{}-{}-{}", &letters[..4], &letters[4..8], &letters[8..]);
        let code = Code { letters, made: SystemTime::now(), tries: TRIES };
        *self.0.lock().expect("nobody panics while holding it") = Some(code);
        shown
    }

    /// Whether this is the code. Uses up a try, or the code.
    pub fn take(&self, code: &str) -> bool {
        self.take_at(code, SystemTime::now())
    }

    fn take_at(&self, said: &str, now: SystemTime) -> bool {
        let mut code = self.0.lock().expect("nobody panics while holding it");
        let Some(mut real) = code.take() else { return false };
        // A clock that was set back gives an error, and the code is over too.
        if now.duration_since(real.made).is_ok_and(|age| age < LIVES) {
            let said: String = said.chars().filter(|c| !" -".contains(*c)).map(|c| c.to_ascii_uppercase()).collect();
            if said == real.letters {
                return true;
            }
            real.tries -= 1;
            *code = (real.tries > 0).then_some(real);
        }
        false
    }
}

/// What the owner reads on the phone when the door did not let something in.
pub fn refused(lang: Lang, status: StatusCode) -> &'static str {
    match status {
        StatusCode::UNAUTHORIZED => lang.pick(
            "This Mac does not know this phone yet. On the Mac, run `powercrew phone`.",
            "Este Mac ainda não conhece este celular. No Mac, rode `powercrew phone`.",
        ),
        StatusCode::CONFLICT => lang.pick(
            "This code does not count any more. On the Mac, run `powercrew phone` again.",
            "Este código não vale mais. No Mac, rode `powercrew phone` de novo.",
        ),
        StatusCode::NOT_FOUND => lang.pick("This is not there any more.", "Isto não está mais aqui."),
        StatusCode::PAYLOAD_TOO_LARGE => lang.pick("This is too large to send.", "Isto é grande demais para mandar."),
        StatusCode::UNSUPPORTED_MEDIA_TYPE => {
            lang.pick("Only JPEG and PNG pictures can be sent.", "Só dá para mandar fotos em JPEG ou PNG.")
        }
        StatusCode::REQUEST_TIMEOUT => {
            lang.pick("It took too long to arrive. Try again.", "Demorou demais para chegar. Tente de novo.")
        }
        StatusCode::SERVICE_UNAVAILABLE => lang.pick(
            "Tailscale shows this Mac to the whole internet, so Powercrew answers nobody. On the Mac, run \
             `powercrew phone`.",
            "O Tailscale está mostrando este Mac para a internet inteira, então o Powercrew não responde a ninguém. \
             No Mac, rode `powercrew phone`.",
        ),
        StatusCode::INTERNAL_SERVER_ERROR => lang
            .pick("The Mac could not do this now. Try again.", "O Mac não conseguiu fazer isto agora. Tente de novo."),
        _ => lang.pick(
            "The Mac did not understand this. Open the page again.",
            "O Mac não entendeu. Abra a página de novo.",
        ),
    }
}

/// `powercrew phone`: looks at Tailscale, says that the name of this computer becomes public and waits for a yes, opens the
/// way for the phone, writes the address to the settings and shows the QR code.
pub fn phone(home: &Home, lang: Lang) -> Result<i32> {
    let stdin = io::stdin();
    let person = stdin.is_terminal().then(|| stdin.lock());
    println!("{}", invite(home, lang, Tailscale::find(), person)?);
    Ok(0)
}

/// `person` is where somebody can answer, if anybody can. Returns what to show.
fn invite(home: &Home, lang: Lang, tailscale: Option<Tailscale>, person: Option<impl BufRead>) -> Result<String> {
    let crew = Settings::load(home)?.crew;
    if !crew.on {
        bail!(lang.pick(
            "The crew is off. Put `on = true` below `[crew]` in ~/.powercrew/config.toml and run `powercrew phone` again.",
            "A equipe está desligada. Ponha `on = true` abaixo de `[crew]` em ~/.powercrew/config.toml e rode \
             `powercrew phone` de novo.",
        ));
    }
    let tailscale = tailscale.with_context(|| {
        lang.pick(
            "Tailscale is missing. It lets the phone reach this Mac from anywhere, without opening anything to the \
             internet. Install it from tailscale.com/download, sign in with the same account on the Mac and on the \
             phone, and run `powercrew phone` again.",
            "Falta o Tailscale. É ele que deixa o celular falar com este Mac de qualquer lugar, sem abrir nada na \
             internet. Instale por tailscale.com/download, entre com a mesma conta no Mac e no celular, e rode \
             `powercrew phone` de novo.",
        )
    })?;
    let name = match tailscale.name() {
        Name::Is(name) => name,
        Name::NoHttps => bail!(lang.pick(
            "Turn on HTTPS once, at login.tailscale.com/admin/dns, at the end of the page. Then run `powercrew phone` again.",
            "Ligue o HTTPS uma vez, em login.tailscale.com/admin/dns, no fim da página. Depois rode `powercrew phone` \
             de novo.",
        )),
        Name::Off => bail!(lang.pick(
            "Tailscale is not connected. Open it, sign in and run `powercrew phone` again.",
            "O Tailscale não está conectado. Abra, entre na sua conta e rode `powercrew phone` de novo.",
        )),
    };
    let door = DOORS
        .into_iter()
        .find(|door| matches!(tailscale.route(&name, *door, crew.port), Some(Route::Free | Route::Ours)));
    let door = door.with_context(|| {
        lang.pick(
            "Other programs use the ports 443 and 8443 of Tailscale. `tailscale serve status` says which. Free one of \
             them and run `powercrew phone` again.",
            "Outros programas usam as portas 443 e 8443 do Tailscale. `tailscale serve status` diz quais. Libere uma \
             delas e rode `powercrew phone` de novo.",
        )
    })?;
    let address = if door == 443 { format!("https://{name}") } else { format!("https://{name}:{door}") };
    if crew.address.as_ref() != Some(&address) {
        confirm(lang, &address, door, person)?;
    }
    if !tailscale.open(&name, door, crew.port) {
        bail!(no_way(lang, door, crew.port));
    }
    if tailscale.is_public(crew.port) != Some(false) {
        bail!(lang.pick(
            "Tailscale shows this Mac to the whole internet, so Powercrew answers nobody. `tailscale funnel status` says \
             how. Turn it off and run `powercrew phone` again.",
            "O Tailscale está mostrando este Mac para a internet inteira, então o Powercrew não responde a ninguém. \
             `tailscale funnel status` diz como. Desligue e rode `powercrew phone` de novo.",
        ));
    }
    if crew.address.as_ref() != Some(&address) {
        write_address(home, lang, &address)?;
    }
    let question = ToService::Crew { ask: ToCrew::Owner { order: Order::PairPhone } };
    match client::ask(home, &question, Duration::from_secs(20)) {
        Ok(ToClient::Crew { answer: FromCrew::Phone { code } }) => show(lang, &format!("{address}/#/pair/{code}")),
        Ok(ToClient::Crew { answer: FromCrew::No { text } }) => bail!(text),
        Ok(_) => bail!(lang.pick("The service gave another answer.", "O serviço deu outra resposta.")),
        Err(trouble) => bail!(trouble.say(lang)),
    }
}

fn confirm(lang: Lang, address: &str, door: u16, person: Option<impl BufRead>) -> Result<()> {
    let Some(mut person) = person else {
        bail!(lang.pick(
            "Somebody has to say yes first. Run `powercrew phone` in a terminal window.",
            "Alguém precisa dizer sim antes. Rode `powercrew phone` numa janela do terminal.",
        ));
    };
    println!(
        "{}",
        lang.pick(
            format!(
                "The phone will find this Mac at {address}. This name goes into public lists and stays there for ever. \
                 If it says too much, change it in Tailscale first. Changing it later means adding each phone again."
            ),
            format!(
                "O celular vai achar este Mac em {address}. Esse nome entra em listas públicas e fica lá para sempre. \
                 Se ele diz demais, troque antes no Tailscale. Trocar depois obriga a adicionar cada celular de novo."
            ),
        )
    );
    if door != 443 {
        println!(
            "{}",
            lang.pick(
                "Another program has the address without a number at the end. It can see what the phone uses to prove \
                 who it is, so go on only if you trust it.",
                "Outro programa usa o endereço sem número no fim. Ele consegue ver o que o celular usa para provar quem \
                 é, então só continue se você confia nele.",
            )
        );
    }
    print!("{} ", lang.pick("Go on? [y/N]", "Continuar? [s/N]"));
    io::stdout().flush()?;
    let mut answer = String::new();
    person.read_line(&mut answer)?;
    if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes" | "s" | "sim") {
        bail!(lang.pick("Nothing was changed.", "Nada foi alterado."));
    }
    Ok(())
}

fn no_way(lang: Lang, door: u16, port: u16) -> String {
    let command = format!("tailscale serve --bg --https={door} http://127.0.0.1:{port}");
    lang.pick(
        format!("Tailscale did not open the way for the phone. Run `{command}` to see why."),
        format!("O Tailscale não abriu o caminho para o celular. Rode `{command}` para ver por quê."),
    )
}

fn write_address(home: &Home, lang: Lang, address: &str) -> Result<()> {
    let failed = || lang.pick("cannot write config.toml", "não deu para escrever o config.toml");
    let text = std::fs::read_to_string(home.settings()).with_context(failed)?;
    let mut settings: DocumentMut = text.parse().with_context(failed)?;
    settings["crew"]["address"] = toml_edit::value(address);
    write_atomically(&home.settings(), &settings.to_string()).with_context(failed)
}

fn show(lang: Lang, link: &str) -> Result<String> {
    let text = lang.pick(
        "Point the camera of the phone at this code. It works once, for 10 minutes. To use this Mac as well, run \
         `powercrew phone` again and open the link below here.",
        "Aponte a câmera do celular para este código. Ele vale uma vez, por 10 minutos. Para usar também este Mac, rode \
         `powercrew phone` de novo e abra aqui o link de baixo.",
    );
    Ok(format!("{}\n{text}\n{link}", qr(link)?))
}

/// Two rows of the code in each line, black on white in every terminal, with the white edge that cameras need.
fn qr(text: &str) -> Result<String> {
    const EDGE: usize = 4;
    let code = QRBuilder::new(text).build()?;
    let inside = EDGE..EDGE + code.size;
    let is_dark = |x: usize, y: usize| inside.contains(&x) && inside.contains(&y) && code[y - EDGE][x - EDGE].value();
    let side = code.size + 2 * EDGE;
    let mut lines = String::new();
    for y in (0..side).step_by(2) {
        let blocks = (0..side).map(|x| match (is_dark(x, y), is_dark(x, y + 1)) {
            (true, true) => '█',
            (true, false) => '▀',
            (false, true) => '▄',
            (false, false) => ' ',
        });
        lines += &format!("\x1b[38;5;16;48;5;231m{}\x1b[0m\n", blocks.collect::<String>());
    }
    Ok(lines)
}

/// The door, the name and the port that the settings speak of.
fn way(home: &Home) -> Result<Option<(String, u16, u16)>> {
    let crew = Settings::load(home)?.crew;
    let Some(host) = crew.address.as_deref().and_then(authority) else { return Ok(None) };
    let (name, door) = host.split_once(':').unwrap_or((host, "443"));
    Ok(door.parse().ok().map(|door| (name.to_owned(), door, crew.port)))
}

/// Opens the way again after `close`, for `powercrew service start`. Before the first `powercrew phone`, it does nothing.
pub fn open(home: &Home) -> Result<()> {
    let Some((name, door, port)) = way(home)? else { return Ok(()) };
    open_with(settings::language(home), Tailscale::find(), &name, door, port)
}

fn open_with(lang: Lang, tailscale: Option<Tailscale>, name: &str, door: u16, port: u16) -> Result<()> {
    // Without Tailscale, the address is one that the owner made in another way.
    let Some(tailscale) = tailscale else { return Ok(()) };
    match tailscale.route(name, door, port) {
        Some(Route::Free | Route::Ours) if tailscale.open(name, door, port) => Ok(()),
        _ => bail!(no_way(lang, door, port)),
    }
}

/// Closes the way again, for `powercrew service stop` and `powercrew uninstall`. Without one, it does nothing.
pub fn close(home: &Home) -> Result<()> {
    let Some((name, door, port)) = way(home)? else { return Ok(()) };
    close_with(settings::language(home), Tailscale::find(), &name, door, port)
}

fn close_with(lang: Lang, tailscale: Option<Tailscale>, name: &str, door: u16, port: u16) -> Result<()> {
    let Some(tailscale) = tailscale else { return Ok(()) };
    match tailscale.route(name, door, port) {
        Some(Route::Free | Route::Taken) => Ok(()),
        Some(Route::Ours) if tailscale.close(door) => Ok(()),
        _ => bail!(lang.pick(
            format!(
                "Tailscale did not answer, so the way for the phone is still open. Close it with \
                 `tailscale serve --https={door} off`."
            ),
            format!(
                "O Tailscale não respondeu, então o caminho do celular continua aberto. Feche com \
                 `tailscale serve --https={door} off`."
            ),
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{BufReader, Cursor};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::thread::JoinHandle;

    use powercrew_core::proto::PROTOCOL;

    use super::super::tests::stand_in;
    use super::*;

    #[test]
    fn a_code_works_once_in_any_spelling() {
        let codes = Codes::default();
        assert!(!codes.take(""), "there is none");
        let code = codes.new_code();
        assert_eq!((code.len(), code.matches('-').count()), (14, 2));
        assert_ne!(code, codes.new_code());
        assert!(!codes.take(&code), "the new one took its place");
        let code = codes.new_code();
        assert!(codes.take(&code.to_lowercase().replace('-', " ")));
        assert!(!codes.take(&code));
    }

    #[test]
    fn a_code_lives_for_five_tries_and_ten_minutes() {
        let codes = Codes::default();
        for (wrong, is_good) in [(4, true), (5, false)] {
            let code = codes.new_code();
            (0..wrong).for_each(|_| assert!(!codes.take("MADE-UP-CODE")));
            assert_eq!(codes.take(&code), is_good, "after {wrong} wrong ones");
        }
        let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
        for (later, is_good) in [(minutes(9), true), (minutes(11), false)] {
            let code = codes.new_code();
            assert_eq!(codes.take_at(&code, SystemTime::now() + later), is_good);
        }
        let code = codes.new_code();
        assert!(!codes.take_at(&code, SystemTime::now() - minutes(60)), "the clock was set back");
        assert!(!codes.take(&code));
    }

    struct Mac {
        place: tempfile::TempDir,
        home: Home,
    }

    impl Mac {
        fn new(settings: &str) -> Mac {
            // Socket paths are short, and the temporary folder of macOS is not.
            let place = tempfile::Builder::new().prefix("pc").tempdir_in("/tmp").unwrap();
            stand_in(&place.path().join("tailscale"), include_str!("../../../tests/support/tailscale.sh"));
            let home = Home::at(&place.path().join("h"));
            home.create().unwrap();
            fs::write(home.settings(), settings).unwrap();
            Mac { place, home }
        }

        fn write(&self, name: &str, text: &str) {
            fs::write(self.place.path().join(name), text).unwrap();
        }

        fn routes(&self) -> Option<String> {
            fs::read_to_string(self.place.path().join("tailscale.routes")).ok()
        }

        fn tailscale(&self) -> Option<Tailscale> {
            Some(Tailscale(self.place.path().join("tailscale")))
        }

        fn invite(&self, answer: Option<&'static str>) -> Result<String> {
            invite(&self.home, Lang::En, self.tailscale(), answer.map(Cursor::new))
        }

        fn refused(&self, answer: Option<&'static str>) -> String {
            self.invite(answer).unwrap_err().to_string()
        }

        fn settings(&self) -> String {
            fs::read_to_string(self.home.settings()).unwrap()
        }

        /// A service that makes one code.
        fn service(&self) -> JoinHandle<()> {
            let path: PathBuf = self.home.socket().unwrap();
            let _ = fs::remove_file(&path);
            let listener = UnixListener::bind(path).unwrap();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let asked: Vec<String> =
                    BufReader::new(stream.try_clone().unwrap()).lines().take(2).map(Result::unwrap).collect();
                assert!(asked[0].contains(&format!("\"protocol\":{PROTOCOL}")) && asked[1].contains("pair_phone"));
                let answer = ToClient::Crew { answer: FromCrew::Phone { code: "ABCD-EFGH-JKLM".into() } };
                writeln!(stream, "{}", serde_json::to_string(&answer).unwrap()).unwrap();
            })
        }
    }

    const ON: &str = "# mine\n[crew]\non = true # yes\n";

    #[test]
    fn the_first_phone_needs_a_yes_and_the_next_ones_do_not() {
        let mac = Mac::new(ON);
        assert!(mac.refused(None).contains("say yes"));
        for no in ["\n", "no\n", ""] {
            assert!(mac.refused(Some(no)).contains("Nothing was changed"));
        }
        assert_eq!((mac.routes(), &*mac.settings()), (None, ON));

        let service = mac.service();
        let shown = mac.invite(Some("y\n")).unwrap();
        service.join().unwrap();
        assert!(shown.ends_with("\nhttps://mac.example.ts.net/#/pair/ABCD-EFGH-JKLM"));
        assert_eq!(mac.settings(), format!("{ON}address = \"https://mac.example.ts.net\"\n"));
        assert!(mac.routes().unwrap().contains("\"http://127.0.0.1:7717\""));

        let service = mac.service();
        assert!(mac.invite(None).is_ok());
        service.join().unwrap();
        fs::remove_file(mac.home.socket().unwrap()).unwrap();
        assert!(mac.refused(None).contains("powercrew service start"));
    }

    #[test]
    fn each_thing_that_is_missing_is_said() {
        assert!(Mac::new("").refused(Some("y\n")).contains("on = true"));
        let mac = Mac::new(ON);
        let without = invite(&mac.home, Lang::Pt, None, None::<Cursor<&str>>).unwrap_err().to_string();
        assert!(without.contains("tailscale.com/download"));
        mac.write("tailscale.status", r#"{"BackendState":"NeedsLogin","Self":{"DNSName":""}}"#);
        assert!(mac.refused(Some("y\n")).contains("not connected"));
        mac.write("tailscale.status", "no json");
        assert!(mac.refused(Some("y\n")).contains("not connected"));
        let name = r#"{"BackendState":"Running","Self":{"DNSName":"mac.example.ts.net."},"CertDomains":null}"#;
        mac.write("tailscale.status", name);
        assert!(mac.refused(Some("y\n")).contains("HTTPS"));
        assert_eq!((mac.routes(), &*mac.settings()), (None, ON));
    }

    fn route(door: u16, to: &str, more: &str) -> String {
        format!(
            r#"{{"TCP":{{"{door}":{{"HTTPS":true}}}},"Web":{{"mac.example.ts.net:{door}":{{"Handlers":{{"/":{{"Proxy":"{to}"}}}}}}}}{more}}}"#
        )
    }

    #[test]
    fn what_another_program_put_there_stays() {
        let mac = Mac::new(ON);
        let tailscale = mac.tailscale().unwrap();
        let look = |door| tailscale.route("mac.example.ts.net", door, 7717).unwrap();
        assert_eq!(look(443), Route::Free);
        mac.write("tailscale.routes", &route(443, "http://127.0.0.1:3000", ""));
        assert_eq!((look(443), look(8443)), (Route::Taken, Route::Free));
        let held = r#","Foreground":{"a1":{"TCP":{"8443":{"TCPForward":"127.0.0.1:22"}}}}"#;
        mac.write("tailscale.routes", &route(443, "http://127.0.0.1:3000", held));
        assert_eq!(look(8443), Route::Taken);
        assert!(mac.refused(Some("y\n")).contains("443 and 8443"));

        let close = || close_with(Lang::En, mac.tailscale(), "mac.example.ts.net", 443, 7717);
        let before = mac.routes();
        close().unwrap();
        open_with(Lang::En, mac.tailscale(), "mac.example.ts.net", 443, 7717).unwrap_err();
        assert_eq!(mac.routes(), before);
        fs::remove_file(mac.place.path().join("tailscale.routes")).unwrap();
        close().unwrap();
        open_with(Lang::En, mac.tailscale(), "mac.example.ts.net", 443, 7717).unwrap();
        assert_eq!(look(443), Route::Ours);
        close().unwrap();
        assert_eq!((mac.routes(), look(443)), (None, Route::Free));
        mac.write("tailscale.routes", "no json");
        assert!(close().unwrap_err().to_string().contains("still open"), "it may be there");
    }

    #[test]
    fn with_the_first_door_taken_the_address_has_the_number_of_the_second() {
        let mac = Mac::new(ON);
        mac.write("tailscale.routes", &route(443, "http://127.0.0.1:3000", ""));
        let service = mac.service();
        assert!(mac.invite(Some("sim\n")).unwrap().contains("https://mac.example.ts.net:8443/#/pair/"));
        service.join().unwrap();
        assert_eq!(way(&mac.home).unwrap(), Some(("mac.example.ts.net".into(), 8443, 7717)));
    }

    #[test]
    fn opening_it_hides_it_from_the_world() {
        let mac = Mac::new(ON);
        let tailscale = mac.tailscale().unwrap();
        let public = r#","AllowFunnel":{"mac.example.ts.net:443":true}"#;
        mac.write("tailscale.routes", &route(443, "http://127.0.0.1:7717", public));
        assert_eq!(tailscale.is_public(7717), Some(true));
        assert_eq!(tailscale.is_public(771), Some(false), "a number that begins the same");
        open_with(Lang::En, mac.tailscale(), "mac.example.ts.net", 443, 7717).unwrap();
        assert_eq!(tailscale.is_public(7717), Some(false));
    }

    #[test]
    fn without_an_address_there_is_no_way_to_open_or_close() {
        let mac = Mac::new(ON);
        assert_eq!(way(&mac.home).unwrap(), None);
        open(&mac.home).unwrap();
        close(&mac.home).unwrap();
    }

    #[test]
    fn the_picture_is_a_square_with_a_white_edge() {
        let shown = qr("https://mac.example.ts.net/#/pair/ABCD-EFGH-JKLM").unwrap();
        let inside = |line: &str| {
            let line = line.strip_prefix("\x1b[38;5;16;48;5;231m").unwrap().strip_suffix("\x1b[0m").unwrap();
            line.chars().collect::<Vec<_>>()
        };
        let lines: Vec<Vec<char>> = shown.lines().map(inside).collect();
        assert!(lines.iter().all(|line| line.len().div_ceil(2) == lines.len()));
        for line in [&lines[0], &lines[1]] {
            assert!(line.iter().all(|c| *c == ' '));
        }
        assert_eq!(lines[2][4..11].iter().collect::<String>(), "█▀▀▀▀▀█", "the corner that cameras look for");
    }
}
