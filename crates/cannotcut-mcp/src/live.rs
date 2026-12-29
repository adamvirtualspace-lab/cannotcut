//! Talking to the editor while it is open (see `cannotcut_control::Contact`).

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use cannotcut_control::Contact;
use serde_json::{Value, json};

/// How long to wait for the editor to answer the door.
const CONNECT_WAIT: Duration = Duration::from_millis(500);
/// How long a request may take: drawing a frame of a long project's clip can take a while.
const ANSWER_WAIT: Duration = Duration::from_secs(120);

pub struct Live {
    writer: TcpStream,
    reader: BufReader<TcpStream>,
    next_id: u64,
    open: bool,
    /// The editor is of another version than this program.
    pub differs: bool,
}

impl Live {
    /// The editor, if it is open and lets us in.
    pub fn connect() -> Option<Self> {
        let contact = Contact::read()?;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, contact.port));
        let stream = TcpStream::connect_timeout(&address, CONNECT_WAIT).ok()?;
        stream.set_read_timeout(Some(ANSWER_WAIT)).ok()?;
        let _ = stream.set_nodelay(true);
        let mut live = Self {
            writer: stream.try_clone().ok()?,
            reader: BufReader::new(stream),
            next_id: 0,
            open: true,
            differs: false,
        };
        live.send(&json!({ "token": contact.token })).ok()?;
        let hello = live.receive().ok()?;
        let build = hello.get("build").and_then(Value::as_str);
        live.differs = build != Some(cannotcut_control::build_mark().as_str());
        hello.get("hello").is_some().then_some(live)
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Asks the editor to carry out `tool`: its answer, or the error it gave; Err when the
    /// connection failed.
    pub fn call(&mut self, tool: &str, args: &Value) -> Result<Result<Value, String>, String> {
        self.next_id += 1;
        let id = self.next_id;
        let asked = self.send(&json!({ "id": id, "tool": tool, "args": args }));
        if let Err(error) = asked {
            self.open = false;
            return Err(error);
        }
        loop {
            let answer = match self.receive() {
                Ok(answer) => answer,
                Err(error) => {
                    self.open = false;
                    return Err(error);
                }
            };
            if answer.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = answer.get("error") {
                return Ok(Err(error.as_str().unwrap_or("the editor refused").to_string()));
            }
            return Ok(Ok(answer.get("ok").cloned().unwrap_or(Value::Null)));
        }
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        writeln!(self.writer, "{message}")
            .and_then(|()| self.writer.flush())
            .map_err(|error| error.to_string())
    }

    fn receive(&mut self) -> Result<Value, String> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => Err("the editor closed the connection".to_string()),
            Ok(_) => serde_json::from_str(&line).map_err(|error| error.to_string()),
            Err(error) => Err(error.to_string()),
        }
    }
}
