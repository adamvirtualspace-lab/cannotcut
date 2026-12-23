//! What other programs can ask of cannotcut, such as an AI agent through the MCP server, and
//! how they reach an editor that is running.
//!
//! A request is a tool's name and its arguments, as JSON; [`run`] carries it out on a
//! [`Host`]: the editor's window, or a project file opened without it. Every change is one
//! [`Edit`], so it can be undone as one.

mod args;
mod change;
mod link;
mod read;
mod tools;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cannotcut_export::{Quality, Resolution};
use cannotcut_timeline::{Asset, ClipId, Edit, Media, Nested, Rate, Timeline};
use serde_json::{Value, json};

pub use link::{Contact, PORTABLE_FILE, base64, contact_path, random_token, settings_folder};
pub use tools::tools;

use args::Args;

/// The longest side of a frame drawn for a look at it, unless asked otherwise.
pub const STILL_SIZE: u32 = 960;
/// The longest side asked for at most.
const MOST_STILL_SIZE: u32 = 1920;

/// Where a request is carried out: the editor's window, or a project file.
pub trait Host {
    /// The project being edited.
    fn timeline(&self) -> &Timeline;
    /// Where its file is, which relative paths start from.
    fn folder(&self) -> Option<PathBuf>;
    /// Makes the change, as one step to undo; gives the clip it made, if any.
    fn apply(&mut self, edit: &Edit) -> Result<Option<ClipId>, String>;
    /// Takes back the last change; gives what it was called.
    fn undo(&mut self) -> Option<&'static str>;
    /// Makes the last change taken back again; gives what it was called.
    fn redo(&mut self) -> Option<&'static str>;
    /// Saves the project to `path`, or else to its file; gives where it went.
    fn save(&mut self, path: Option<PathBuf>) -> Result<PathBuf, String>;
    /// Opens the project at `path` in place of this one, which must be saved.
    fn open(&mut self, path: &Path) -> Result<(), String>;
    /// Starts a new, empty project in place of this one, which must be saved; saved at `path`
    /// at once when given.
    fn new_project(&mut self, name: &str, path: Option<PathBuf>) -> Result<(), String>;
    /// How things stand.
    fn state(&self) -> State;
    /// Starts making the project into a film.
    fn export(&mut self, job: ExportJob) -> Result<Value, String>;
    /// How the last export is getting on, or how it ended.
    fn export_status(&self) -> Value;
}

/// How things stand with a host.
pub struct State {
    /// "live" for the editor's window, "file" for a project file.
    pub mode: &'static str,
    pub path: Option<PathBuf>,
    /// Whether the project is as its file has it.
    pub saved: bool,
    /// The frame the editor's playhead is on.
    pub playhead: Option<i64>,
    pub undo: Option<&'static str>,
    pub redo: Option<&'static str>,
    /// The compound clips stepped into, outermost first, when the editor shows one's inside.
    pub inside: Vec<String>,
}

/// What a request gives back.
pub enum Reply {
    /// Its answer.
    Done(Value),
    /// A frame to draw, which takes a moment: the host draws it where it will.
    Render(RenderJob),
}

/// A frame to draw for a look at it.
pub struct RenderJob {
    pub timeline: Timeline,
    pub folder: Option<PathBuf>,
    pub frame: i64,
    pub longest: u32,
}

impl RenderJob {
    /// Draws it: the answer holds the picture as a JPEG file in base 64.
    pub fn run(self) -> Result<Value, String> {
        let still = cannotcut_export::still(&self.timeline, self.folder.as_deref(), self.frame, self.longest)?;
        Ok(json!({
            "frame": self.frame,
            "width": still.width,
            "height": still.height,
            "mime": "image/jpeg",
            "image": base64(&still.jpeg),
        }))
    }
}

/// A film to make.
pub struct ExportJob {
    pub path: PathBuf,
    /// Those the host uses unless given.
    pub resolution: Option<Resolution>,
    pub quality: Option<Quality>,
}

