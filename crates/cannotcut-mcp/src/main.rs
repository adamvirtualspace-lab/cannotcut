//! cannotcut's MCP server: lets an AI agent (Claude Code, opencode, or any MCP client) look at
//! and edit cannotcut projects.
//!
//! The client starts this program and talks MCP over its standard input and output. When the
//! editor is open, every tool works on the project in its window, live, and can be undone
//! there; when it is not, on a project file, saved after every change.
//!
//! `CANNOTCUT_MCP_MODE=file` keeps to files even while the editor is open, and `live` only
//! works with the editor. A project file named as the first argument, or in
//! `CANNOTCUT_PROJECT`, is opened when working on files.

mod files;
mod live;

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use cannotcut_control::{Reply, tools};
use serde_json::{Value, json};

use files::FileHost;
use live::Live;

/// The MCP version answered with when the client asks for none this server knows.
const PROTOCOL_VERSION: &str = "2025-06-18";
const KNOWN_VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

const INSTRUCTIONS: &str = "Edits video in cannotcut. Call get_project first: it lists the tracks and clips with their numbers, and times in frames. Each change is one undo step. Use batch for several changes at once. Use render_frame to look at the result, and render_frames to see motion. When cannotcut's window is open the changes show up there live and are left for the user to save; otherwise a project file is edited and saved after each change (open_project or new_project picks it).";

const OTHER_VERSION: &str = "the cannotcut that is open and this MCP server are of different versions: some tools may be missing or refused. Rebuild or update both, then start them again.";

/// Which way the tools reach a project.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The editor when it is open, else files.
    Either,
    File,
    Live,
}

struct Server {
    mode: Mode,
    live: Option<Live>,
    files: FileHost,
}

impl Server {
    fn call(&mut self, tool: &str, args: &Value) -> Result<Value, String> {
        if self.mode != Mode::File {
            if self.live.as_ref().is_none_or(|live| !live.is_open()) {
                self.live = Live::connect();
            }
            if let Some(live) = &mut self.live {
                match live.call(tool, args) {
                    Ok(answer) => {
                        let differs = live.differs && tool == "get_project";
                        return answer.map(|mut answer| {
                            if let Some(answer) = answer.as_object_mut().filter(|_| differs) {
                                answer.insert("warning".to_string(), json!(OTHER_VERSION));
                            }
                            answer
                        });
                    }
                    // Gone while asked: closed, most likely. What was asked was meant for the
                    // project in its window, so it is not carried out on a file instead; the
                    // next request finds the editor again, or goes to a file.
                    Err(lost) => {
                        eprintln!("cannotcut-mcp: lost the editor: {lost}");
                        self.live = None;
                        return Err(format!(
                            "the connection to cannotcut was lost ({lost}), and this may not have been done: look at the project with get_project, then try again"
                        ));
                    }
                }
            }
            if self.mode == Mode::Live {
                return Err("cannotcut is not open: start it, then try again".to_string());
            }
        }
        loop {
            self.files.refresh();
            match cannotcut_control::run(&mut self.files, tool, args)? {
                Reply::Done(answer) => return Ok(answer),
                Reply::Work(work) => return work(),
                Reply::First(work) => {
                    if let Some(answer) = work()? {
                        return Ok(answer);
                    }
                }
            }
        }
    }
}

fn main() {
    let mode = match std::env::var("CANNOTCUT_MCP_MODE").as_deref() {
        Ok("file") | Ok("files") => Mode::File,
        Ok("live") => Mode::Live,
        _ => Mode::Either,
    };
    let project = std::env::args_os()
        .nth(1)
        .or_else(|| std::env::var_os("CANNOTCUT_PROJECT"))
        .map(PathBuf::from);
    let mut files = FileHost::new();
    if let Some(project) = project
        && let Err(error) = files.open_file(&project)
    {
        eprintln!("cannotcut-mcp: {error}");
    }
    let mut server = Server {
        mode,
        live: None,
        files,
    };

    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let answers: Vec<Value> = batch.iter().filter_map(|message| server.handle(message)).collect();
                (!answers.is_empty()).then_some(Value::Array(answers))
            }
            Ok(message) => server.handle(&message),
            Err(error) => Some(failure(Value::Null, -32700, &format!("not JSON: {error}"))),
        };
        if let Some(answer) = answer {
            let written = writeln!(stdout, "{answer}").and_then(|()| stdout.flush());
            if written.is_err() {
                break;
            }
        }
    }
}

impl Server {
    /// The answer to one JSON-RPC message; none to a notification.
    fn handle(&mut self, message: &Value) -> Option<Value> {
        let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
        let Some(id) = message.get("id").cloned() else {
            // Notifications, such as "initialized", need nothing back.
            return None;
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or_default();
                let version = if KNOWN_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSION };
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "cannotcut", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": INSTRUCTIONS,
                })
            }
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => {
                let tool = params.get("name").and_then(Value::as_str).unwrap_or_default();
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                match self.call(tool, &args) {
                    Ok(answer) => content(answer),
                    Err(error) => json!({
                        "content": [{ "type": "text", "text": error }],
                        "isError": true,
                    }),
                }
            }
            _ => return Some(failure(id, -32601, &format!("no method \"{method}\""))),
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }
}

/// A tool's answer as MCP content: a picture in it as an image of its own, the rest as text.
fn content(mut answer: Value) -> Value {
    let mut content = Vec::new();
    if let Some(Value::String(image)) = answer.as_object_mut().and_then(|answer| answer.remove("image")) {
        let mime = answer.get("mime").and_then(Value::as_str).unwrap_or("image/jpeg").to_string();
        content.push(json!({ "type": "image", "data": image, "mimeType": mime }));
    }
    tidy(&mut answer);
    content.push(json!({ "type": "text", "text": answer.to_string() }));
    json!({ "content": content, "isError": false })
}

/// Rounds numbers to four places: settings are kept as 32-bit floats, which come out as
/// 0.18000000715255737 and the like.
fn tidy(value: &mut Value) {
    match value {
        Value::Number(number) if !number.is_i64() && !number.is_u64() => {
            if let Some(float) = number.as_f64() {
                let rounded = (float * 10_000.0).round() / 10_000.0;
                if let Some(tidied) = serde_json::Number::from_f64(rounded) {
                    *number = tidied;
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(tidy),
        Value::Object(fields) => fields.values_mut().for_each(tidy),
        _ => {}
    }
}

fn failure(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
