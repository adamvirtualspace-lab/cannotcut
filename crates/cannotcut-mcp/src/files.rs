//! Editing a project file without the editor: each change is saved to the file at once.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use cannotcut_control::{ExportJob, Host, State};
use cannotcut_export::{Event, Export, Options};
use cannotcut_timeline::{ClipId, Edit, History, Rate, Timeline};
use serde_json::{Value, json};

/// The frame rate of a new project, until its first clip sets one; as in the editor.
const NEW_PROJECT_RATE: Rate = Rate::new(30, 1);

pub struct FileHost {
    history: History,
    path: Option<PathBuf>,
    /// The project as its file has it.
    unchanged: Timeline,
    /// When the file was last written or read here: a later change is someone else's.
    written: Option<SystemTime>,
    export: Arc<Mutex<Value>>,
    exporting: Option<Export>,
}

impl FileHost {
    pub fn new() -> Self {
        let timeline = Timeline::new("Untitled", NEW_PROJECT_RATE);
        Self {
            history: History::new(timeline.clone()),
            path: None,
            unchanged: timeline,
            written: None,
            export: Arc::new(Mutex::new(json!({ "state": "none", "about": "no export has been started" }))),
            exporting: None,
        }
    }

    pub fn open_file(&mut self, path: &Path) -> Result<(), String> {
        let timeline = Timeline::load(path).map_err(|error| format!("{}: {error}", path.display()))?;
        self.history = History::new(timeline.clone());
        self.unchanged = timeline;
        self.path = Some(path.to_path_buf());
        self.written = modified(path);
        Ok(())
    }

    /// Reads the file again if something else changed it since.
    pub fn refresh(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let now = modified(&path);
        if now.is_some() && now != self.written && self.open_file(&path).is_err() {
            // Half written, say: what is here stays until it reads.
            self.written = now;
        }
    }

    fn unsaved(&self) -> bool {
        !self.unchanged.same_as(self.history.timeline())
    }

    /// Writes what has changed to the file, when there is one.
    fn keep(&mut self) -> Result<(), String> {
        if let Some(path) = self.path.clone()
            && self.unsaved()
        {
            self.write(&path)?;
        }
        Ok(())
    }

    fn write(&mut self, path: &Path) -> Result<(), String> {
        let timeline = self.history.timeline().clone();
        timeline.save(path).map_err(|error| format!("{}: {error}", path.display()))?;
        self.unchanged = timeline;
        self.path = Some(path.to_path_buf());
        self.written = modified(path);
        Ok(())
    }

    fn refuse_unsaved(&self) -> Result<(), String> {
        if self.unsaved() {
            return Err("the project open has changes that are in no file: save it first (save with a path)".to_string());
        }
        Ok(())
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|metadata| metadata.modified()).ok()
}

impl Host for FileHost {
    fn timeline(&self) -> &Timeline {
        self.history.timeline()
    }

    fn folder(&self) -> Option<PathBuf> {
        self.path.as_deref().and_then(Path::parent).map(Path::to_path_buf)
    }

    fn apply(&mut self, edit: &Edit) -> Result<Option<ClipId>, String> {
        let created = self.history.apply(edit).map_err(|error| error.to_string())?;
        self.keep()?;
        Ok(created)
    }

    fn restart_at(&mut self, rate: Rate) {
        let name = self.history.timeline().name.clone();
        self.history = History::new(Timeline::new(name, rate));
    }

    fn undo(&mut self) -> Option<&'static str> {
        let label = self.history.undo_label()?;
        self.history.undo().then_some(label)?;
        self.keep().ok()?;
        Some(label)
    }

    fn redo(&mut self) -> Option<&'static str> {
        let label = self.history.redo_label()?;
        self.history.redo().then_some(label)?;
        self.keep().ok()?;
        Some(label)
    }

    fn save(&mut self, path: Option<PathBuf>) -> Result<PathBuf, String> {
        let path = path
            .or_else(|| self.path.clone())
            .ok_or("the project has no file yet: give a path ending in .otio")?;
        self.write(&path)?;
        Ok(path)
    }

    fn open(&mut self, path: &Path) -> Result<(), String> {
        self.refuse_unsaved()?;
        self.open_file(path)
    }

    fn new_project(&mut self, name: &str, path: Option<PathBuf>) -> Result<(), String> {
        self.refuse_unsaved()?;
        let timeline = Timeline::new(name, NEW_PROJECT_RATE);
        self.history = History::new(timeline.clone());
        self.unchanged = timeline;
        self.path = None;
        self.written = None;
        if let Some(path) = path {
            self.write(&path)?;
        }
        Ok(())
    }

    fn state(&self) -> State {
        State {
            mode: "file",
            path: self.path.clone(),
            saved: !self.unsaved(),
            playhead: None,
            undo: self.history.undo_label(),
            redo: self.history.redo_label(),
            inside: Vec::new(),
        }
    }

    fn export(&mut self, job: ExportJob) -> Result<Value, String> {
        let running = self.export.lock().map(|state| state["state"] == "running").unwrap_or(false);
        if running {
            return Err("an export is already under way: export_status follows it".to_string());
        }
        let mut options = Options::default();
        if let Some(resolution) = job.resolution {
            options.resolution = resolution;
        }
        if let Some(quality) = job.quality {
            options.quality = quality;
        }
        let path = job.path.clone();
        let total = self.history.timeline().duration();
        if let Ok(mut state) = self.export.lock() {
            *state = json!({ "state": "running", "path": path, "done": 0, "total": total });
        }
        let shared = self.export.clone();
        self.exporting = Some(Export::start(
            self.history.timeline().clone(),
            self.folder(),
            job.path,
            options,
            move |event| {
                let Ok(mut state) = shared.lock() else {
                    return;
                };
                match event {
                    Event::Started { width, height, encoder } => {
                        state["width"] = json!(width);
                        state["height"] = json!(height);
                        state["encoder"] = json!(encoder);
                    }
                    Event::Progress { done, total } => {
                        state["done"] = json!(done);
                        state["total"] = json!(total);
                    }
                    Event::Finished(Ok(summary)) => {
                        state["state"] = json!("finished");
                        state["seconds"] = json!((summary.took.as_secs_f64() * 10.0).round() / 10.0);
                    }
                    Event::Finished(Err(error)) => {
                        state["state"] = json!("failed");
                        state["error"] = json!(error);
                    }
                }
            },
        ));
        Ok(json!({ "started": path, "frames": total, "about": "export_status follows it" }))
    }

    fn export_status(&self) -> Value {
        self.export.lock().map(|state| state.clone()).unwrap_or(Value::Null)
    }
}
