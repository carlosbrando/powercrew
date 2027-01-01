//! `powercrew mcp`: the tools that an agent sees. It runs in the folder of the request, which is how the service knows who
//! is asking, and only passes calls on.

use std::env;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use powercrew_core::crew::Role;
use powercrew_core::crew::tools::{Call, FromCrew, LONGEST_CALL, ToCrew};
use powercrew_core::proto::{ToClient, ToService};
use serde_json::{Value, json};

use crate::client::{self, Trouble};
use crate::paths::Home;

/// How long a call waits for a service that is away, such as during an update.
const AWAY: Duration = Duration::from_secs(20);
/// Codex gives up on tools that are not there after 10 seconds.
const AWAY_AT_START: Duration = Duration::from_secs(7);

/// Answers on standard output until standard input is closed. The tools are those of the role that the service names. When
/// the service is away, each call waits for it for a moment and then says so.
pub fn serve(home: &Home) -> Result<i32> {
    let folder = env::current_dir()?;
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        // A message without a number is news, and there is nothing to answer.
        let Some((id, message)) = serde_json::from_str::<Value>(&line?)
            .ok()
            .and_then(|message| Some((message.get("id")?.clone(), message)))
            .filter(|(_, message)| message["method"].is_string())
        else {
            continue;
        };
        let mut answer = json!({ "jsonrpc": "2.0", "id": id });
        match answer_to(home, &folder, &message) {
            Ok(result) => answer["result"] = result,
            Err((code, text)) => answer["error"] = json!({ "code": code, "message": text }),
        }
        writeln!(output, "{answer}")?;
        output.flush()?;
    }
    Ok(0)
}

fn answer_to(home: &Home, folder: &Path, message: &Value) -> Result<Value, (i32, String)> {
    let with = &message["params"];
    match message["method"].as_str().unwrap_or_default() {
        "initialize" => Ok(json!({
            "protocolVersion": with["protocolVersion"],
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "powercrew", "version": env!("CARGO_PKG_VERSION") },
        })),
        "ping" => Ok(json!({})),
        "tools/list" => {
            let role = role(home, folder, AWAY_AT_START).map_err(|text| (-32603, text))?;
            Ok(json!({ "tools": role.map_or_else(Vec::new, tools) }))
        }
        "tools/call" => {
            let (text, failed) = match call(home, folder, with) {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            };
            Ok(json!({ "content": [{ "type": "text", "text": text }], "isError": failed }))
        }
        method => Err((-32601, format!("unknown method: {method}"))),
    }
}

/// The text that the agent reads. An error is for the agent too.
fn call(home: &Home, folder: &Path, with: &Value) -> Result<String, String> {
    let mut call = json!({ "tool": with["name"] });
    if with["arguments"].as_object().is_some_and(|arguments| !arguments.is_empty()) {
        call["with"] = with["arguments"].clone();
    }
    let call: Call = serde_json::from_value(call).map_err(|error| format!("This call is not right: {error}"))?;
    if role(home, folder, AWAY)? != Some(call.role()) {
        return Err("This tool is not for you.".into());
    }
    // It is asked once: some calls would do the same thing twice.
    let question = ToCrew::Agent { folder: folder.to_owned(), call };
    match ask(home, question, Duration::from_secs(LONGEST_CALL + 15)) {
        Ok(FromCrew::Said { text }) => Ok(text),
        Ok(FromCrew::No { text }) => Err(text),
        _ => {
            Err("Powercrew went away during this call, and it may have arrived or not. Look before you call again, or \
                  end your turn."
                .into())
        }
    }
}

/// Waits for the service as long as it is away.
fn role(home: &Home, folder: &Path, patience: Duration) -> Result<Option<Role>, String> {
    let start = Instant::now();
    loop {
        match ask(home, ToCrew::Who { folder: folder.to_owned() }, Duration::from_secs(5)) {
            Ok(FromCrew::Role { role }) => return Ok(role),
            Err(Trouble::Away | Trouble::Slow) if start.elapsed() < patience => {
                thread::sleep(Duration::from_millis(300));
            }
            _ => return Err("Powercrew does not answer now. Nothing was done. Try once more, or end your turn.".into()),
        }
    }
}

fn ask(home: &Home, question: ToCrew, patience: Duration) -> Result<FromCrew, Trouble> {
    match client::ask(home, &ToService::Crew { ask: question }, patience)? {
        ToClient::Crew { answer } => Ok(answer),
        _ => Err(Trouble::Failed("another answer".into())),
    }
}

fn tools(role: Role) -> Vec<Value> {
    let text = |says: &str| json!({ "type": "string", "description": says });
    let texts = |says: &str| json!({ "type": "array", "items": { "type": "string" }, "description": says });
    let request = || json!({ "type": "integer", "description": "The number of the request" });
    match role {
        Role::Work => vec![
            tool(
                "name",
                "Call this first. Gives the request a name and tells the owner what you understood.",
                json!({
                    "title": text("At most five words, in the language of the owner"),
                    "understood": text("What you understood, in one sentence, in the language of the owner"),
                }),
                &["title", "understood"],
            ),
            tool(
                "ask",
                "Asks the owner, who answers on a phone, maybe hours later. Only for a choice that is the owner's. End \
                 your turn afterwards: the answer comes as the next message.",
                json!({
                    "question": text("One question, in the language of the owner, without words of programmers"),
                    "options": { "type": "array", "items": { "type": "string" }, "minItems": 2, "maxItems": 4 },
                    "best": {
                        "type": "integer", "minimum": 0,
                        "description": "The place of the option that you would take, counted from 0",
                    },
                }),
                &["question", "options"],
            ),
            tool(
                "step",
                "Runs a step of this project, such as its tests, when it is its turn on this computer. If the answer says \
                 so, end your turn: the result comes as the next message.",
                json!({
                    "name": text("One of the steps in your first message"),
                    "args": {
                        "type": "object", "additionalProperties": { "type": "string" },
                        "description": "What the step takes, by name. Empty if it takes nothing",
                    },
                }),
                &["name", "args"],
            ),
            tool(
                "done",
                "The request is ready to be tested and shown to the owner. End your turn afterwards.",
                json!({ "summary": text("What is different now, for the owner, in the owner's language. Short") }),
                &["summary"],
            ),
        ],
        Role::Review => vec![tool(
            "verdict",
            "Ends the review. End your turn afterwards.",
            json!({
                "ok": { "type": "boolean", "description": "Whether the change can go to main as it is" },
                "problems": texts("What has to be repaired, each with its file. Empty when it is ok"),
            }),
            &["ok", "problems"],
        )],
        Role::Chat => vec![
            tool("requests", "The requests of this project and how far each is.", json!({}), &[]),
            tool(
                "new",
                "Makes a request, which another agent carries out. That agent sees only this text.",
                json!({
                    "text": text("All that it has to know, in the language of the owner"),
                    "after": { "type": "integer", "description": "The number of the request that has to be over before" },
                }),
                &["text"],
            ),
            tool(
                "tell",
                "Adds something to a request, as if the owner had said it.",
                json!({ "request": request(), "text": text("What to add") }),
                &["request", "text"],
            ),
            tool(
                "pause",
                "Stops the work on a request. What is done stays.",
                json!({ "request": request() }),
                &["request"],
            ),
        ],
    }
}

fn tool(name: &str, says: &str, takes: Value, needs: &[&str]) -> Value {
    let schema = json!({ "type": "object", "properties": takes, "required": needs, "additionalProperties": false });
    json!({ "name": name, "description": says, "inputSchema": schema })
}