/// Carries out the tool `tool` with `args` on `host`.
pub fn run(host: &mut dyn Host, tool: &str, args: &Value) -> Result<Reply, String> {
    tools::check(tool, args)?;
    let args = Args::new(args)?;
    let done = match tool {
        "get_project" => read::project(host),
        "get_clip" => read::clip(host.timeline(), args.clip_id()?)?,
        "list_options" => read::options(args.text("topic")?.unwrap_or("all"))?,
        "media_info" => read::media_info(&resolve(host, args.need_text("path")?)?)?,
        "render_frame" => {
            let frame = match args.int("frame")? {
                Some(frame) => frame,
                None => host.state().playhead.unwrap_or(0),
            };
            let longest = args.int("size")?.map_or(STILL_SIZE, |size| size.clamp(64, i64::from(MOST_STILL_SIZE)) as u32);
            if host.timeline().duration() == 0 {
                return Err("the timeline is empty: there is no frame to draw".to_string());
            }
            return Ok(Reply::Render(RenderJob {
                timeline: host.timeline().clone(),
                folder: host.folder(),
                frame,
                longest,
            }));
        }
        "undo" => match host.undo() {
            Some(label) => json!({ "undone": label, "state": read::state(host) }),
            None => return Err("there is nothing to undo".to_string()),
        },
        "redo" => match host.redo() {
            Some(label) => json!({ "redone": label, "state": read::state(host) }),
            None => return Err("there is nothing to redo".to_string()),
        },
        "save" => {
            let path = args.text("path")?.map(|path| resolve(host, path)).transpose()?;
            let saved = host.save(path)?;
            json!({ "saved": saved })
        }
        "open_project" => {
            let path = resolve(host, args.need_text("path")?)?;
            host.open(&path)?;
            read::project(host)
        }
        "new_project" => {
            let path = args.text("path")?.map(|path| resolve(host, path)).transpose()?;
            let name = args.text("name")?.map(str::to_string).or_else(|| {
                path.as_ref().and_then(|path| path.file_stem()).map(|stem| stem.to_string_lossy().into_owned())
            });
            host.new_project(name.as_deref().unwrap_or("Untitled"), path)?;
            read::project(host)
        }
        "export" => {
            let path = resolve(host, args.need_text("path")?)?;
            let resolution = match args.text("resolution")? {
                Some(key) => Some(Resolution::from_key(key).ok_or_else(|| {
                    format!("resolution \"{key}\" is not one: \"original\", or the shorter side in pixels such as \"1080\"")
                })?),
                None => None,
            };
            let quality = match args.text("quality")? {
                Some(key) => Some(Quality::from_key(key).ok_or_else(|| {
                    format!("quality \"{key}\" is not one: \"lower\", \"recommended\" or \"higher\"")
                })?),
                None => None,
            };
            if host.timeline().duration() == 0 {
                return Err("the timeline is empty: there is nothing to export".to_string());
            }
            host.export(ExportJob { path, resolution, quality })?
        }
        "export_status" => host.export_status(),
        _ => change::run(host, tool, &args)?,
    };
    Ok(Reply::Done(done))
}

/// The media file or project at `path`, as media to have at hand in a project running at `rate`.
/// Takes opening it: call it off the UI thread.
pub fn import(path: &Path, rate: Rate) -> Result<Asset, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // Written down as where it is, not from wherever the program was started.
    let path = std::path::absolute(path).map_err(|error| format!("{name}: {error}"))?;
    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("otio")) {
        let nested = Nested::load(&path).map_err(|error| format!("{name}: {error}"))?;
        return Ok(Asset { media: Arc::new(Media::from_project(&path, nested)), sound: false });
    }
    let facts = cannotcut_media::probe(&path).map_err(|error| format!("{name}: {error}"))?;
    // Sound has no frames of its own: it is kept at the project's rate.
    let (rate, frames) = if facts.has_pictures {
        let own = facts.frame_rate;
        (Rate::new(own.num.max(1) as u32, own.den.max(1) as u32), facts.frame_count as i64)
    } else {
        (rate, (facts.seconds * rate.as_f64()).ceil() as i64)
    };
    if frames <= 0 {
        return Err(format!("{name} has nothing to play"));
    }
    Ok(Asset { media: Arc::new(Media::from_path(&path, rate, frames)), sound: !facts.has_pictures })
}

