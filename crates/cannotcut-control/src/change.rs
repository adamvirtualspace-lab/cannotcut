//! The requests that change the project, each made into one edit.

use std::sync::Arc;

use cannotcut_timeline::{
    CANVAS_SIDES, Clip, ClipId, Edge, Edit, GRADE_PROPERTIES, Grade, GradeProperty, Keyed, Keyframes, MOST_VOLUME,
    NewClip, Placement, Property, Recipe, Slot, Style, StyleProperty, TEXT_PROPERTIES,
    TextAnimation, TextProperty, Timeline, Plate, Title, TitleFont, ToneCurve, Track, TrackKind,
    Transform, Transition, Vocals, VolumeProperty, Unit, Order, Curve, Field, presets, text_presets,
};
use serde_json::{Map, Value, json};

use crate::args::{Args, find};
use crate::{Host, import, read, resolve};

/// How long a text clip lasts unless asked otherwise, as in the editor.
const TEXT_SECONDS: f64 = 3.0;
const SHAPE_ARGUMENTS: [&str; 7] =
    ["width", "height", "round", "round_top_left", "round_top_right", "round_bottom_right", "round_bottom_left"];
/// How long a transition lasts unless asked otherwise.
const TRANSITION_SECONDS: f64 = 1.0;

pub fn run(host: &mut dyn Host, tool: &str, args: &Args) -> Result<Value, String> {
    if tool == "add_media" {
        return add_media(host, args);
    }
    let timeline = host.timeline();
    let edit = match tool {
        "add_shape" => add_shape(timeline, host.state().playhead, args)?,
        "add_text" => add_text(timeline, host.state().playhead, args)?,
        "add_track" => add_track(timeline, args)?,
        "remove_track" => Edit::RemoveTrack { index: need_track(timeline, args)?.0 },
        "move_track" => {
            let to = args.index("to")?.ok_or("\"to\" is needed")?;
            Edit::MoveTrack { from: need_track(timeline, args)?.0, to: track_at(timeline, to)?.0 }
        }
        "set_track" => set_track(timeline, args)?,
        "move_clip" => move_clip(timeline, args)?,
        "trim_clip" => trim_clip(timeline, args)?,
        "split_clip" => split_clip(timeline, args)?,
        "delete_clips" => delete_clips(timeline, args)?,
        "set_clip" => set_clip(timeline, args)?,
        "set_transform" => set_transform(timeline, args)?,
        "set_grade" => set_grade(timeline, args)?,
        "set_style" => set_style(timeline, args)?,
        "set_text_animation" => set_text_animation(timeline, args)?,
        "set_transition" => set_transition(timeline, args)?,
        "set_keyframe" => key_edit(timeline, args, true)?,
        "remove_keyframe" => key_edit(timeline, args, false)?,
        "set_canvas" => set_canvas(args)?,
        "set_light" => Edit::SetLight { angle: args.need_number("angle")? as f32 },
        _ => return Err(format!("there is no tool \"{tool}\"")),
    };
    finish(host, &edit)
}

fn set_canvas(args: &Args) -> Result<Edit, String> {
    if args.flag("from_first_clip")?.unwrap_or(false) {
        return Ok(Edit::SetCanvas { size: None });
    }
    let side = |name: &str| -> Result<u32, String> {
        let side = args.need_int(name)?;
        let fits = u32::try_from(side).ok().filter(|side| CANVAS_SIDES.contains(side));
        fits.ok_or_else(|| format!("{name} must be from {} to {} pixels", CANVAS_SIDES.start(), CANVAS_SIDES.end()))
    };
    Ok(Edit::SetCanvas { size: Some((side("width")?, side("height")?)) })
}

/// Makes `edit` and says what came of it.
fn finish(host: &mut dyn Host, edit: &Edit) -> Result<Value, String> {
    let created = host.apply(edit)?;
    let mut answer = json!({ "done": edit.label() });
    if let Some(created) = created {
        answer["clip"] = json!(created.number());
        if let Ok(clip) = read::clip(host.timeline(), created) {
            answer["start"] = clip["start"].clone();
            answer["end"] = clip["end"].clone();
        }
    }
    answer["state"] = read::state(host);
    Ok(answer)
}

fn need_track<'a>(timeline: &'a Timeline, args: &Args) -> Result<(usize, &'a Track), String> {
    let index = args.index("track")?.ok_or("\"track\" is needed")?;
    track_at(timeline, index)
}

fn track_at(timeline: &Timeline, index: usize) -> Result<(usize, &Track), String> {
    timeline
        .track(index)
        .map(|track| (index, track))
        .ok_or_else(|| format!("there is no track {index}: the project has {} (0 to {})", timeline.tracks().len(), timeline.tracks().len().saturating_sub(1)))
}

