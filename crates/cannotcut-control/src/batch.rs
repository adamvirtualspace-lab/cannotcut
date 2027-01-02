//! Several changes made as one: tried on a copy first, then applied as a single edit.

use std::path::{Path, PathBuf};

use cannotcut_timeline::{ClipId, Edit, Timeline};
use serde_json::{Value, json};

use crate::args::Args;
use crate::{ExportJob, Host, State, change, read, tools};

const MOST_STEPS: usize = 1000;
/// Arguments that name clips, where "$1" stands for the clip step 1 made.
const CLIP_ARGUMENTS: [&str; 4] = ["clip", "clips", "from", "like"];

/// A copy of a host's project, which keeps the edits made to it.
struct Draft<'a> {
    host: &'a dyn Host,
    timeline: Timeline,
    edits: Vec<Edit>,
}

const NOT_HERE: &str = "a batch only takes tools that change the project";

impl Host for Draft<'_> {
    fn timeline(&self) -> &Timeline {
        &self.timeline
    }
    fn folder(&self) -> Option<PathBuf> {
        self.host.folder()
    }
    fn apply(&mut self, edit: &Edit) -> Result<Option<ClipId>, String> {
        let created = self.timeline.apply(edit).map_err(|error| error.to_string())?;
        self.edits.push(edit.clone());
        Ok(created)
    }
    fn undo(&mut self) -> Option<&'static str> {
        None
    }
    fn redo(&mut self) -> Option<&'static str> {
        None
    }
    fn save(&mut self, _: Option<PathBuf>) -> Result<PathBuf, String> {
        Err(NOT_HERE.to_string())
    }
    fn open(&mut self, _: &Path) -> Result<(), String> {
        Err(NOT_HERE.to_string())
    }
    fn new_project(&mut self, _: &str, _: Option<PathBuf>) -> Result<(), String> {
        Err(NOT_HERE.to_string())
    }
    fn state(&self) -> State {
        self.host.state()
    }
    fn export(&mut self, _: ExportJob) -> Result<Value, String> {
        Err(NOT_HERE.to_string())
    }
    fn export_status(&self) -> Value {
        Value::Null
    }
}

/// Puts the clips made so far in place of "$1" and the like, where `value` names clips.
fn fill_in(value: &mut Value, names_clips: bool, made: &[Option<ClipId>]) -> Result<(), String> {
    match value {
        Value::String(text) if names_clips && text.starts_with('$') => {
            let step = text[1..].parse::<usize>().ok().filter(|step| *step >= 1);
            let step = step.ok_or_else(|| format!("\"{text}\" is not a step: \"$1\" is the clip step 1 made"))?;
            let clip = match made.get(step - 1) {
                Some(Some(clip)) => clip,
                Some(None) => return Err(format!("\"{text}\": step {step} made no clip")),
                None => return Err(format!("\"{text}\": step {step} has not been done by then")),
            };
            *value = json!(clip.number());
        }
        Value::Array(items) => {
            for item in items {
                fill_in(item, names_clips, made)?;
            }
        }
        Value::Object(fields) => {
            for (name, field) in fields {
                fill_in(field, CLIP_ARGUMENTS.contains(&name.as_str()), made)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// The words for the undo menu, which are kept as long as the program runs: only ones not used
/// before take memory.
fn label(words: Option<&str>) -> &'static str {
    static USED: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let words: String = words.unwrap_or_default().trim().chars().take(60).collect();
    if words.is_empty() {
        return "Several edits";
    }
    let mut used = USED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(known) = used.iter().find(|known| **known == words) {
        return known;
    }
    let kept: &'static str = Box::leak(words.into_boxed_str());
    used.push(kept);
    kept
}

pub fn run(host: &mut dyn Host, args: &Args) -> Result<Value, String> {
    let steps = args.get("steps").and_then(Value::as_array).ok_or("\"steps\" must be a list of { tool, args }")?;
    if steps.is_empty() || steps.len() > MOST_STEPS {
        return Err(format!("\"steps\" must have 1 to {MOST_STEPS} steps"));
    }
    let dry = args.flag("dry_run")?.unwrap_or(false);
    let label = label(args.text("label")?);
    let mut draft = Draft { host, timeline: host.timeline().clone(), edits: Vec::new() };
    let mut made: Vec<Option<ClipId>> = Vec::new();
    let mut done: Vec<Value> = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        let number = index + 1;
        let tool = step.get("tool").and_then(Value::as_str).unwrap_or_default();
        let outcome = (|| {
            if let Some(other) = step.as_object().and_then(|step| step.keys().find(|key| !["tool", "args"].contains(&key.as_str()))) {
                return Err(format!("a step has \"tool\" and \"args\", not \"{other}\""));
            }
            if !change::EDITS.contains(&tool) {
                return Err(format!("{NOT_HERE}: {}", change::EDITS.join(", ")));
            }
            let mut given = step.get("args").cloned().unwrap_or_else(|| json!({}));
            fill_in(&mut given, false, &made)?;
            tools::check(tool, &given)?;
            change::run(&mut draft, tool, &Args::new(&given)?)
        })();
        let answer = outcome.map_err(|error| format!("step {number} ({tool}): {error}. Nothing was changed."))?;
        made.push(answer.get("clip").and_then(Value::as_u64).map(ClipId::from_number));
        let mut short = json!({ "step": number, "done": answer["done"] });
        for (key, value) in answer.as_object().into_iter().flatten() {
            if !["state", "done", "clip", "start", "end", "left_behind"].contains(&key.as_str()) {
                short[key] = value.clone();
            }
        }
        done.push(short);
    }
    // Where the clips are once all is done: later steps may have moved them.
    for (step, clip) in done.iter_mut().zip(&made) {
        let Some(clip) = clip else {
            continue;
        };
        step["clip"] = json!(clip.number());
        if let Some((track, found, start)) = draft.timeline.clip(*clip) {
            step["track"] = json!(track);
            step["start"] = json!(start);
            step["end"] = json!(start + found.duration);
        }
    }
    let Draft { timeline, edits, .. } = draft;
    let mut answer = json!({ "steps": done, "duration_frames": timeline.duration() });
    // By all of them together: a later step may have moved what an earlier one left.
    let all_tracks = edits.iter().any(Edit::is_of_all_tracks);
    if let Some(left) = change::told_left(&timeline, host.timeline()).filter(|_| !all_tracks) {
        answer["left_behind"] = left;
    }
    if dry {
        answer["dry_run"] = json!(true);
        answer["about"] = json!("nothing was changed: this is what would happen");
    } else {
        host.apply(&Edit::Many { label, edits })?;
        answer["done"] = json!(label);
    }
    answer["state"] = read::state(host);
    Ok(answer)
}
