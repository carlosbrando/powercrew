//! Short conversations with the service: one question, one answer.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use powercrew_core::proto::{PROTOCOL, Picture, ToClient, ToService};
use serde::Deserialize;

use crate::paths::Home;
use crate::text::Lang;

/// Why the service did not answer.
#[derive(Debug)]
pub enum Trouble {
    /// It is not running, or it is starting.
    Away,
    /// It is running and does not answer.
    Slow,
    /// A sandbox around this program does not let it through.
    Fenced,
    /// It answered something else.
    Failed(String),
}

impl Trouble {
    pub fn say(&self, lang: Lang) -> String {
        match self {
            Trouble::Away => lang
                .pick(
                    "the service is not running; start it with `powercrew service start`",
                    "o serviço não está rodando; inicie com `powercrew service start`",
                )
                .into(),
            Trouble::Slow => lang
                .pick(
                    "the service does not answer; run `powercrew service stop` and `powercrew service start`",
                    "o serviço não responde; rode `powercrew service stop` e `powercrew service start`",
                )
                .into(),
            Trouble::Fenced => lang
                .pick(
                    "a sandbox keeps this program from reaching the service",
                    "uma sandbox impede este programa de falar com o serviço",
                )
                .into(),
            Trouble::Failed(message) => message.clone(),
        }
    }

    /// A word for programs.
    pub fn name(&self) -> &'static str {
        match self {
            Trouble::Away => "away",
            Trouble::Slow => "slow",
            Trouble::Fenced => "fenced",
            Trouble::Failed(_) => "failed",
        }
    }

    pub fn from_connect(error: &io::Error) -> Trouble {
        match error.kind() {
            io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::UnexpectedEof => Trouble::Away,
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Trouble::Slow,
            io::ErrorKind::PermissionDenied => Trouble::Fenced,
            _ => Trouble::Failed(error.to_string()),
        }
    }
}

pub fn hello() -> ToService {
    ToService::Hello { protocol: PROTOCOL, version: env!("CARGO_PKG_VERSION").to_owned() }
}

/// Asks the service and waits for the answer, for at most `patience`.
pub fn ask(home: &Home, question: &ToService, patience: Duration) -> Result<ToClient, Trouble> {
    let talk = || -> io::Result<ToClient> {
        let path = home.socket().map_err(io::Error::other)?;
        let mut stream = UnixStream::connect(path)?;
        stream.set_read_timeout(Some(patience))?;
        stream.set_write_timeout(Some(patience))?;
        for message in [&hello(), question] {
            let mut line = serde_json::to_string(message)?;
            line.push('\n');
            stream.write_all(line.as_bytes())?;
        }
        let mut lines = BufReader::new(stream).lines();
        loop {
            let line = lines.next().ok_or(io::ErrorKind::UnexpectedEof)??;
            // A newer service may say things this version does not know.
            match serde_json::from_str(&line) {
                Ok(ToClient::Welcome { .. } | ToClient::Beat) | Err(_) => {}
                Ok(answer) => return Ok(answer),
            }
        }
    };
    match talk() {
        Ok(ToClient::Failed { message }) => Err(Trouble::Failed(message)),
        Ok(answer) => Ok(answer),
        Err(error) => Err(Trouble::from_connect(&error)),
    }
}

/// How long the service may take for something it knows by heart.
const PATIENCE: Duration = Duration::from_secs(5);

/// The whole picture.
pub fn look(home: &Home) -> Result<Picture, Trouble> {
    match ask(home, &ToService::Look, PATIENCE)? {
        ToClient::Picture(picture) => Ok(*picture),
        other => Err(Trouble::Failed(format!("unexpected answer: {other:?}"))),
    }
}

/// What the service says about itself.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Greeting {
    pub version: String,
    pub mode: String,
}

/// Asks the service who it is. After an update it can be newer than this program, so only the two fields that every
/// version has are read, and not the whole picture.
pub fn greet(home: &Home) -> Result<Greeting, Trouble> {
    let talk = || -> io::Result<Greeting> {
        let mut stream = UnixStream::connect(home.socket().map_err(io::Error::other)?)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(PATIENCE))?;
        for message in [hello(), ToService::Look] {
            writeln!(stream, "{}", serde_json::to_string(&message)?)?;
        }
        for line in BufReader::new(stream).lines() {
            if let Ok(greeting) = serde_json::from_str(&line?) {
                return Ok(greeting);
            }
        }
        Err(io::ErrorKind::UnexpectedEof.into())
    };
    talk().map_err(|error| Trouble::from_connect(&error))
}
