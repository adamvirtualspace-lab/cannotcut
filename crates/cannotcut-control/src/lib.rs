//! What other programs can ask of cannotcut, such as an AI agent through the MCP server, and
//! how they reach an editor that is running.
//!
//! A request is a tool's name and its arguments, as JSON; [`run`] carries it out on a
//! [`Host`]: the editor's window, or a project file opened without it. Every change is one
//! [`Edit`], so it can be undone as one.

mod args;
mod batch;
mod captions;
mod change;
mod link;
mod read;
mod sound;
mod steady;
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

const NO_WINDOW: &str = "that needs cannotcut's window open: there is no playhead in a file";
/// The most frames in one look.
const MOST_FRAMES: i64 = 30;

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
    /// Puts the playhead on `frame`; gives where it ended up.
    fn seek(&mut self, _frame: i64) -> Result<i64, String> {
        Err(NO_WINDOW.to_string())
    }
    /// Starts playing from the playhead, or stops.
    fn play(&mut self, _on: bool) -> Result<(), String> {
        Err(NO_WINDOW.to_string())
    }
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
    /// Work that takes a moment, such as drawing a frame: the host does it where it will.
    Work(Box<dyn FnOnce() -> Result<Value, String> + Send>),
    /// Work to be done as above before a change can be made: see [`Before`].
    First(Before),
}

/// Work that comes before a change. When it gives nothing, the request is carried out again, on
/// the project as it is by then; when it gives an answer, that is all for now.
pub type Before = Box<dyn FnOnce() -> Result<Option<Value>, String> + Send>;

/// The answer that holds a picture, as a JPEG file in base 64.
fn pictured(still: &cannotcut_export::Still) -> Value {
    json!({
        "width": still.width,
        "height": still.height,
        "mime": "image/jpeg",
        "image": base64(&still.jpeg),
    })
}

fn picture_side(args: &Args, usual: u32) -> Result<u32, String> {
    Ok(args.int("size")?.map_or(usual, |size| size.clamp(64, i64::from(MOST_STILL_SIZE)) as u32))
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
            let longest = picture_side(&args, STILL_SIZE)?;
            if host.timeline().duration() == 0 {
                return Err("the timeline is empty: there is no frame to draw".to_string());
            }
            let (timeline, folder) = (host.timeline().clone(), host.folder());
            return Ok(Reply::Work(Box::new(move || {
                let still = cannotcut_export::still(&timeline, folder.as_deref(), frame, longest)?;
                let mut answer = pictured(&still);
                answer["frame"] = json!(frame);
                Ok(answer)
            })));
        }
        "render_frames" => {
            let (timeline, folder) = (host.timeline().clone(), host.folder());
            if timeline.duration() == 0 {
                return Err("the timeline is empty: there are no frames to draw".to_string());
            }
            let last = timeline.duration() - 1;
            let from = args.int("from")?.unwrap_or(0).clamp(0, last);
            let to = args.int("to")?.unwrap_or(last).clamp(from, last);
            let count = args.int("count")?.unwrap_or(9).clamp(1, MOST_FRAMES).min(to - from + 1);
            let mut frames: Vec<i64> = (0..count).map(|index| from + (to - from) * index / (count - 1).max(1)).collect();
            frames.dedup();
            let longest = picture_side(&args, 1600)?;
            return Ok(Reply::Work(Box::new(move || {
                let still = cannotcut_export::sheet(&timeline, folder.as_deref(), &frames, longest)?;
                let mut answer = pictured(&still);
                answer["frames"] = json!(frames);
                answer["about"] = json!("left to right, then down; under each its time in seconds and its frame");
                Ok(answer)
            })));
        }
        "seek" => {
            let at = host.seek(args.need_int("frame")?)?;
            json!({ "playhead": at })
        }
        "play" => {
            if let Some(frame) = args.int("from")? {
                host.seek(frame)?;
            }
            host.play(true)?;
            json!({ "playing": true, "playhead": host.state().playhead })
        }
        "pause" => {
            host.play(false)?;
            json!({ "playing": false, "playhead": host.state().playhead })
        }
        "get_chapters" => {
            let (text, wrong) = host.timeline().chapters();
            if text.is_empty() {
                return Err("there are no markers to make chapters of: set_marker puts them".to_string());
            }
            json!({ "chapters": text, "youtube_would_not_take_them_because": wrong })
        }
        "save_frame" => {
            let path = resolve(host, args.need_text("path")?)?;
            if !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("png")) {
                return Err("\"path\" must end in .png".to_string());
            }
            let frame = args.int("frame")?.or(host.state().playhead).unwrap_or(0);
            let (timeline, folder) = (host.timeline().clone(), host.folder());
            if timeline.duration() == 0 {
                return Err("the timeline is empty: there is no frame to save".to_string());
            }
            return Ok(Reply::Work(Box::new(move || {
                let png = cannotcut_export::frame_png(&timeline, folder.as_deref(), frame)?;
                std::fs::write(&path, png).map_err(|error| format!("{}: {error}", path.display()))?;
                Ok(json!({ "saved": path, "frame": frame }))
            })));
        }
        "measure_sound" => return Ok(Reply::Work(sound::measure(host, &args)?)),
        "find_silences" => return Ok(Reply::Work(sound::silences(host, &args)?)),
        "stabilize" => match steady::stabilize(host, &args)? {
            steady::Asked::Now(edit, told) => {
                let mut answer = change::finish(host, &edit, false)?;
                answer["stabilized"] = told["stabilized"].clone();
                answer
            }
            steady::Asked::First(work) => return Ok(Reply::First(work)),
        },
        "batch" => batch::run(host, &args)?,
        "get_subtitles" => captions::list(host.timeline(), &args)?,
        "export_captions" => captions::export(host, &args)?,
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
        "save_next_version" => {
            let path = host.state().path.ok_or("the project has no file yet: save it with a path first")?;
            let saved = host.save(Some(next_version(&path)))?;
            json!({ "saved": saved, "kept": path, "about": "editing goes on in the new file" })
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
        return Ok(Asset::new(Arc::new(Media::from_project(&path, nested)), false));
    }
    let facts = cannotcut_media::probe(&path).map_err(|error| format!("{name}: {error}"))?;
    let photo = Media::from_photo(&path, rate);
    if facts.has_pictures && photo.is_photo() {
        return Ok(Asset::new(Arc::new(photo), false));
    }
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
    Ok(Asset::new(Arc::new(Media::from_path(&path, rate, frames)), !facts.has_pictures))
}