/// How a clip goes onto `track`: as asked, or else pushing the rest along on a magnetic track
/// and over what is there on a free one.
fn placement(args: &Args, track: &Track) -> Result<Placement, String> {
    match args.text("mode")? {
        None => Ok(if track.magnetic { Placement::Insert } else { Placement::Overwrite }),
        Some("insert") => Ok(Placement::Insert),
        Some("overwrite") => Ok(Placement::Overwrite),
        Some(other) => Err(format!("mode \"{other}\" is not one: \"insert\" or \"overwrite\"")),
    }
}

fn add_media(host: &mut dyn Host, args: &Args) -> Result<Value, String> {
    let path = resolve(host, args.need_text("path")?)?;
    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("otio")) {
        return Err("a project goes in as a compound clip from the editor's own media panel; add_media takes video and sound files".to_string());
    }
    let timeline = host.timeline();
    let asset = import(&path, timeline.rate())?;
    let short = "the file is shorter than one frame of the project";
    let track = args.index("track")?;
    let found = match track {
        Some(index) => Some(track_at(timeline, index)?.1),
        None => timeline.track(timeline.track_for(&asset).0),
    };
    if asset.sound && found.is_some_and(|found| found.kind != TrackKind::Audio) {
        return Err("that is a video track: a file with sound alone goes on an audio track".to_string());
    }
    let at = args.int("at")?.unwrap_or_else(|| found.map_or(0, Track::duration));
    let mode = found.map_or(Ok(Placement::Overwrite), |found| placement(args, found))?;
    let edit = timeline.place_asset(&asset, track, at, mode).ok_or(short)?;
    finish(host, &edit)
}

/// Why `font` cannot be had, with the faces it may have meant.
fn unknown_font(font: &str) -> String {
    let shipped: Vec<&str> = TitleFont::ALL.iter().map(TitleFont::key).collect();
    let wanted = font.to_lowercase();
    let words: Vec<&str> = wanted.split_whitespace().collect();
    // Those with the most of its words first.
    let mut near: Vec<(usize, &str)> = cannotcut_export::installed_fonts()
        .iter()
        .map(|name| {
            let lower = name.to_lowercase();
            (words.iter().filter(|word| lower.contains(*word)).count(), name.as_str())
        })
        .filter(|(count, _)| *count > 0)
        .collect();
    near.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
    let near: Vec<&str> = near.into_iter().take(12).map(|(_, name)| name).collect();
    let mut why = format!(
        "font \"{font}\" is neither shipped ({}) nor installed on this computer",
        shipped.join(", ")
    );
    if !near.is_empty() {
        why.push_str(&format!("; installed and alike: {}", near.join(", ")));
    }
    why.push_str(". list_options with topic \"fonts\" lists the installed ones");
    why
}

/// The words, face, size and colour in `args`, over `title`.
fn titled(mut title: Title, args: &Args) -> Result<(Title, bool), String> {
    let mut changed = false;
    if let Some(text) = args.text("text")? {
        title.text = text.to_string();
        changed = true;
    }
    if let Some(font) = args.text("font")? {
        title.font = match TitleFont::ALL.into_iter().find(|shipped| shipped.key() == font) {
            Some(shipped) => shipped,
            None => match cannotcut_export::installed_font(font) {
                Some(name) => TitleFont::Installed(name.to_string()),
                None => return Err(unknown_font(font)),
            },
        };
        changed = true;
    }
    if let Some(size) = args.number("size")? {
        let size = size as f32;
        if !Title::SIZES.contains(&size) {
            return Err(format!("size must be from {} to {}", Title::SIZES.start(), Title::SIZES.end()));
        }
        title.size = size;
        changed = true;
    }
    if let Some(wrap) = args.number("wrap")? {
        let wrap = wrap as f32;
        if wrap != 0.0 && !Title::WRAPS.contains(&wrap) {
            return Err(format!("wrap must be from {} to {}, or 0 for lines as they are written", Title::WRAPS.start(), Title::WRAPS.end()));
        }
        title.wrap = (wrap != 0.0).then_some(wrap);
        changed = true;
    }
    if let Some(color) = args.text("color")? {
        let hex = color.strip_prefix('#').unwrap_or(color);
        let parsed: Option<Vec<u8>> = (hex.len() == 6 || hex.len() == 8)
            .then(|| (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok()).collect())
            .flatten();
        let Some(bytes) = parsed else {
            return Err(format!("color \"{color}\" is not \"#rrggbb\" or \"#rrggbbaa\""));
        };
        title.color = [bytes[0], bytes[1], bytes[2], bytes.get(3).copied().unwrap_or(255)];
        changed = true;
    }
    if let Some(plate) = &mut title.plate {
        for (name, side) in [("width", &mut plate.width), ("height", &mut plate.height)] {
            if let Some(value) = args.number(name)? {
                if !Plate::SIDES.contains(&(value as f32)) {
                    return Err(format!("{name} must be from {} to {}", Plate::SIDES.start(), Plate::SIDES.end()));
                }
                *side = value as f32;
                changed = true;
            }
        }
        // All of them, then any on its own.
        let corners = ["round", "round_top_left", "round_top_right", "round_bottom_right", "round_bottom_left"];
        for (index, name) in corners.into_iter().enumerate() {
            if let Some(value) = args.number(name)? {
                if !(0.0..=1.0).contains(&value) {
                    return Err(format!("{name} must be from 0 (square) to 1 (as round as goes)"));
                }
                match index {
                    0 => plate.round = [value as f32; 4],
                    corner => plate.round[corner - 1] = value as f32,
                }
                changed = true;
            }
        }
    }
    Ok((title, changed))
}

