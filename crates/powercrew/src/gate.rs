//! The gatekeeper of agents: a short question before `claude` or `codex` opens. Agents are never put in line, because
//! whoever opens them takes a long silence for a failure.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use powercrew_core::governor::Block;
use powercrew_core::kinds::AGENT;
use powercrew_core::proto::{Enter, ToClient, ToService};

use crate::paths::Home;
use crate::shim::hand_over;
use crate::text::{self, Lang};
use crate::{client, run};

/// Longer than this and the agent opens anyway: a slow service must not look like a broken agent.
const PATIENCE: Duration = Duration::from_secs(2);

/// `record` is the name of a detached job, whose result this process has to write down.
pub fn open(
    home: &Home,
    lang: Lang,
    name: &str,
    real: &Path,
    args: &[OsString],
    record: Option<String>,
) -> Result<i32> {
    let stay = record.is_some();
    match ask(home, name, record) {
        Ok(Some(block)) => {
            let not_opened = lang.pick("this agent was not opened:", "este agente não foi aberto:");
            text::say(format!("{not_opened} {}", text::block_for_command(lang, &block)));
            Ok(run::NOT_NOW)
        }
        // Without a service there is nobody to ask.
        Ok(None) | Err(_) => Ok(hand_over(real, args, stay)),
    }
}

/// Returns why the agent may not open. The service then follows this process, which becomes the agent or stays with it.
fn ask(home: &Home, name: &str, record: Option<String>) -> io::Result<Option<Block>> {
    let mut stream = UnixStream::connect(home.socket().map_err(io::Error::other)?)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let enter = Enter {
        kind: AGENT.to_owned(),
        label: name.to_owned(),
        parent: run::parent_job().map(|(job, _)| job),
        name: record,
        agent: true,
        ..Enter::default()
    };
    say(&mut stream, &client::hello())?;
    say(&mut stream, &ToService::Enter(enter))?;
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    loop {
        let line = lines.next().ok_or(io::ErrorKind::UnexpectedEof)??;
        match serde_json::from_str(&line) {
            Ok(ToClient::Go { .. }) => {
                if let Some(root) = run::proc_id(std::process::id() as i32) {
                    say(&mut stream, &ToService::Started { root })?;
                }
                return Ok(None);
            }
            Ok(ToClient::Refused { block }) => return Ok(Some(block)),
            Ok(ToClient::Failed { message }) => return Err(io::Error::other(message)),
            _ => {}
        }
    }
}

fn say(stream: &mut UnixStream, message: &ToService) -> io::Result<()> {
    let mut line = serde_json::to_string(message)?;
    line.push('\n');
    stream.write_all(line.as_bytes())
}
