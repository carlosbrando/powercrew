//! What an agent says while it works, one line of its output at a time.

use serde_json::Value;

use super::account::Window;
use super::round::How;
use super::{Brand, Moment};

#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    /// The conversation has this name. `on_plan` is false when the round would be billed, and `None` when the brand does
    /// not say.
    Began {
        session: String,
        on_plan: Option<bool>,
    },
    Doing(Doing),
    Said(String),
    Window(Window),
    Ended(How),
}

/// What it is doing now, for a line on the phone. Names of files come without their folders, and commands without their
/// arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Doing {
    Edits(String),
    Reads(String),
    Runs(String),
    /// On the web.
    Searches,
}

/// Reads the output of one round from its first line. What a line means can depend on those before it.
#[derive(Clone, Debug)]
pub struct Ear {
    pub brand: Brand,
    /// Claude refused work because of the plan, and it is renewed then.
    limit: Option<Option<Moment>>,
    /// What the last refusal of Claude means, if the round ends with it.
    refused: How,
    ended: bool,
}

impl Ear {
    pub fn new(brand: Brand) -> Ear {
        Ear { brand, limit: None, refused: How::Failed, ended: false }
    }

    /// What one line says. A line that nobody knows says nothing. `Ended` comes at most once, and never from the text of a
    /// failure: only from fields that the brand has for programs. For Codex a limit looks like `How::Failed`, and whoever
    /// asked has to read the windows of the account to know.
    pub fn hear(&mut self, line: &str) -> Vec<Heard> {
        let Ok(line) = serde_json::from_str::<Value>(line) else { return Vec::new() };
        let mut heard = match self.brand {
            Brand::Claude => self.claude(&line),
            Brand::Codex => codex(&line),
        };
        if self.ended {
            heard.retain(|heard| !matches!(heard, Heard::Ended(_)));
        }
        self.ended |= heard.iter().any(|heard| matches!(heard, Heard::Ended(_)));
        heard
    }

    fn claude(&mut self, line: &Value) -> Vec<Heard> {
        match text(line, "/type") {
            "system" if text(line, "/subtype") == "init" => vec![Heard::Began {
                session: text(line, "/session_id").to_owned(),
                on_plan: Some(text(line, "/apiKeySource") == "none"),
            }],
            // The words of a refusal come as if the agent had said them.
            "assistant" if line.get("error").is_some_and(|error| !error.is_null()) => {
                self.refused = self.refusal(line);
                Vec::new()
            }
            "assistant" => list(line, "/message/content").iter().filter_map(claude_part).collect(),
            "rate_limit_event" => {
                let info = &line["rate_limit_info"];
                let until = info["resetsAt"].as_i64();
                self.limit = (text(info, "/status") == "rejected").then_some(until);
                let windows = info["unifiedWindows"].as_object();
                windows.into_iter().flatten().filter_map(|(name, window)| claude_window(name, window)).collect()
            }
            "result" => vec![Heard::Ended(self.claude_end(line))],
            _ => Vec::new(),
        }
    }

    fn refusal(&self, line: &Value) -> How {
        let status = line["api_error_status"].as_u64();
        match (text(line, "/error"), self.limit) {
            ("rate_limit", Some(until)) => How::Limit { until },
            ("authentication_failed" | "oauth_org_not_allowed" | "account_on_hold", _) => How::SignedOut,
            ("billing_error", _) => How::Unfit,
            ("rate_limit" | "overloaded" | "server_error", _) => How::Network,
            _ if status.is_none_or(|status| status >= 500) => How::Network,
            _ => How::Failed,
        }
    }

    /// Neither the code of the process nor `subtype` can be trusted: a round at its limit says `success`.
    fn claude_end(&self, result: &Value) -> How {
        match (text(result, "/startup_failure_reason"), text(result, "/terminal_reason")) {
            _ if result["is_error"] == false => How::Finished,
            ("resume_target_not_found", _) => How::Gone,
            ("sandbox_required_unavailable", _) => How::Unfit,
            (_, "prompt_too_long") => How::TooLong,
            (_, "api_error") => self.refused,
            (_, reason) if reason.starts_with("aborted") => How::Cut,
            _ => How::Failed,
        }
    }
}