fn add_shape(timeline: &Timeline, playhead: Option<i64>, args: &Args) -> Result<Edit, String> {
    let rate = timeline.rate();
    let (shape, _) = titled(Title::shape(Plate { width: 0.5, height: 0.3, round: [0.0; 4] }), args)?;
    let at = args.int("at")?.or(playhead).unwrap_or(0).max(0);
    let duration = args.int("duration")?.unwrap_or_else(|| (TEXT_SECONDS * rate.as_f64()).round() as i64);
    if duration < 1 {
        return Err("\"duration\" must be at least 1 frame".to_string());
    }
    match args.index("track")? {
        Some(index) => {
            let track = track_at(timeline, index)?.0;
            let clip = NewClip::title(shape, duration, rate);
            Ok(Edit::Place { track, at, clip, mode: Placement::Overwrite })
        }
        None => Ok(timeline.add_shape(shape, at, duration)),
    }
}

fn add_text(timeline: &Timeline, playhead: Option<i64>, args: &Args) -> Result<Edit, String> {
    let rate = timeline.rate();
    let (title, _) = titled(Title::new("Text"), args)?;
    if title.text.trim().is_empty() {
        return Err("\"text\" is needed".to_string());
    }
    let at = args.int("at")?.or(playhead).unwrap_or(0).max(0);
    let duration = args
        .int("duration")?
        .unwrap_or_else(|| (TEXT_SECONDS * rate.as_f64()).round() as i64);
    if duration < 1 {
        return Err("\"duration\" must be at least 1 frame".to_string());
    }
    let clip = NewClip::title(title, duration, rate);
    let free = |track: &Track| {
        track.kind == TrackKind::Video
            && track.clips().all(|(start, clip)| start + clip.duration <= at || start >= at + duration)
    };
    let (track, mut edits) = match args.index("track")? {
        Some(index) => (track_at(timeline, index)?.0, Vec::new()),
        // Above the main track, on the first video track with room, as in the editor.
        None => match timeline.tracks().enumerate().skip(timeline.main_track().map_or(1, |main| main + 1)).find(|(_, track)| free(track)) {
            Some((index, _)) => (index, Vec::new()),
            None => {
                let index = timeline.tracks().len().max(1);
                let add = Edit::AddTrack { index, kind: TrackKind::Video, name: "Text".to_string() };
                (index, vec![add])
            }
        },
    };
    edits.push(Edit::Place { track, at, clip, mode: Placement::Overwrite });
    Ok(Edit::Many { label: "Add text", edits })
}

fn add_track(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let kind = match args.text("kind")? {
        None | Some("video") => TrackKind::Video,
        Some("audio") => TrackKind::Audio,
        Some(other) => return Err(format!("kind \"{other}\" is not one: \"video\" or \"audio\"")),
    };
    let count = timeline.tracks().len();
    let index = args.index("index")?.unwrap_or(count);
    if index > count {
        return Err(format!("index can be 0 to {count}"));
    }
    let name = match args.text("name")? {
        Some(name) => name.to_string(),
        None => match kind {
            TrackKind::Video => format!("Video {}", count + 1),
            TrackKind::Audio => format!("Audio {}", count + 1),
        },
    };
    Ok(Edit::AddTrack { index, kind, name })
}

fn set_track(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let (track, _) = need_track(timeline, args)?;
    let mut edits = Vec::new();
    if let Some(muted) = args.flag("muted")? {
        edits.push(Edit::SetMuted { track, muted });
    }
    if let Some(hidden) = args.flag("hidden")? {
        edits.push(Edit::SetHidden { track, hidden });
    }
    if let Some(magnetic) = args.flag("magnetic")? {
        edits.push(Edit::SetMagnetic { track, magnetic });
    }
    one_or_many("Track", edits, "give \"muted\", \"hidden\" or \"magnetic\"")
}

fn one_or_many(label: &'static str, mut edits: Vec<Edit>, none: &str) -> Result<Edit, String> {
    match edits.len() {
        0 => Err(none.to_string()),
        1 => Ok(edits.remove(0)),
        _ => Ok(Edit::Many { label, edits }),
    }
}

