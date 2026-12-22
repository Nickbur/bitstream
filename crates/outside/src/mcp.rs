//! `<app>-do mcp`: the same commands for chats and assistants that have no
//! terminal, over the Model Context Protocol on stdin and stdout
//! (ai-control.md §6). Three tools: the app's state, the help, and a command
//! in the words the command line takes.

use crate::App;
use crate::console::{Reading, respond};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::{BufRead, Write};

/// The versions of the protocol this server speaks, the newest first.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// Serve one client until it closes stdin.
pub fn serve<C: Serialize>(
    app: &App,
    about: &str,
    read: &Reading<C>,
    input: impl BufRead,
    mut output: impl Write,
) {
    for line in input.lines() {
        let Ok(line) = line else {
            return;
        };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(message) => answer(app, about, read, &message),
            Err(e) => Some(error(Value::Null, -32700, &format!("Parse error: {e}"))),
        };
        if let Some(reply) = reply {
            let sent = writeln!(output, "{reply}").and_then(|()| output.flush());
            if sent.is_err() {
                return;
            }
        }
    }
}

/// The reply to one message; none to a notification.
fn answer<C: Serialize>(
    app: &App,
    about: &str,
    read: &Reading<C>,
    message: &Value,
) -> Option<Value> {
    let id = message.get("id")?.clone();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match message.get("method").and_then(Value::as_str) {
        Some("initialize") => {
            let asked = params["protocolVersion"].as_str().unwrap_or(VERSIONS[0]);
            let version = VERSIONS
                .into_iter()
                .find(|known| *known == asked)
                .unwrap_or(VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": app.program, "version": env!("CARGO_PKG_VERSION") },
                "instructions": about,
            })
        }
        Some("ping") => json!({}),
        Some("tools/list") => json!({ "tools": tools(app) }),
        Some("tools/call") => call(app, read, &params),
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn tools(app: &App) -> Value {
    let name = app.name;
    json!([
        {
            "name": "state",
            "description": format!("How {name} stands now. Starts nothing."),
            "inputSchema": { "type": "object", "properties": {} },
        },
        {
            "name": "help",
            "description": format!("The commands of {name}, or one of them with its options and examples."),
            "inputSchema": {
                "type": "object",
                "properties": { "command": { "type": "string", "description": "One command, like \"list\"" } },
            },
        },
        {
            "name": "run",
            "description": format!("Tells {name} to do something, in the words of its command line, like \"volume 35\" or \"list --genre jazz --count 20\". Quote a value of several words. The answer is the app's JSON."),
            "inputSchema": {
                "type": "object",
                "properties": { "command": { "type": "string" } },
                "required": ["command"],
            },
        },
    ])
}

fn call<C: Serialize>(app: &App, read: &Reading<C>, params: &Value) -> Value {
    let argument = |name: &str| params["arguments"][name].as_str().map(str::to_string);
    let words = match params["name"].as_str() {
        Some("state") => vec!["state".to_string()],
        Some("help") => std::iter::once("help".to_string())
            .chain(argument("command"))
            .collect(),
        Some("run") => words(&argument("command").unwrap_or_default()),
        _ => {
            return json!({
                "content": [{ "type": "text", "text": "There is no such tool: state, help and run are." }],
                "isError": true,
            });
        }
    };
    let answer = respond(app, words, read);
    let failed = !matches!(answer, crate::Answer::Done(_));
    json!({
        "content": [{ "type": "text", "text": serde_json::to_string(&answer).expect("an answer is plain data") }],
        "isError": failed,
    })
}

/// A line taken apart as a shell does: spaces between words, and double or
/// single quotes around a word with spaces.
pub(crate) fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    for letter in line.chars() {
        match (quote, letter) {
            (Some(open), _) if letter == open => quote = None,
            (Some(_), _) => word.push(letter),
            (None, '"' | '\'') => {
                quote = Some(letter);
                started = true;
            }
            (None, letter) if letter.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, letter) => {
                word.push(letter);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Door, Request};

    fn app(test: &str) -> App {
        App {
            name: "Kobza",
            id: format!("net.burakov.test-{}-mcp-{test}", std::process::id()).leak(),
            program: "kobza",
            quiet: "--minimized",
        }
    }

    /// The app's own reading of words: "state" doesn't start it, the rest
    /// are commands of their words joined.
    fn read(words: &[String]) -> Result<Request<String>, String> {
        match words {
            [] => Err("no words".into()),
            [first, ..] if first == "help" => Ok(Request::Known(json!(words.join(" ")))),
            _ => Ok(Request::Command {
                command: words.join(" "),
                start: words != ["state"],
                long: false,
            }),
        }
    }

    fn talk(app: &App, messages: &[Value]) -> Vec<Value> {
        let input: String = messages
            .iter()
            .map(|message| format!("{message}\n"))
            .collect();
        let mut output = Vec::new();
        serve(app, "Plays music.", &read, input.as_bytes(), &mut output);
        String::from_utf8(output)
            .expect("text")
            .lines()
            .map(|line| serde_json::from_str(line).expect("JSON"))
            .collect()
    }

    fn request(id: u64, method: &str, params: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    #[test]
    fn a_client_is_greeted_with_the_tools_and_notifications_get_no_reply() {
        let replies = talk(
            &app("greeting"),
            &[
                request(1, "initialize", json!({ "protocolVersion": "2025-03-26" })),
                json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
                request(2, "tools/list", json!({})),
                request(3, "ping", json!({})),
                request(4, "resources/list", json!({})),
            ],
        );
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(replies[0]["result"]["serverInfo"]["name"], "kobza");
        assert_eq!(replies[0]["result"]["instructions"], "Plays music.");
        let names: Vec<&str> = replies[1]["result"]["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        assert_eq!(names, ["state", "help", "run"]);
        assert_eq!(replies[2]["result"], json!({}));
        assert_eq!(replies[3]["error"]["code"], -32601);
        let old = talk(
            &app("old"),
            &[request(
                1,
                "initialize",
                json!({ "protocolVersion": "1999-01-01" }),
            )],
        );
        assert_eq!(old[0]["result"]["protocolVersion"], VERSIONS[0]);
    }

    #[test]
    fn the_tools_hand_their_words_to_the_app_and_its_answer_back() {
        let app = app("tools");
        let door = Door::<String>::open(app.id).expect("a door");
        std::thread::spawn(move || {
            loop {
                for call in door.calls() {
                    let heard = json!({ "heard": call.command });
                    call.answer(crate::Answer::Done(heard));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let call = |id: u64, name: &str, arguments: Value| {
            request(
                id,
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
        };
        let replies = talk(
            &app,
            &[
                call(
                    1,
                    "run",
                    json!({ "command": "list --search \"okean elzy\"" }),
                ),
                call(2, "state", json!({})),
                call(3, "help", json!({ "command": "list" })),
                call(4, "dance", json!({})),
                call(5, "run", json!({})),
            ],
        );
        let text = |reply: &Value| {
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        assert_eq!(
            text(&replies[0]),
            r#"{"done":{"heard":"list --search okean elzy"}}"#
        );
        assert_eq!(replies[0]["result"]["isError"], false);
        assert_eq!(text(&replies[1]), r#"{"done":{"heard":"state"}}"#);
        assert_eq!(text(&replies[2]), r#"{"done":"help list"}"#);
        assert_eq!(replies[3]["result"]["isError"], true);
        assert_eq!(text(&replies[4]), r#"{"misunderstood":"no words"}"#);
        assert_eq!(replies[4]["result"]["isError"], true);
    }

    #[test]
    fn a_line_that_is_no_json_is_answered_with_a_parse_error() {
        let mut output = Vec::new();
        serve(
            &app("parse"),
            "",
            &read,
            "{not json\n\n".as_bytes(),
            &mut output,
        );
        let reply: Value = serde_json::from_slice(&output).expect("JSON");
        assert_eq!(reply["error"]["code"], -32700);
    }

    #[test]
    fn words_are_taken_apart_as_a_shell_does() {
        assert_eq!(
            words("  add \"D:/My Music\" --play "),
            ["add", "D:/My Music", "--play"]
        );
        assert_eq!(
            words("set-tags 1 --title ''"),
            ["set-tags", "1", "--title", ""]
        );
        assert_eq!(
            words("preset save 'Late night'"),
            ["preset", "save", "Late night"]
        );
        assert!(words("   ").is_empty());
    }
}
