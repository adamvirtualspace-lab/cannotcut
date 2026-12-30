//! Lets other programs edit what is open, such as an AI agent through `cannotcut-mcp`: the
//! editor listens on this computer only, at a port it writes in a contact file with a secret
//! token (see `cannotcut_control::Contact`). Each request is carried out here as the user's
//! own edits are, one step to undo.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use cannotcut_control::{Contact, ExportJob, Host, Reply, State, contact_path, random_token};
use cannotcut_timeline::{ClipId, Edit, Timeline};
use iced::Subscription;
use iced::Task;
use iced::futures::channel::mpsc;
use serde_json::{Value, json};

use crate::{App, EMPTY_PROJECT_RATE, Message, SavedProject};

/// How long a program has to give the token once it connects.
const TOKEN_WAIT: Duration = Duration::from_secs(5);
/// How long a request may take here before the program is told the editor did not answer.
const ANSWER_WAIT: Duration = Duration::from_secs(110);

/// A request from another program, and where its answer goes.
#[derive(Clone)]
pub struct Request {
    tool: String,
    args: Value,
    reply: std::sync::mpsc::Sender<Result<Value, String>>,
}

/// The requests that come in, as messages.
pub fn subscription() -> Subscription<Message> {
    Subscription::run(listen)
}

fn listen() -> mpsc::UnboundedReceiver<Message> {
    let (sender, receiver) = mpsc::unbounded();
    let started = std::thread::Builder::new()
        .name("cannotcut-control".to_string())
        .spawn(move || serve(sender));
    if let Err(error) = started {
        eprintln!("control: {error}");
    }
    receiver
}

/// Listens, and writes where in the contact file.
fn serve(sender: mpsc::UnboundedSender<Message>) {
    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("control: cannot listen: {error}");
            return;
        }
    };
    let Ok(address) = listener.local_addr() else {
        return;
    };
    let token = random_token();
    let contact = Contact {
        port: address.port(),
        token: token.clone(),
        pid: std::process::id(),
    };
    if let Some(path) = contact_path() {
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, contact.value().to_string()));
        if let Err(error) = written {
            eprintln!("control: cannot write {}: {error}", path.display());
            return;
        }
    }
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let (sender, token) = (sender.clone(), token.clone());
        let _ = std::thread::Builder::new()
            .name("cannotcut-control-link".to_string())
            .spawn(move || {
                let _ = serve_one(stream, &token, &sender);
            });
    }
}

/// Answers one program's requests until it goes.
fn serve_one(stream: TcpStream, token: &str, sender: &mpsc::UnboundedSender<Message>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(TOKEN_WAIT))?;
    let _ = stream.set_nodelay(true);
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let hello: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    if hello.get("token").and_then(Value::as_str) != Some(token) {
        return Ok(());
    }
    // On the reader itself: on Windows a clone of a socket keeps a time limit of its own, and a
    // program that asked for nothing for a while would be cut off.
    reader.get_ref().set_read_timeout(None)?;
    writeln!(writer, "{}", json!({ "hello": "cannotcut", "version": env!("CARGO_PKG_VERSION"), "build": cannotcut_control::build_mark() }))?;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(error) => {
                writeln!(writer, "{}", json!({ "id": null, "error": format!("not JSON: {error}") }))?;
                continue;
            }
        };
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let (reply, answer) = std::sync::mpsc::channel();
        let request = Request {
            tool: message.get("tool").and_then(Value::as_str).unwrap_or_default().to_string(),
            args: message.get("args").cloned().unwrap_or_else(|| json!({})),
            reply,
        };
        if sender.unbounded_send(Message::Control(request)).is_err() {
            return Ok(());
        }
        let response = match answer.recv_timeout(ANSWER_WAIT) {
            Ok(Ok(value)) => json!({ "id": id, "ok": value }),
            Ok(Err(error)) => json!({ "id": id, "error": error }),
            Err(_) => json!({ "id": id, "error": "the editor did not answer in time" }),
        };
        writeln!(writer, "{response}")?;
        writer.flush()?;
    }
}

/// Takes the contact file away as the editor closes, unless another editor wrote it since.
pub fn forget_contact() {
    let Some(path) = contact_path() else {
        return;
    };
    if Contact::read().is_some_and(|contact| contact.pid == std::process::id()) {
        let _ = std::fs::remove_file(path);
    }
}

impl App {
    /// Carries out a request from another program, and answers it.
    pub(crate) fn control(&mut self, request: Request) -> Task<Message> {
        let mut host = Live { app: self, tasks: Vec::new() };
        let result = cannotcut_control::run(&mut host, &request.tool, &request.args);
        let tasks = host.tasks;
        match result {
            Ok(Reply::Done(answer)) => {
                let _ = request.reply.send(Ok(answer));
            }
            Ok(Reply::Work(work)) => {
                // Drawn away from the window, which goes on being used meanwhile.
                let reply = request.reply.clone();
                let started = std::thread::Builder::new()
                    .name("cannotcut-still".to_string())
                    .spawn(move || {
                        let _ = reply.send(work());
                    });
                if let Err(error) = started {
                    let _ = request.reply.send(Err(error.to_string()));
                }
            }
            Ok(Reply::First(work)) => {
                let project = self.nest_step;
                return crate::sound_tab::off_thread(work, move |done| match done {
                    Ok(None) => Message::ControlAgain(project, request.clone()),
                    Ok(Some(answer)) => {
                        let _ = request.reply.send(Ok(answer));
                        Message::Ignored
                    }
                    Err(error) => {
                        let _ = request.reply.send(Err(error));
                        Message::Ignored
                    }
                });
            }
            Err(error) => {
                let _ = request.reply.send(Err(error));
            }
        }
        Task::batch(tasks)
    }