fn move_clip(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let id = args.clip_id()?;
    let (from, _, _) = find(timeline, id)?;
    let (track, found) = track_at(timeline, args.index("track")?.unwrap_or(from))?;
    let at = args.need_int("at")?;
    let ripple = match args.flag("ripple")? {
        Some(ripple) => ripple,
        None => timeline.track(from).is_some_and(|track| track.magnetic),
    };
    Ok(Edit::Move { clip: id, track, at, mode: placement(args, found)?, ripple })
}

fn trim_clip(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let id = args.clip_id()?;
    let (track, _, _) = find(timeline, id)?;
    let edge = match args.need_text("edge")? {
        "start" => Edge::Start,
        "end" => Edge::End,
        other => return Err(format!("edge \"{other}\" is not one: \"start\" or \"end\"")),
    };
    let ripple = match args.flag("ripple")? {
        Some(ripple) => ripple,
        None => timeline.track(track).is_some_and(|track| track.magnetic),
    };
    Ok(Edit::Trim { clip: id, edge, frames: args.need_int("frames")?, ripple })
}

fn split_clip(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let (track, clip, start) = find(timeline, args.clip_id()?)?;
    let at = args.need_int("at")?;
    if at <= start || at >= start + clip.duration {
        return Err(format!(
            "frame {at} is not inside the clip: it can be split from frame {} to {}",
            start + 1,
            start + clip.duration - 1
        ));
    }
    Ok(Edit::Split { track, at })
}

fn delete_clips(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let mut ids = Vec::new();
    if let Some(list) = args.get("clips") {
        for number in list.as_array().ok_or("\"clips\" must be a list of clip numbers")? {
            let number = number.as_u64().ok_or("\"clips\" must be a list of clip numbers")?;
            ids.push(ClipId::from_number(number));
        }
    }
    if args.has("clip") {
        ids.push(args.clip_id()?);
    }
    let mut edits = Vec::new();
    for id in ids {
        let (track, _, _) = find(timeline, id)?;
        let ripple = match args.flag("ripple")? {
            Some(ripple) => ripple,
            None => timeline.track(track).is_some_and(|track| track.magnetic),
        };
        edits.push(Edit::Remove { clip: id, ripple });
    }
    one_or_many("Delete", edits, "give \"clips\", a list of clip numbers")
}

fn set_clip(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let (_, clip, _) = find(timeline, args.clip_id()?)?;
    let mut edits = Vec::new();
    if let Some(volume) = args.number("volume")? {
        if !(0.0..=f64::from(MOST_VOLUME)).contains(&volume) {
            return Err(format!("volume must be from 0 (silent) to {MOST_VOLUME} ({MOST_VOLUME} times as loud)"));
        }
        if clip.volume_keys.is_keyed(VolumeProperty) {
            refuse_keyed(vec!["volume".to_string()])?;
        }
        edits.push(Edit::SetVolume { clip: clip.id, volume: volume as f32 });
    }
    if let Some(speed) = args.number("speed")? {
        if !cannotcut_timeline::SPEEDS.contains(&speed) {
            return Err(format!("speed must be from {} to {}", cannotcut_timeline::SPEEDS.start(), cannotcut_timeline::SPEEDS.end()));
        }
        edits.push(Edit::SetSpeed { clip: clip.id, speed });
    }
    if let Some(name) = args.text("vocals")? {
        let vocals = Vocals::from_key(name).ok_or("vocals must be keep, remove or only")?;
        edits.push(Edit::SetVocals { clip: clip.id, vocals });
    }
    if let Some(on) = args.flag("transparency")? {
        edits.push(Edit::SetTransparency { clip: clip.id, on });
    }
    let words = ["text", "font", "size", "color", "wrap"].iter().chain(&SHAPE_ARGUMENTS).any(|name| args.has(name));
    if words {
        let Some(title) = clip.media.title.clone() else {
            return Err("text, font, size, color, wrap, width, height and round are for text clips and shapes".to_string());
        };
        let given = |names: &[&str]| names.iter().any(|name| args.has(name));
        if title.plate.is_some() && given(&["text", "font", "size", "wrap"]) {
            return Err("text, font, size and wrap are for text clips; this is a shape".to_string());
        }
        if title.plate.is_none() && given(&SHAPE_ARGUMENTS) {
            return Err("width, height and round are for shapes; this is a text clip".to_string());
        }
        let (title, _) = titled(title, args)?;
        edits.push(Edit::SetMedia { clip: clip.id, media: Arc::new(clip.media.with_title(title)) });
    }
    one_or_many("Clip", edits, "give at least one of volume, vocals, speed, transparency, text, font, size, color, wrap")
}