/// Where the next version of the project at `path` goes: `film_v3.otio` after `film_v2.otio`, or
/// after the highest number there is in its folder; `film_v2.otio` for one without a number.
pub fn next_version(path: &Path) -> PathBuf {
    /// `film_v3` as `film_v` and 3; `film` as it is.
    fn numbered(stem: &str) -> Option<(&str, u64)> {
        let start = stem.trim_end_matches(|letter: char| letter.is_ascii_digit());
        let ends = start.ends_with("_v") || start.ends_with("_V");
        Some((start, stem[start.len()..].parse().ok()?)).filter(|_| ends)
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let (start, number) = numbered(&stem).map_or_else(|| (format!("{stem}_v"), 1), |(start, number)| (start.to_string(), number));
    let folder = path.parent().unwrap_or(Path::new(""));
    let highest = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            let stem = path.file_stem()?.to_string_lossy().into_owned();
            let (own, number) = numbered(&stem)?;
            own.eq_ignore_ascii_case(&start).then_some(number)
        })
        .fold(number, u64::max);
    folder.join(format!("{start}{}.otio", highest.saturating_add(1)))
}

/// Tells builds apart that do not know the same tools, or not the same project files.
pub fn build_mark() -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    json!(tools()).to_string().hash(&mut hasher);
    format!("{}-{:x}", cannotcut_timeline::FORMAT, hasher.finish())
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

    #[test]
    fn the_next_version_comes_after_every_one_there_is() {
        let folder = std::env::temp_dir().join(format!("cannotcut-versions-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let next = |name: &str| next_version(&folder.join(name)).file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(next("film.otio"), "film_v2.otio");
        assert_eq!(next("film_v3.otio"), "film_v4.otio");
        assert_eq!(next("mark5.otio"), "mark5_v2.otio");
        for name in ["film_v3.otio", "film_v7.otio", "film_v7 copy.otio", "other_v9.otio"] {
            std::fs::write(folder.join(name), "").unwrap();
        }
        assert_eq!(next("film.otio"), "film_v8.otio");
        assert_eq!(next("film_v3.otio"), "film_v8.otio");
        std::fs::remove_dir_all(&folder).unwrap();
    }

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
            Reply::Work(_) => Err("drawn".to_string()),
            Reply::First(work) => match work()? {
                Some(answer) => Ok(answer),
                None => call(host, tool, args),
            },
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
    fn what_an_edit_leaves_behind_is_told_or_moved() {
        let mut host = memory();
        let note = call(&mut host, "add_text", json!({ "text": "note", "at": 40, "duration": 20, "track": 1 }));
        let note = note.unwrap_or_else(|_| call(&mut host, "add_text", json!({ "text": "note", "at": 40, "duration": 20 })).unwrap());
        let main = host.timeline().main_track().unwrap();
        for words in ["one", "two"] {
            let at = host.timeline().track(main).unwrap().duration();
            call(&mut host, "add_text", json!({ "text": words, "at": at, "duration": 30, "track": main })).unwrap();
        }
        let first = host.timeline().track(main).unwrap().clips().next().unwrap().1.id.number();
        let start = |host: &Memory| host.timeline().clip(ClipId::from_number(note["clip"].as_u64().unwrap())).unwrap().2;
        let trim = |others: bool| json!({ "clip": first, "edge": "end", "frames": -10, "move_others": others });
        let answer = call(&mut host, "trim_clip", trim(false)).unwrap();
        assert_eq!((&answer["left_behind"]["moved_frames"], &answer["left_behind"]["clips"]), (&json!(-10), &json!(1)));
        assert_eq!(start(&host), 40);
        call(&mut host, "undo", json!({})).unwrap();
        let answer = call(&mut host, "trim_clip", trim(true)).unwrap();
        assert!(answer.get("left_behind").is_none());
        assert_eq!(start(&host), 30);
        // Attached, it goes along without being told.
        call(&mut host, "undo", json!({})).unwrap();
        let attached = call(&mut host, "set_clip", json!({ "clip": note["clip"], "attached": true }));
        attached.unwrap();
        let second = call(&mut host, "get_clip", json!({ "clip": note["clip"] })).unwrap()["attached_to"].clone();
        assert!(second.as_u64().is_some() && second != json!(first));
        assert!(call(&mut host, "trim_clip", trim(false)).unwrap().get("left_behind").is_none());
        assert_eq!(start(&host), 30);
        assert!(call(&mut host, "set_clip", json!({ "clip": first, "attached": true })).is_err());
        call(&mut host, "undo", json!({})).unwrap();
        call(&mut host, "set_clip", json!({ "clip": note["clip"], "attached": false })).unwrap();
        call(&mut host, "trim_clip", trim(true)).unwrap();
        // One step to undo, both of them; and a batch tells of it once.
        call(&mut host, "undo", json!({})).unwrap();
        assert_eq!(start(&host), 40);
        let steps = json!([{ "tool": "trim_clip", "args": trim(false) }, { "tool": "trim_clip", "args": trim(false) }]);
        let answer = call(&mut host, "batch", json!({ "steps": steps })).unwrap();
        assert_eq!(answer["left_behind"]["moved_frames"], -20);
        assert!(answer["steps"][0].get("left_behind").is_none());
    }

    #[test]
    fn a_lines_words_light_up_when_told() {
        let mut host = memory();
        let args = json!({ "text": "we made it", "at": 10, "duration": 60, "highlight": "#00ff00", "word_starts": [0, 15, 40] });
        let clip = call(&mut host, "add_text", args).unwrap()["clip"].clone();
        let shown = |host: &mut Memory| call(host, "get_clip", json!({ "clip": clip })).unwrap();
        assert_eq!(shown(&mut host)["word_starts"], json!([0, 15, 40]));
        assert_eq!(shown(&mut host)["title"]["highlight"]["color"], "#00ff00");
        assert_eq!(host.timeline().shots_at(30).last().unwrap().word, Some(1));
        // Trimmed, they are still spoken when they were.
        call(&mut host, "trim_clip", json!({ "clip": clip, "edge": "start", "frames": 20 })).unwrap();
        assert_eq!(shown(&mut host)["word_starts"], json!([-20, -5, 20]));
        call(&mut host, "set_clip", json!({ "clip": clip, "word_starts": [-20, 0, 20], "text": "we built it" })).unwrap();
        assert_eq!(shown(&mut host)["word_starts"], json!([-20, 0, 20]));
        call(&mut host, "set_clip", json!({ "clip": clip, "word_starts": [], "highlight": "off" })).unwrap();
        assert_eq!(shown(&mut host)["title"]["highlight"]["on"], false);
        assert_eq!(host.timeline().shots_at(50).last().unwrap().word, None);
        for wrong in [json!([0, 1]), json!([5, 1, 9]), json!("x")] {
            assert!(call(&mut host, "set_clip", json!({ "clip": clip, "word_starts": wrong })).is_err());
        }
        assert!(call(&mut host, "set_clip", json!({ "clip": clip, "highlight": "orange" })).is_err());
    }

    #[test]
    fn words_get_a_backdrop_and_shapes_do_not() {
        let mut host = memory();
        let clip = call(&mut host, "add_text", json!({ "text": "Hi", "at": 0, "duration": 30 })).unwrap()["clip"].clone();
        call(&mut host, "set_style", json!({ "clip": clip, "backdrop": { "side": 0.8 } })).unwrap();
        let shown = call(&mut host, "get_clip", json!({ "clip": clip })).unwrap();
        let backdrop = &shown["style"]["backdrop"];
        assert_eq!((&backdrop["on"], &backdrop["side"]), (&json!(true), &json!(0.8f32)));
        let other = call(&mut host, "add_text", json!({ "text": "Yo", "at": 30, "duration": 30 })).unwrap()["clip"].clone();
        let key = json!({ "clip": other, "property": "style.backdrop_opacity", "frame": 40, "value": 0.5 });
        call(&mut host, "set_keyframe", key).unwrap();
        let shown = call(&mut host, "get_clip", json!({ "clip": other })).unwrap();
        assert_eq!((&shown["style"]["backdrop"]["on"], &shown["style"]["inner_shadow"]["on"]), (&json!(true), &json!(false)));
        let shape = call(&mut host, "add_shape", json!({ "at": 60, "duration": 30, "width": 0.2, "height": 0.2 })).unwrap()["clip"].clone();
        let refused = call(&mut host, "set_style", json!({ "clip": shape, "backdrop": {} })).unwrap_err();
        assert!(refused.contains("text clips"), "{refused}");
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
    fn a_clip_is_stabilized_once_its_shake_is_known() {
        let path = std::env::temp_dir().join(format!("cannotcut-steady-{}.mp4", std::process::id()));
        let film = cannotcut_media::FilmFormat {
            frames: 1000, width: 320, height: 240, rate: (30, 1), sample_rate: 48_000, bit_rate: 500_000,
        };
        let mut writer = cannotcut_media::FilmWriter::create(&path, film).unwrap();
        (0..60).for_each(|index| writer.write_picture(index).unwrap());
        writer.finish().unwrap();
        let mut host = memory();
        let clip = call(&mut host, "add_media", json!({ "path": path })).unwrap()["clip"].clone();
        let words = call(&mut host, "add_text", json!({ "text": "Hi", "at": 0, "duration": 30 })).unwrap()["clip"].clone();
        // The first time there is work to do, and nothing changes until it is done.
        let first = run(&mut host, "stabilize", &json!({ "clips": [clip] })).unwrap();
        assert!(matches!(first, Reply::First(_)) && host.history.undo_label() != Some("Stabilize"));
        let made = call(&mut host, "stabilize", json!({ "clips": [clip, clip], "smoothness": 2 })).unwrap();
        assert_eq!(made["stabilized"].as_array().unwrap().len(), 1);
        assert_eq!(made["stabilized"][0]["settings"]["zoom"], 1.0);
        // From then on it is done at once, and what is not said stays.
        let again = run(&mut host, "stabilize", &json!({ "clips": [clip], "most_zoom": 1.5 })).unwrap();
        assert!(matches!(again, Reply::Done(_)));
        let shown = call(&mut host, "get_clip", json!({ "clip": clip })).unwrap();
        assert_eq!((&shown["stabilize"]["smoothness"], &shown["stabilize"]["most_zoom"]), (&json!(2.0), &json!(1.5)));
        let turned = json!({ "clips": [clip], "position": false, "warp": false });
        let made = call(&mut host, "stabilize", turned).unwrap();
        let settings = &made["stabilized"][0]["settings"];
        assert_eq!((&settings["position"], &settings["rotation"], &settings["warp"]), (&json!(false), &json!(true), &json!(false)));
        assert!(call(&mut host, "stabilize", json!({ "clips": [clip], "rotation": false })).unwrap_err().contains("at least one"));
        call(&mut host, "stabilize", json!({ "clips": [clip], "off": true })).unwrap();
        assert!(call(&mut host, "get_clip", json!({ "clip": clip })).unwrap().get("stabilize").is_none());
        // What was measured is still known.
        let on = run(&mut host, "stabilize", &json!({ "clips": [clip] })).unwrap();
        assert!(matches!(on, Reply::Done(_)));
        for (wrong, why) in [
            (json!({ "clips": [words] }), "video file"),
            (json!({ "clips": [clip], "smoothness": 50 }), "smoothness must be"),
            (json!({ "clips": [clip], "off": true, "hold_still": true }), "goes with nothing"),
            (json!({ "clips": [999] }), "no clip 999"),
        ] {
            let error = call(&mut host, "stabilize", wrong).unwrap_err();
            assert!(error.contains(why), "{error}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn the_frame_rate_is_set_and_clips_stay_when_they_were() {
        let mut host = memory();
        let clip = call(&mut host, "add_text", json!({ "text": "Hi", "at": 30, "duration": 60 })).unwrap()["clip"].clone();
        call(&mut host, "set_frame_rate", json!({ "fps": 29.97 })).unwrap();
        assert_eq!(host.timeline().rate(), Rate::new(30000, 1001));
        call(&mut host, "set_frame_rate", json!({ "fps": 60 })).unwrap();
        let shown = call(&mut host, "get_clip", json!({ "clip": clip })).unwrap();
        assert_eq!((&shown["start"], &shown["end"]), (&json!(60), &json!(180)));
        assert_eq!(call(&mut host, "get_project", json!({})).unwrap()["fps_chosen"], true);
        assert!(call(&mut host, "set_frame_rate", json!({ "fps": 500 })).unwrap_err().contains("from 1 to 240"));
        assert!(call(&mut host, "set_frame_rate", json!({})).is_err());
        call(&mut host, "set_frame_rate", json!({ "from_first_clip": true })).unwrap();
        assert!(!host.timeline().is_rate_chosen());
    }

    #[test]
    fn a_batch_is_one_step_and_all_or_nothing() {
        let mut host = memory();
        let steps = json!([
            { "tool": "add_text", "args": { "text": "$1", "at": 0, "duration": 30, "track": 0 } },
            { "tool": "add_text", "args": { "text": "Two", "at": 30, "duration": 30, "track": 0 } },
            { "tool": "set_transform", "args": { "clip": "$1", "x": 0.25 } },
            { "tool": "split_clip", "args": { "clip": "$2", "at": 40 } },
            { "tool": "delete_clips", "args": { "clips": ["$2"], "ripple": true } },
        ]);
        let dry = call(&mut host, "batch", json!({ "steps": steps, "dry_run": true })).unwrap();
        assert_eq!((dry["duration_frames"].as_i64(), host.timeline().duration()), (Some(50), 0));
        assert_eq!(host.history.undo_label(), None);

        let done = call(&mut host, "batch", json!({ "steps": steps, "label": "Rough cut" })).unwrap();
        assert_eq!(done["steps"], dry["steps"]);
        assert_eq!((done["steps"][3]["start"].as_i64(), done["steps"][3]["end"].as_i64()), (Some(30), Some(50)));
        let first = call(&mut host, "get_clip", json!({ "clip": done["steps"][0]["clip"] })).unwrap();
        assert_eq!((first["title"]["text"].as_str(), first["transform"]["x"].as_f64()), (Some("$1"), Some(0.25)));
        assert_eq!(host.history.undo_label(), Some("Rough cut"));

        let bad = json!([{ "tool": "delete_clips", "args": { "clips": [first["clip"]] } }, { "tool": "set_transform", "args": { "clip": "$1", "x": 0 } }]);
        let error = call(&mut host, "batch", json!({ "steps": bad })).unwrap_err();
        assert!(error.contains("step 2") && error.contains("made no clip"), "{error}");
        assert_eq!(host.timeline().duration(), 50);
        assert!(call(&mut host, "batch", json!({ "steps": [{ "tool": "undo" }] })).is_err());
        call(&mut host, "undo", json!({})).unwrap();
        assert_eq!(host.timeline().duration(), 0);
    }

    #[test]
    fn everything_a_batch_can_take_is_a_tool() {
        let known: Vec<&str> = tools().as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
        for tool in change::EDITS {
            assert!(known.contains(&tool), "{tool}");
        }
    }

    #[test]
    fn subtitles_are_listed_and_their_words_replaced() {
        let mut host = memory();
        for (index, text) in ["works with ego", "moose rigs", "and", "more", "ego"].into_iter().enumerate() {
            call(&mut host, "add_text", json!({ "text": text, "at": index * 30, "duration": 30, "track": 0 })).unwrap();
        }
        let found = call(&mut host, "get_subtitles", json!({ "find": "ego moose" })).unwrap();
        let lines = found["tracks"][0]["lines"].as_array().unwrap();
        assert_eq!((lines.len(), lines[1][0].as_i64(), lines[1][4].as_str()), (2, Some(1), Some("moose rigs")));
        assert_eq!(call(&mut host, "replace_words", json!({ "find": "ego moose", "with": "EgoMoose" })).unwrap()["replaced"], 1);
        let all = call(&mut host, "get_subtitles", json!({ "from": 15, "to": 60 })).unwrap();
        assert_eq!(all["tracks"][0]["lines"].as_array().unwrap().len(), 2);
        assert_eq!(all["tracks"][0]["lines"][0][4], "works with EgoMoose");
        assert!(call(&mut host, "replace_words", json!({ "find": "nowhere", "with": "x" })).is_err());
        call(&mut host, "set_track", json!({ "track": 0, "subtitles": false })).unwrap();
        assert!(call(&mut host, "get_subtitles", json!({})).unwrap_err().contains("no track"));
    }

    #[test]
    fn the_playhead_is_only_moved_in_a_window() {
        for tool in ["play", "pause"] {
            assert!(call(&mut memory(), tool, json!({})).unwrap_err().contains("window open"));
        }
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
        for clip in [&first, &second] {
            call(&mut host, "set_transition", json!({ "clip": clip, "edge": "out", "preset": "Wipe from right", "duration": 8 })).unwrap();
        }
        let shown = call(&mut host, "get_clip", json!({ "clip": second })).unwrap();
        assert_eq!((&shown["transition"]["duration"], &shown["transition_out"]["duration"]), (&json!(10), &json!(8)));
        assert_eq!(shown["transition_out"]["seen"], true);
        // The second comes in over the first.
        assert_eq!(call(&mut host, "get_clip", json!({ "clip": first })).unwrap()["transition_out"]["seen"], false);
        call(&mut host, "set_transition", json!({ "clip": second, "edge": "out", "remove": true })).unwrap();
        let shown = call(&mut host, "get_clip", json!({ "clip": second })).unwrap();
        assert!(shown["transition_out"].is_null() && shown["transition"].is_object());
        assert!(call(&mut host, "set_transition", json!({ "clip": second, "edge": "end", "remove": true })).is_err());
        assert!(call(&mut host, "split_clip", json!({ "clip": first, "at": 0 })).is_err());
        assert!(call(&mut host, "move_clip", json!({ "clip": first })).unwrap_err().contains("needs \"at\""));
        assert!(call(&mut host, "fly", json!({})).is_err());
        let project = call(&mut host, "get_project", json!({})).unwrap();
        assert_eq!(project["tracks"][0]["clips"].as_array().unwrap().len(), 2);
        assert!(call(&mut host, "list_options", json!({})).unwrap()["transitions"]["presets"].is_object());
    }
}
