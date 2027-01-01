//! The way from the phone to this computer, which Tailscale makes. What others put there is never touched.

use std::env;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use crate::launchd::said_within;

/// Without HTTPS, `tailscale serve` waits for somebody to turn it on.
const PATIENCE: Duration = Duration::from_secs(10);
/// A program that launchd starts does not have these in its `PATH`. The last one is the app itself.
const USUAL: [&str; 3] =
    ["/usr/local/bin/tailscale", "/opt/homebrew/bin/tailscale", "/Applications/Tailscale.app/Contents/MacOS/Tailscale"];

#[derive(Clone)]
pub struct Tailscale(pub PathBuf);

#[derive(Debug, PartialEq, Eq)]
pub enum Name {
    /// Nobody is signed in, it is turned off, or it does not answer.
    Off,
    NoHttps,
    Is(String),
}

/// What is behind a port of the name of this computer.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Free,
    Ours,
    Taken,
}

impl Tailscale {
    pub fn find() -> Option<Tailscale> {
        let path = env::var_os("PATH").unwrap_or_default();
        let listed = env::split_paths(&path).filter(|folder| folder.is_absolute()).map(|f| f.join("tailscale"));
        listed.chain(USUAL.map(PathBuf::from)).find(|program| program.is_file()).map(Tailscale)
    }

    fn ask(&self, args: &[&str]) -> Option<String> {
        // Without the variable, the app opens its window instead of answering.
        said_within(Command::new(&self.0).args(args).env("TAILSCALE_BE_CLI", "1"), PATIENCE).ok()
    }

    pub fn name(&self) -> Name {
        let said = self.ask(&["status", "--json", "--peers=false"]);
        let status: Value = said.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        let name = status["Self"]["DNSName"].as_str().unwrap_or_default().trim_end_matches('.');
        if status["BackendState"] != "Running" || !is_host(name) {
            Name::Off
        } else if status["CertDomains"].as_array().is_none_or(Vec::is_empty) {
            Name::NoHttps
        } else {
            Name::Is(name.to_owned())
        }
    }

    fn routes(&self) -> Option<Value> {
        serde_json::from_str(&self.ask(&["serve", "status", "--json"])?).ok()
    }

    /// What `https://<name>:<door>` leads to. `None`: Tailscale does not answer.
    pub fn route(&self, name: &str, door: u16, port: u16) -> Option<Route> {
        let (at, door) = (format!("{name}:{door}"), door.to_string());
        let routes = self.routes()?;
        let is_ours = routes["Web"][&at]["Handlers"]["/"]["Proxy"] == target(port);
        let is_taken = parts(&routes).any(|part| !part["Web"][&at].is_null() || !part["TCP"][&door].is_null());
        Some(if is_ours {
            Route::Ours
        } else if is_taken {
            Route::Taken
        } else {
            Route::Free
        })
    }

    /// Whether the whole world can reach our port. `None`: Tailscale does not answer.
    pub fn is_public(&self, port: u16) -> Option<bool> {
        let routes = self.routes()?;
        let public = parts(&routes).filter_map(|part| part["AllowFunnel"].as_object()).flatten();
        let mut public = public.filter(|(_, on)| **on == true).map(|(at, _)| at);
        let ends = [format!(":{port}\""), format!(":{port}/")];
        Some(public.any(|at| {
            let door = at.rsplit(':').next().unwrap_or_default();
            parts(&routes).any(|part| {
                let leads_to = format!("{}{}", part["Web"][at], part["TCP"][door]);
                ends.iter().any(|end| leads_to.contains(end))
            })
        }))
    }

    /// Opens the way to the devices of the owner, and only to them. Looks whether it is there: with HTTPS turned off it is
    /// not, whatever the command says.
    pub fn open(&self, name: &str, door: u16, port: u16) -> bool {
        self.ask(&["serve", "--bg", &format!("--https={door}"), &target(port)]);
        self.route(name, door, port) == Some(Route::Ours)
    }

    pub fn close(&self, door: u16) -> bool {
        self.ask(&["serve", &format!("--https={door}"), "--set-path=/", "off"]).is_some()
    }
}

fn target(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// The routes that stay, and those of commands that somebody has open.
fn parts(routes: &Value) -> impl Iterator<Item = &Value> {
    std::iter::once(routes).chain(routes["Foreground"].as_object().into_iter().flat_map(|all| all.values()))
}

pub fn is_host(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b".-".contains(&c))
}