/// Refuses changing numbers that go by their keyframes: their own value would not be seen.
fn refuse_keyed(names: Vec<String>) -> Result<(), String> {
    if names.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} {} keyframes, so {} value comes from them: change them with set_keyframe, or take them away with remove_keyframe (all: true)",
        names.join(", "),
        if names.len() == 1 { "has" } else { "have" },
        if names.len() == 1 { "its" } else { "their" },
    ))
}

fn set_transform(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let (_, clip, _) = find(timeline, args.clip_id()?)?;
    let mut transform = if args.flag("reset")?.unwrap_or(false) { Transform::IDENTITY } else { clip.transform };
    if let Some(scale) = args.number("scale")? {
        transform.scale_x = scale as f32;
        transform.scale_y = scale as f32;
    }
    for property in Property::ALL {
        if let Some(value) = args.number(property.name())? {
            property.set(&mut transform, value as f32);
        }
    }
    if transform == clip.transform && !args.has("reset") {
        return Err("give at least one of x, y, scale, scale_x, scale_y, rotation, skew_x, skew_y, opacity, reset".to_string());
    }
    if !transform.is_valid() {
        return Err("that cannot be drawn: scales must not be 0, skews must stay under 90 degrees, and opacity is 0 to 1".to_string());
    }
    let keyed = Property::ALL
        .iter()
        .filter(|property| clip.keyframes.is_keyed(**property) && property.of(&transform) != property.of(&clip.transform))
        .map(|property| format!("transform.{}", property.name()))
        .collect();
    refuse_keyed(keyed)?;
    Ok(Edit::SetTransform { clip: clip.id, transform })
}

fn set_grade(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let (_, clip, _) = find(timeline, args.clip_id()?)?;
    let reset = args.flag("reset")?.unwrap_or(false);
    let mut grade = if reset { Grade::NEUTRAL } else { clip.grade };
    let mut keyed = Vec::new();
    if let Some(settings) = args.object("settings")? {
        for (key, value) in settings {
            let Some(place) = Grade::SETTINGS.iter().position(|setting| setting.key == key) else {
                return Err(format!("\"{key}\" is not a colour slider: list_options with topic \"colour\" lists them"));
            };
            let setting = Grade::SETTINGS[place];
            let value = value.as_f64().ok_or_else(|| format!("\"{key}\" must be a number"))? as f32;
            if !(setting.min..=setting.max).contains(&value) {
                return Err(format!("{key} goes from {} to {}", setting.min, setting.max));
            }
            if !reset && clip.grade_keys.is_keyed(GRADE_PROPERTIES[place]) {
                keyed.push(format!("colour.{key}"));
            }
            grade = setting.set(&grade, value);
        }
    }
    refuse_keyed(keyed)?;
    let pair = |value: &Value, what: &str| -> Result<[f32; 2], String> {
        let read = || Some([value.get(0)?.as_f64()? as f32, value.get(1)?.as_f64()? as f32]);
        read().ok_or_else(|| format!("{what} must be [x, y]"))
    };
    if let Some(wheels) = args.object("wheels")? {
        for (key, value) in wheels {
            let place = ["lift", "gamma", "gain"]
                .iter()
                .position(|name| name == key)
                .ok_or_else(|| format!("\"{key}\" is not a wheel: lift, gamma or gain"))?;
            let [x, y] = pair(value, key)?;
            let length = x.hypot(y);
            let shrink = if length > 1.0 { 1.0 / length } else { 1.0 };
            grade.wheels[place].x = x * shrink;
            grade.wheels[place].y = y * shrink;
        }
    }
    if let Some(curves) = args.object("curves")? {
        for (key, value) in curves {
            let place = ["master", "red", "green", "blue"]
                .iter()
                .position(|name| name == key)
                .ok_or_else(|| format!("\"{key}\" is not a curve: master, red, green or blue"))?;
            let points: Vec<[f32; 2]> = value
                .as_array()
                .ok_or_else(|| format!("the {key} curve must be a list of [x, y] points"))?
                .iter()
                .map(|point| pair(point, "a curve's point"))
                .collect::<Result<_, _>>()?;
            grade.curves[place] = ToneCurve::through(&points).ok_or_else(|| {
                format!("the {key} curve can have at most {} points, its ends at x 0 and 1 included", cannotcut_timeline::MOST_POINTS)
            })?;
        }
    }
    if !grade.is_valid() {
        return Err("that colour cannot be drawn".to_string());
    }
    if !reset && grade == clip.grade {
        return Err("give settings, wheels, curves or reset".to_string());
    }
    let set = Edit::SetGrade { clip: clip.id, grade };
    if reset && !clip.grade_keys.is_empty() {
        let keys = Edit::SetGradeKeys { clip: clip.id, keyframes: Keyframes::default() };
        return Ok(Edit::Many { label: "Colour", edits: vec![set, keys] });
    }
    Ok(set)
}