fn claude_part(part: &Value) -> Option<Heard> {
    let file = || name_of(text(part, "/input/file_path"));
    let doing = match (text(part, "/type"), text(part, "/name")) {
        ("text", _) => return said(part),
        ("tool_use", "Edit" | "Write") => Doing::Edits(file()),
        ("tool_use", "Read") => Doing::Reads(file()),
        ("tool_use", "Bash") => Doing::Runs(program(text(part, "/input/command"))),
        ("tool_use", "WebSearch" | "WebFetch") => Doing::Searches,
        _ => return None,
    };
    Some(Heard::Doing(doing))
}

fn claude_window(name: &str, window: &Value) -> Option<Heard> {
    Some(Heard::Window(Window {
        name: name.to_owned(),
        short: name == "five_hour",
        used: (window["utilization"].as_f64()? * 100.0).round() as u8,
        until: window["resetsAt"].as_i64()?,
        full: text(window, "/status") == "rejected",
    }))
}

fn codex(line: &Value) -> Vec<Heard> {
    let item = &line["item"];
    match (text(line, "/type"), text(item, "/type")) {
        ("thread.started", _) => {
            vec![Heard::Began { session: text(line, "/thread_id").to_owned(), on_plan: None }]
        }
        ("item.started", "command_execution") => {
            vec![Heard::Doing(Doing::Runs(program(inside_shell(text(item, "/command")))))]
        }
        ("item.started", "web_search") => vec![Heard::Doing(Doing::Searches)],
        ("item.completed", "file_change") => {
            let edits = |change| Heard::Doing(Doing::Edits(name_of(text(change, "/path"))));
            list(item, "/changes").iter().map(edits).collect()
        }
        ("item.completed", "agent_message") => said(item).into_iter().collect(),
        ("turn.completed", _) => vec![Heard::Ended(How::Finished)],
        ("turn.failed", _) => vec![Heard::Ended(How::Failed)],
        _ => Vec::new(),
    }
}

fn said(part: &Value) -> Option<Heard> {
    Some(text(part, "/text").trim()).filter(|text| !text.is_empty()).map(|text| Heard::Said(text.to_owned()))
}

/// Codex gives every command to a shell: `/bin/zsh -lc 'dotnet build'`.
fn inside_shell(command: &str) -> &str {
    command.split_once(" -lc ").map_or(command, |(_, inside)| inside.trim_matches(['\'', '"']))
}

/// The first program of a command. Everything else in it can be private, so a word that is not plainly the name of a
/// program is not shown.
fn program(command: &str) -> String {
    let is_plain = |word: &str| word.chars().all(|c| c.is_ascii_alphanumeric() || "._-+/~".contains(c));
    let first = |part: &str| {
        let mut words =
            part.split_whitespace().skip_while(|word| word.contains('=') && !word.contains(['\'', '"', '$']));
        words.next().filter(|word| *word != "cd").map(ToOwned::to_owned)
    };
    let word = command.split(['\n', ';', '&', '|']).find_map(first).filter(|word| is_plain(word));
    word.map_or_else(|| "sh".to_owned(), |word| name_of(&word))
}

fn name_of(path: &str) -> String {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned()
}

fn text<'a>(value: &'a Value, place: &str) -> &'a str {
    value.pointer(place).and_then(Value::as_str).unwrap_or_default()
}