/// `path` as a full path: one that is not is taken from the project's folder.
fn resolve(host: &dyn Host, path: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        return Ok(path);
    }
    match host.folder() {
        Some(folder) => Ok(folder.join(path)),
        None => Err(format!(
            "\"{}\" is not a full path, and the project has no file to start from: give a full path",
            path.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cannotcut_timeline::History;

    /// A project in memory.
    struct Memory {
        history: History,
    }

    impl Host for Memory {
        fn timeline(&self) -> &Timeline {
            self.history.timeline()
        }
        fn folder(&self) -> Option<PathBuf> {
            None
        }
        fn apply(&mut self, edit: &Edit) -> Result<Option<ClipId>, String> {
            self.history.apply(edit).map_err(|error| error.to_string())
        }
        fn undo(&mut self) -> Option<&'static str> {
            let label = self.history.undo_label()?;
            self.history.undo().then_some(label)
        }
        fn redo(&mut self) -> Option<&'static str> {
            let label = self.history.redo_label()?;
            self.history.redo().then_some(label)
        }
        fn save(&mut self, _: Option<PathBuf>) -> Result<PathBuf, String> {
            Err("no files here".to_string())
        }
        fn open(&mut self, _: &Path) -> Result<(), String> {
            Err("no files here".to_string())
        }
        fn new_project(&mut self, name: &str, _: Option<PathBuf>) -> Result<(), String> {
            self.history = History::new(Timeline::new(name, Rate::new(30, 1)));
            Ok(())
        }
        fn state(&self) -> State {
            State {
                mode: "memory",
                path: None,
                saved: false,
                playhead: Some(0),
                undo: self.history.undo_label(),
                redo: self.history.redo_label(),
                inside: Vec::new(),
            }
        }
        fn export(&mut self, _: ExportJob) -> Result<Value, String> {
            Err("no films here".to_string())
        }
        fn export_status(&self) -> Value {
            Value::Null
        }
    }

    fn memory() -> Memory {
        Memory { history: History::new(Timeline::new("Test", Rate::new(30, 1))) }
    }

    fn call(host: &mut Memory, tool: &str, args: Value) -> Result<Value, String> {
        match run(host, tool, &args)? {
            Reply::Done(answer) => Ok(answer),
            Reply::Render(_) => Err("drawn".to_string()),
        }
    }

    #[test]
    fn text_goes_in_and_takes_a_look() {
        let mut host = memory();
        let added = call(&mut host, "add_text", json!({ "text": "Hi", "at": 15, "duration": 45, "color": "#ff000080" })).unwrap();
        let clip = added["clip"].as_u64().unwrap();
        assert_eq!((added["start"].as_i64(), added["end"].as_i64()), (Some(15), Some(60)));
        call(&mut host, "set_transform", json!({ "clip": clip, "scale": 0.5, "y": 0.25 })).unwrap();
        call(&mut host, "set_style", json!({ "clip": clip, "shadow": { "distance": 0.03 } })).unwrap();
        call(&mut host, "set_text_animation", json!({ "clip": clip, "slot": "in", "preset": "typewriter" })).unwrap();
        let shown = call(&mut host, "get_clip", json!({ "clip": clip })).unwrap();
        assert_eq!(shown["title"]["color"], "#ff000080");
        assert_eq!(shown["transform"]["scale_x"], 0.5);
        assert_eq!(shown["style"]["shadow"]["on"], true);
        assert!(shown["text_animation"]["in"].is_object());
        // Each change is one step to undo.
        assert_eq!(call(&mut host, "undo", json!({})).unwrap()["undone"], "Text animation");
        let shown = call(&mut host, "get_clip", json!({ "clip": clip })).unwrap();
        assert!(shown["text_animation"].get("in").is_none());
    }

    #[test]
    fn keyframes_are_put_at_project_frames_and_keyed_numbers_are_kept_to_them() {
        let mut host = memory();
        let clip = call(&mut host, "add_text", json!({ "text": "Hi", "at": 30, "duration": 60 })).unwrap()["clip"].clone();
        call(&mut host, "set_keyframe", json!({ "clip": clip, "property": "transform.x", "frame": 30, "value": -0.4 })).unwrap();
        call(&mut host, "set_keyframe", json!({ "clip": clip, "property": "transform.x", "frame": 60, "value": 0.4 })).unwrap();
        let shown = call(&mut host, "get_clip", json!({ "clip": clip })).unwrap();
        assert_eq!(shown["keyframes"]["transform.x"], json!([[30, -0.4f32], [60, 0.4f32]]));
        let (_, placed, start) = host.timeline().clip(ClipId::from_number(clip.as_u64().unwrap())).unwrap();
        assert!((placed.transform_at(45 - start).x).abs() < 1e-6);
        assert!(call(&mut host, "set_transform", json!({ "clip": clip, "x": 0.1 })).unwrap_err().contains("keyframes"));
        assert!(call(&mut host, "set_keyframe", json!({ "clip": clip, "property": "transform.x", "frame": 200, "value": 0 })).is_err());
        assert!(call(&mut host, "set_keyframe", json!({ "clip": clip, "property": "transform.nope", "frame": 40, "value": 0 })).is_err());
        call(&mut host, "remove_keyframe", json!({ "clip": clip, "property": "transform.x", "frame": 30 })).unwrap();
        call(&mut host, "remove_keyframe", json!({ "clip": clip, "property": "transform.x", "frame": 60 })).unwrap();
        // The last gone, the clip keeps the value it had there.
        let shown = call(&mut host, "get_clip", json!({ "clip": clip })).unwrap();
        assert_eq!(shown["transform"]["x"], json!(0.4f32));
        assert!(shown["keyframes"].as_object().unwrap().is_empty());
    }

    #[test]
    fn colour_and_transitions_and_bad_requests() {
        let mut host = memory();
        let first = call(&mut host, "add_text", json!({ "text": "One", "at": 0, "duration": 30, "track": 0 })).unwrap()["clip"].clone();
        let second = call(&mut host, "add_text", json!({ "text": "Two", "at": 30, "duration": 30, "track": 0 })).unwrap()["clip"].clone();
        call(&mut host, "set_grade", json!({ "clip": first, "settings": { "exposure": 1 }, "curves": { "red": [[0, 0], [0.5, 0.6], [1, 1]] } })).unwrap();
        let shown = call(&mut host, "get_clip", json!({ "clip": first })).unwrap();
        assert_eq!(shown["colour"]["exposure"], 1.0);
        assert!(call(&mut host, "set_grade", json!({ "clip": first, "settings": { "exposure": 99 } })).is_err());
        assert!(call(&mut host, "set_grade", json!({ "clip": first, "curves": { "red": [[0, 0], [0.1, 0.1], [0.2, 0.2], [0.3, 0.3], [0.4, 0.4], [0.5, 0.5], [0.6, 0.6], [0.7, 0.7], [1, 1]] } })).is_err());
        call(&mut host, "set_transition", json!({ "clip": second, "preset": "cross dissolve", "duration": 10 })).unwrap();
        let shown = call(&mut host, "get_clip", json!({ "clip": second })).unwrap();
        assert_eq!(shown["transition"]["duration"], 10);
        assert!(call(&mut host, "set_transition", json!({ "clip": second, "preset": "Nope" })).is_err());
        assert!(call(&mut host, "split_clip", json!({ "clip": first, "at": 0 })).is_err());
        assert!(call(&mut host, "move_clip", json!({ "clip": first })).unwrap_err().contains("needs \"at\""));
        assert!(call(&mut host, "fly", json!({})).is_err());
        let project = call(&mut host, "get_project", json!({})).unwrap();
        assert_eq!(project["tracks"][0]["clips"].as_array().unwrap().len(), 2);
        assert!(call(&mut host, "list_options", json!({})).unwrap()["transitions"]["presets"].is_object());
    }
}