/// `patch`'s fields put into `into`, which must have each already.
fn merge(into: &mut Value, patch: &Map<String, Value>, what: &str) -> Result<(), String> {
    let Value::Object(fields) = into else {
        return Err(format!("{what} cannot be changed so"));
    };
    for (key, value) in patch {
        if !fields.contains_key(key) {
            let known: Vec<&str> = fields.keys().map(String::as_str).collect();
            return Err(format!("\"{key}\" is not part of {what}: it has {}", known.join(", ")));
        }
        fields.insert(key.clone(), value.clone());
    }
    Ok(())
}

const STYLE_PARTS: [&str; 4] = ["shadow", "outline", "inner_line", "inner_shadow"];

fn set_style(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let (_, clip, _) = find(timeline, args.clip_id()?)?;
    let reset = args.flag("reset")?.unwrap_or(false);
    let mut value = if reset { Style::NONE.value() } else { clip.style.value() };
    let mut given = false;
    for part in STYLE_PARTS {
        if let Some(patch) = args.object(part)? {
            given = true;
            // Asking for a part's look means wanting to see it, unless said otherwise.
            if !patch.contains_key("on") {
                value[part]["on"] = json!(true);
            }
            merge(&mut value[part], patch, part)?;
            if let Some(Value::Object(aim)) = patch.get("aim") {
                let number = aim.get("clip").and_then(Value::as_u64).ok_or("aim must be \"light\", \"own\" or {\"clip\": n}")?;
                find(timeline, ClipId::from_number(number))?;
            }
        }
    }
    if !given && !reset {
        return Err("give shadow, outline, inner_line or inner_shadow (each only what changes), or reset".to_string());
    }
    let style = Style::from_value(&value);
    let keyed = StyleProperty::ALL
        .iter()
        .filter(|property| !reset && clip.style_keys.is_keyed(**property) && property.of(&style) != property.of(&clip.style))
        .map(|property| format!("style.{}", property.name()))
        .collect();
    refuse_keyed(keyed)?;
    let keyframes = if reset { Keyframes::default() } else { clip.style_keys.clone() };
    Ok(Edit::SetStyle { clip: clip.id, style, keyframes })
}

fn slot_named(name: &str) -> Result<Slot, String> {
    Slot::ALL
        .into_iter()
        .find(|slot| slot.key() == name)
        .ok_or_else(|| format!("slot \"{name}\" is not one: in, out or loop"))
}

fn set_text_animation(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let (_, clip, _) = find(timeline, args.clip_id()?)?;
    if clip.media.title.is_none() {
        return Err("text animation is for text clips".to_string());
    }
    let slot = slot_named(args.need_text("slot")?)?;
    let mut value = clip.animation.value();
    let mut keyframes = clip.animation_keys.clone();
    if args.flag("remove")?.unwrap_or(false) {
        if let Value::Object(slots) = &mut value {
            slots.remove(slot.key());
        }
        for property in TEXT_PROPERTIES.iter().filter(|property| property.slot == slot) {
            keyframes.clear(*property);
        }
    } else {
        let alone = |animator| {
            let mut animation = TextAnimation::NONE;
            animation.set(slot, Some(animator));
            animation.value()[slot.key()].clone()
        };
        let preset = args.text("preset")?;
        let patch = args.object("animator")?;
        if preset.is_none() && patch.is_none() {
            return Err("give a preset, an animator, or remove".to_string());
        }
        let mut chosen = match preset {
            Some(name) => {
                let found = text_presets(slot).into_iter().find(|(preset, _)| preset.eq_ignore_ascii_case(name));
                let Some((_, animator)) = found else {
                    let names: Vec<&str> = text_presets(slot).iter().map(|(name, _)| *name).collect();
                    return Err(format!("\"{name}\" is not a preset of {}: {}", slot.key(), names.join(", ")));
                };
                alone(animator)
            }
            None => match clip.animation.get(slot) {
                Some(animator) => alone(animator),
                None => alone(cannotcut_timeline::Animator::STILL),
            },
        };
        if let Some(patch) = patch {
            check_words(patch)?;
            merge(&mut chosen, patch, "an animator")?;
        }
        value[slot.key()] = chosen;
    }
    let animation = TextAnimation::from_value(&value);
    Ok(Edit::SetAnimation { clip: clip.id, animation, keyframes })
}