    /// Carries out a request whose work beforehand is done, unless its clips' numbers mean
    /// others by now: those of another project.
    pub(crate) fn control_again(&mut self, project: u64, request: Request) -> Task<Message> {
        if project == self.nest_step {
            return self.control(request);
        }
        let error = "another project was opened in cannotcut meanwhile: nothing was changed".to_string();
        let _ = request.reply.send(Err(error));
        Task::none()
    }
}

/// The editor as a [`Host`]: what changes goes through its history, and shows at once.
struct Live<'a> {
    app: &'a mut App,
    tasks: Vec<Task<Message>>,
}

impl Live<'_> {
    fn refuse_unsaved(&self) -> Result<(), String> {
        if self.app.unsaved().is_empty() {
            Ok(())
        } else {
            Err("the project open in cannotcut has unsaved changes: save it first (or ask the user to)".to_string())
        }
    }

    fn changed(&mut self, what: &str) {
        self.app.notice = None;
        self.app.agent_note = Some(format!("AI agent: {what}"));
        let task = self.app.timeline_changed();
        self.tasks.push(task);
    }
}

impl Host for Live<'_> {
    fn timeline(&self) -> &Timeline {
        self.app.history.timeline()
    }

    fn folder(&self) -> Option<PathBuf> {
        self.app.project_folder.clone()
    }

    fn apply(&mut self, edit: &Edit) -> Result<Option<ClipId>, String> {
        self.app.typing = None;
        let created = self.app.history.apply(edit).map_err(|error| error.to_string())?;
        if let Some(created) = created {
            // As a clip the user adds, the new one is selected.
            self.app.selected = vec![created];
        }
        self.changed(edit.label());
        Ok(created)
    }

    fn undo(&mut self) -> Option<&'static str> {
        let label = self.app.history.undo_label()?;
        self.app.history.undo().then_some(())?;
        self.changed(&format!("Undo {label}"));
        Some(label)
    }

    fn redo(&mut self) -> Option<&'static str> {
        let label = self.app.history.redo_label()?;
        self.app.history.redo().then_some(())?;
        self.changed(&format!("Redo {label}"));
        Some(label)
    }

    fn save(&mut self, path: Option<PathBuf>) -> Result<PathBuf, String> {
        let app = &mut *self.app;
        let (level, timeline) = app.file_level();
        let path = path
            .or_else(|| app.level_path(level).map(Path::to_path_buf))
            .ok_or("the project has no file yet: give a path ending in .otio")?;
        timeline.save(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        app.agent_note = Some(format!("AI agent: saved {}", path.display()));
        let step = app.nest_step;
        app.project_saved(SavedProject {
            path: path.clone(),
            level,
            step,
            timeline,
        });
        Ok(path)
    }

    fn open(&mut self, path: &Path) -> Result<(), String> {
        self.refuse_unsaved()?;
        let timeline = Timeline::load(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let task = self.app.adopt_project(Some(path.to_path_buf()), timeline);
        self.tasks.push(task);
        Ok(())
    }

    fn new_project(&mut self, name: &str, path: Option<PathBuf>) -> Result<(), String> {
        self.refuse_unsaved()?;
        let task = self.app.adopt_project(None, Timeline::new(name, EMPTY_PROJECT_RATE));
        self.app.timeline_view = None;
        self.tasks.push(task);
        if let Some(path) = path {
            self.save(Some(path))?;
        }
        Ok(())
    }

    fn state(&self) -> State {
        let app = &*self.app;
        let inside = app
            .parents
            .iter()
            .filter_map(|parent| parent.history.timeline().clip(parent.entered))
            .map(|(_, clip, _)| clip.name.clone())
            .collect();
        State {
            mode: "live",
            path: app.own_file().map(Path::to_path_buf),
            saved: app.unsaved().is_empty(),
            playhead: Some(app.playhead),
            undo: app.history.undo_label(),
            redo: app.history.redo_label(),
            inside,
        }
    }

    fn export(&mut self, job: ExportJob) -> Result<Value, String> {
        if self.app.exporting.is_some() {
            return Err("an export is already under way: export_status follows it".to_string());
        }
        let mut options = self.app.settings.export;
        if let Some(resolution) = job.resolution {
            options.resolution = resolution;
        }
        if let Some(quality) = job.quality {
            options.quality = quality;
        }
        let frames = self.app.history.timeline().duration();
        let task = self.app.export_with(job.path.clone(), options);
        self.tasks.push(task);
        Ok(json!({ "started": job.path, "frames": frames, "about": "export_status follows it; cannotcut shows its progress too" }))
    }

    fn seek(&mut self, frame: i64) -> Result<i64, String> {
        let task = self.app.move_playhead(frame);
        self.tasks.push(task);
        Ok(self.app.playhead)
    }

    fn play(&mut self, on: bool) -> Result<(), String> {
        if on && self.app.history.timeline().duration() == 0 {
            return Err("the timeline is empty: there is nothing to play".to_string());
        }
        if self.app.playback.is_some() != on {
            let task = self.app.handle(Message::PlayToggled);
            self.tasks.push(task);
        }
        Ok(())
    }

    fn export_status(&self) -> Value {
        match &self.app.exporting {
            Some(exporting) => json!({
                "state": "running",
                "path": exporting.path,
                "done": exporting.done,
                "total": exporting.total,
                "encoder": exporting.encoder,
            }),
            None => self
                .app
                .export_outcome
                .clone()
                .unwrap_or_else(|| json!({ "state": "none", "about": "no export has been started" })),
        }
    }
}