fn list<'a>(value: &'a Value, place: &str) -> &'a [Value] {
    value.pointer(place).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! lines {
        ($name:literal) => {
            include_str!(concat!("../../tests/heard/", $name, ".jsonl"))
        };
    }

    fn hear(brand: Brand, lines: &str) -> Vec<Heard> {
        let mut ear = Ear::new(brand);
        lines.lines().flat_map(|line| ear.hear(line)).collect()
    }

    fn end(brand: Brand, lines: &str) -> Option<How> {
        let mut ends = hear(brand, lines).into_iter().filter_map(|heard| match heard {
            Heard::Ended(how) => Some(how),
            _ => None,
        });
        let end = ends.next();
        assert_eq!(ends.next(), None, "it ends once");
        end
    }

    fn window(name: &str, used: u8, until: Moment, full: bool) -> Heard {
        Heard::Window(Window { name: name.into(), short: name == "five_hour", used, until, full })
    }

    #[test]
    fn claude_says_what_it_does_and_how_full_the_plan_is() {
        assert_eq!(
            hear(Brand::Claude, lines!("claude-finished")),
            [
                Heard::Began { session: "00000000-0000-4000-8000-000000000001".into(), on_plan: Some(true) },
                Heard::Said("I will make the boat float.".into()),
                Heard::Doing(Doing::Reads("Boat.cs".into())),
                Heard::Doing(Doing::Edits("Boat.cs".into())),
                Heard::Doing(Doing::Runs("git".into())),
                Heard::Doing(Doing::Searches),
                window("five_hour", 41, 1_800_010_800, false),
                window("seven_day", 22, 1_800_432_000, false),
                Heard::Said("The boat floats.".into()),
                Heard::Ended(How::Finished),
            ]
        );
    }

    #[test]
    fn codex_says_what_it_does() {
        assert_eq!(
            hear(Brand::Codex, lines!("codex-finished")),
            [
                Heard::Began { session: "00000000-0000-7000-8000-000000000001".into(), on_plan: None },
                Heard::Doing(Doing::Runs("ls".into())),
                Heard::Doing(Doing::Edits("Boat.cs".into())),
                Heard::Doing(Doing::Searches),
                Heard::Said("The boat floats.".into()),
                Heard::Ended(How::Finished),
            ]
        );
    }

    #[test]
    fn each_end_of_claude_is_told_from_the_others() {
        for (lines, how) in [
            (lines!("claude-finished"), How::Finished),
            (lines!("claude-limit"), How::Limit { until: Some(1_800_010_800) }),
            (lines!("claude-limit-of-one-model"), How::Limit { until: Some(1_800_432_000) }),
            (lines!("claude-signed-out"), How::SignedOut),
            (lines!("claude-no-credit"), How::Unfit),
            (lines!("claude-no-sandbox"), How::Unfit),
            (lines!("claude-too-long"), How::TooLong),
            (lines!("claude-gone"), How::Gone),
            (lines!("claude-overloaded"), How::Network),
            (lines!("claude-too-many-requests"), How::Network),
            (lines!("claude-no-network"), How::Network),
            (lines!("claude-stopped"), How::Cut),
            (lines!("claude-no-such-model"), How::Failed),
        ] {
            assert_eq!(end(Brand::Claude, lines), Some(how), "{lines}");
        }
        assert_eq!(end(Brand::Claude, lines!("claude-killed")), None);
    }

    #[test]
    fn each_end_of_codex_is_told_from_the_others() {
        for (lines, how) in [
            (lines!("codex-finished"), Some(How::Finished)),
            (lines!("codex-limit"), Some(How::Failed)),
            (lines!("codex-killed"), None),
        ] {
            assert_eq!(end(Brand::Codex, lines), how, "{lines}");
        }
    }

    #[test]
    fn a_full_window_says_so_and_a_limit_that_passed_is_forgotten() {
        let heard = hear(Brand::Claude, lines!("claude-limit"));
        assert!(heard.contains(&window("five_hour", 100, 1_800_010_800, true)), "{heard:?}");
        assert!(!heard.iter().any(|heard| matches!(heard, Heard::Said(_))), "the refusal is not its words");
        let refused = lines!("claude-limit").lines().find(|line| line.contains("rate_limit_event")).unwrap();
        let waited = format!("{refused}\n{}\n", refused.replace("\"rejected\"", "\"allowed\""));
        assert_eq!(end(Brand::Claude, &(waited + lines!("claude-too-many-requests"))), Some(How::Network));
    }

    #[test]
    fn a_round_that_would_be_billed_says_so_at_once() {
        let line = r#"{"type":"system","subtype":"init","session_id":"one","apiKeySource":"ANTHROPIC_API_KEY"}"#;
        assert_eq!(hear(Brand::Claude, line), [Heard::Began { session: "one".into(), on_plan: Some(false) }]);
    }

    #[test]
    fn what_nobody_knows_says_nothing() {
        for brand in [Brand::Claude, Brand::Codex] {
            for line in ["", "{", "null", "[1]", "warning: old", r#"{"type":"new"}"#, r#"{"type":["system"]}"#] {
                assert_eq!(hear(brand, line), [], "{line}");
            }
        }
    }

    #[test]
    fn a_command_is_shown_without_what_could_be_private() {
        for (command, shown) in [
            ("dotnet test --filter Secret", "dotnet"),
            ("cd /games/one && ./tools/build.sh secret", "build.sh"),
            ("TOKEN=secret curl https://example.com", "curl"),
            ("NAME='my secret' run", "sh"),
            ("$(cat secret)", "sh"),
            ("", "sh"),
        ] {
            assert_eq!(program(command), shown, "{command}");
        }
        assert_eq!(program(inside_shell("/bin/zsh -lc 'git status'")), "git");
    }
}