/// Refuses an animator's unit, order or curve that is not one.
fn check_words(patch: &Map<String, Value>) -> Result<(), String> {
    let lists: [(&str, Vec<&str>); 3] = [
        ("unit", Unit::ALL.iter().map(|one| one.key()).collect()),
        ("order", Order::ALL.iter().map(|one| one.key()).collect()),
        ("curve", Curve::ALL.iter().map(|one| one.key()).collect()),
    ];
    for (name, words) in lists {
        if let Some(word) = patch.get(name)
            && !word.as_str().is_some_and(|word| words.contains(&word))
        {
            return Err(format!("{name} must be one of {}", words.join(", ")));
        }
    }
    for field in Field::ALL {
        if let Some(number) = patch.get(field.key()) {
            let (low, high) = field.range();
            let fits = number.as_f64().is_some_and(|number| (f64::from(low)..=f64::from(high)).contains(&number));
            if !fits {
                return Err(format!("{} must be from {low} to {high}", field.key()));
            }
        }
    }
    Ok(())
}

fn set_transition(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let (_, clip, _) = find(timeline, args.clip_id()?)?;
    if args.flag("remove")?.unwrap_or(false) {
        return Ok(Edit::SetTransition { clip: clip.id, transition: None });
    }
    let preset = args.text("preset")?;
    let patch = args.object("recipe")?;
    let duration = args.int("duration")?;
    if preset.is_none() && patch.is_none() && duration.is_none() {
        return Err("give a preset, a recipe, a duration, or remove".to_string());
    }
    let existing = clip.transition_in.as_ref();
    let base = match preset {
        Some(name) => presets()
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(name))
            .map(|preset| preset.recipe)
            .ok_or_else(|| {
                // Names sharing a word with the one asked for, such as "Push" for "Push left".
                let words: Vec<String> = name.to_lowercase().split_whitespace().filter(|word| word.len() > 2).map(str::to_string).collect();
                let having = |all: bool| -> Vec<&str> {
                    presets()
                        .iter()
                        .map(|preset| preset.name)
                        .filter(|preset| {
                            let preset = preset.to_lowercase();
                            let mut found = words.iter().map(|word| preset.contains(word.as_str()));
                            if all { found.all(|found| found) } else { found.any(|found| found) }
                        })
                        .collect()
                };
                let near = match having(true) {
                    near if near.is_empty() => having(false),
                    near => near,
                };
                let hint = if near.is_empty() { String::new() } else { format!(" Close ones: {}.", near.join(", ")) };
                format!("\"{name}\" is not a transition preset.{hint} list_options with topic \"transitions\" lists them all")
            })?,
        None => existing.map_or_else(|| Recipe::from_value(&json!({})), |transition| transition.recipe),
    };
    let mut value = base.value();
    if let Some(patch) = patch {
        merge(&mut value, patch, "a recipe")?;
    }
    let recipe = Recipe::from_value(&value);
    let overlap = existing.is_some_and(|transition| transition.overlap);
    let duration = duration
        .or(existing.map(|transition| transition.duration))
        .unwrap_or_else(|| (TRANSITION_SECONDS * timeline.rate().as_f64()).round() as i64);
    if duration < 1 {
        return Err("\"duration\" must be at least 1 frame".to_string());
    }
    Ok(Edit::SetTransition { clip: clip.id, transition: Some(Transition { recipe, duration, overlap }) })
}

/// One of a clip's numbers that can have keyframes.
enum Keyable {
    Transform(Property),
    Style(StyleProperty),
    Colour(GradeProperty),
    Text(TextProperty),
    Volume,
}

fn keyable(name: &str) -> Result<Keyable, String> {
    fn find_in<P: Keyed>(name: &str) -> Option<P> {
        P::EVERY.iter().copied().find(|property| property.key_name() == name)
    }
    if name == "volume" {
        return Ok(Keyable::Volume);
    }
    let (family, rest) = name.split_once('.').unwrap_or(("", name));
    let found = match family {
        "transform" => find_in::<Property>(rest).map(Keyable::Transform),
        "style" => find_in::<StyleProperty>(rest).map(Keyable::Style),
        "colour" | "color" => find_in::<GradeProperty>(rest).map(Keyable::Colour),
        "text" => find_in::<TextProperty>(rest).map(Keyable::Text),
        _ => None,
    };
    found.ok_or_else(|| {
        format!(
            "\"{name}\" is not a number that can have keyframes: name it as transform.<name>, style.<name>, colour.<key>, text.<slot>_<number> or volume (list_options lists them)"
        )
    })
}

/// Puts a keyframe of `property` in `keys` (`put`), or takes one or all away. Gives the
/// keyframes after, and when the last is gone the value the clip keeps.
fn change_keys<P: Keyed>(
    keys: &Keyframes<P>,
    property: P,
    put: bool,
    args: &Args,
    clip: &Clip,
    start: i64,
) -> Result<(Keyframes<P>, Option<f32>), String> {
    let mut keys = keys.clone();
    let name = property.key_name();
    if put {
        let frame = args.need_int("frame")?;
        let value = args.need_number("value")? as f32;
        let at = source_frame(clip, start, frame)?;
        if !property.takes(value) {
            return Err(format!("{name} cannot be {value}: list_options gives its range"));
        }
        keys.put(property, at, value);
        return Ok((keys, None));
    }
    let listed = || {
        let frames: Vec<String> = keys.of(property).iter().map(|key| (start + clip.offset_of(key.at)).to_string()).collect();
        frames.join(", ")
    };
    if !keys.is_keyed(property) {
        return Err(format!("{name} has no keyframes"));
    }
    let kept = if args.flag("all")?.unwrap_or(false) {
        let first = keys.of(property).first().map(|key| key.value);
        keys.clear(property);
        first
    } else {
        let frame = args.int("frame")?.ok_or("give the keyframe's \"frame\", or all: true")?;
        let at = clip.source_at(frame - start);
        let at_list = listed();
        let taken = keys.take(property, at).ok_or_else(|| format!("{name} has no keyframe at frame {frame}; it has them at {at_list}"))?;
        Some(taken)
    };
    let kept = if keys.is_keyed(property) { None } else { kept };
    Ok((keys, kept))
}

/// The frame of a clip's media that frame `frame` of the project shows.
fn source_frame(clip: &Clip, start: i64, frame: i64) -> Result<i64, String> {
    if !(start..start + clip.duration).contains(&frame) {
        return Err(format!("frame {frame} is not in the clip, which runs from frame {start} to {}", start + clip.duration - 1));
    }
    Ok(clip.source_at(frame - start))
}

fn key_edit(timeline: &Timeline, args: &Args, put: bool) -> Result<Edit, String> {
    let (_, clip, start) = find(timeline, args.clip_id()?)?;
    let id = clip.id;
    let label = if put { "Keyframe" } else { "Remove keyframe" };
    Ok(match keyable(args.need_text("property")?)? {
        Keyable::Transform(property) => {
            let (keyframes, kept) = change_keys(&clip.keyframes, property, put, args, clip, start)?;
            let mut edits = vec![Edit::SetKeyframes { clip: id, keyframes }];
            if let Some(value) = kept {
                let mut transform = clip.transform;
                property.set(&mut transform, value);
                edits.insert(0, Edit::SetTransform { clip: id, transform });
            }
            Edit::Many { label, edits }
        }
        Keyable::Style(property) => {
            let (keyframes, kept) = change_keys(&clip.style_keys, property, put, args, clip, start)?;
            let mut style = clip.style;
            if let Some(value) = kept {
                property.set(&mut style, value);
            }
            if put {
                // A number keyed of a part that is off would not be seen.
                match property {
                    StyleProperty::ShadowOpacity
                    | StyleProperty::ShadowDistance
                    | StyleProperty::ShadowRadius
                    | StyleProperty::ShadowBlur
                    | StyleProperty::ShadowAngle => style.shadow.on = true,
                    StyleProperty::OutlineOpacity | StyleProperty::OutlineWidth => style.outline.on = true,
                    StyleProperty::InnerLineOpacity | StyleProperty::InnerLineWidth => style.inner_line.on = true,
                    _ => style.inner_shadow.on = true,
                }
            }
            Edit::SetStyle { clip: id, style, keyframes }
        }
        Keyable::Colour(property) => {
            let (keyframes, kept) = change_keys(&clip.grade_keys, property, put, args, clip, start)?;
            let mut edits = vec![Edit::SetGradeKeys { clip: id, keyframes }];
            if let Some(value) = kept {
                let setting = property.setting();
                edits.insert(0, Edit::SetGrade { clip: id, grade: setting.set(&clip.grade, value) });
            }
            Edit::Many { label, edits }
        }
        Keyable::Volume => {
            if put && args.need_number("value")? > f64::from(MOST_VOLUME) {
                return Err(format!("volume must be from 0 (silent) to {MOST_VOLUME} ({MOST_VOLUME} times as loud)"));
            }
            let (keyframes, kept) = change_keys(&clip.volume_keys, VolumeProperty, put, args, clip, start)?;
            let mut edits = vec![Edit::SetVolumeKeys { clip: id, keyframes }];
            if let Some(volume) = kept {
                edits.insert(0, Edit::SetVolume { clip: id, volume });
            }
            Edit::Many { label, edits }
        }
        Keyable::Text(property) => {
            if put && clip.animation.get(property.slot).is_none() {
                return Err(format!(
                    "the clip has no {} animator: give it one with set_text_animation first",
                    property.slot.key()
                ));
            }
            let (keyframes, kept) = change_keys(&clip.animation_keys, property, put, args, clip, start)?;
            let mut animation = clip.animation;
            if let (Some(value), Some(mut animator)) = (kept, animation.get(property.slot)) {
                property.field.set(&mut animator, value);
                animation.set(property.slot, Some(animator));
            }
            Edit::SetAnimation { clip: id, animation, keyframes }
        }
    })
}
