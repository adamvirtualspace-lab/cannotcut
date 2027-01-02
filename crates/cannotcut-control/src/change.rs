//! The requests that change the project, each made into one edit.

use std::sync::Arc;

use cannotcut_timeline::{
    CANVAS_SIDES, FRAME_RATES, Rate, Clip, ClipId, Edge, Edit, GRADE_PROPERTIES, Grade, GradeProperty, Highlight, Keyed, Keyframes, MOST_VOLUME,
    NewClip, PITCHES, Part, Placement, Property, Recipe, Slot, Style, StyleProperty, TEXT_PROPERTIES,
    TextAnimation, TextProperty, Timeline, Plate, Title, TitleFont, ToneCurve, Track, TrackKind,
    Transform, Transition, Vocals, VolumeProperty, Unit, Order, Curve, Field, Fit, Hide, HideWay, presets, text_presets,
};
use serde_json::{Map, Value, json};

use crate::args::{Args, find};
use crate::{Host, captions, import, read, resolve, sound};

/// How long a text clip lasts unless asked otherwise, as in the editor.
const TEXT_SECONDS: f64 = 3.0;
const SHAPE_ARGUMENTS: [&str; 9] =
    ["fill", "strength", "width", "height", "round", "round_top_left", "round_top_right", "round_bottom_right", "round_bottom_left"];
/// How long a transition lasts unless asked otherwise.
const TRANSITION_SECONDS: f64 = 1.0;

/// The tools that make one edit each, which a batch can take.
pub const EDITS: [&str; 30] = [
    "add_media", "add_shape", "add_text", "add_track", "remove_track", "move_track", "set_track", "move_clip",
    "trim_clip", "split_clip", "delete_clips", "set_clip", "set_transform", "set_grade", "set_style",
    "set_text_animation", "set_transition", "set_keyframe", "remove_keyframe", "set_canvas", "set_frame_rate", "set_light",
    "replace_media", "replace_words", "import_captions",
    "match_loudness", "dip_music", "set_marker", "paste_look", "ripple_time",
];

pub fn run(host: &mut dyn Host, tool: &str, args: &Args) -> Result<Value, String> {
    let along = args.flag("move_others")?.unwrap_or(false);
    if tool == "add_media" {
        return add_media(host, args, along);
    }
    let counted = match tool {
        "replace_words" => Some(("replaced", captions::replace(host.timeline(), args)?)),
        "import_captions" => Some(("lines", captions::import(host, args)?)),
        "match_loudness" => Some(("clips", sound::match_loudness(host, args)?)),
        "replace_media" => Some(("clips", replace_media(host, args)?)),
        _ => None,
    };
    if tool == "ripple_time" {
        return ripple_time(host, args);
    }
    if let Some((what, (edit, count))) = counted {
        let mut answer = finish(host, &edit, along)?;
        answer[what] = json!(count);
        return Ok(answer);
    }
    let timeline = host.timeline();
    let edit = match tool {
        "dip_music" => sound::dip(host, args)?,
        "set_marker" => set_marker(timeline, args)?,
        "paste_look" => paste_look(timeline, args)?,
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
        "set_frame_rate" => set_frame_rate(timeline, args)?,
        "set_light" => Edit::SetLight { angle: args.need_number("angle")? as f32 },
        _ => return Err(format!("there is no tool \"{tool}\"")),
    };
    finish(host, &edit, along)
}

fn ripple_time(host: &mut dyn Host, args: &Args) -> Result<Value, String> {
    let before = host.timeline().clone();
    let tracks = |name: &str| -> Result<Vec<usize>, String> {
        let wrong = || format!("\"{name}\" must be a list of track indexes the project has");
        let Some(list) = args.get(name) else {
            return Ok(Vec::new());
        };
        let list = list.as_array().ok_or_else(wrong)?;
        let there = |index: &Value| index.as_u64().map(|index| index as usize).filter(|index| before.track(*index).is_some());
        list.iter().map(|index| there(index).ok_or_else(wrong)).collect()
    };
    let keep = tracks("keep_tracks")?;
    let mut edits: Vec<Edit> =
        tracks("music_tracks")?.into_iter().map(|track| Edit::SetMusic { track, on: Some(true) }).collect();
    let fit = match args.text("fit")? {
        None | Some("cut") => Fit::Cut,
        Some("speed") => Fit::Speed { drift: args.int("drift")?.unwrap_or(20).clamp(1, 1000) },
        Some(other) => return Err(format!("fit \"{other}\" is not one: \"cut\" or \"speed\"")),
    };
    match (args.get("remove"), args.int("insert_at")?) {
        (Some(ranges), None) => {
            let wrong = "\"remove\" must be a list of [from, to] frames, each to after its from";
            let read = |range: &Value| {
                let (from, to) = (range.get(0)?.as_i64()?, range.get(1)?.as_i64()?);
                (from >= 0 && to > from).then_some((from, to))
            };
            // What find_silences has nothing to take of comes as null.
            let list = ranges.as_array().ok_or(wrong)?.iter().filter(|range| !range.is_null());
            let ranges: Vec<(i64, i64)> = list.map(read).collect::<Option<_>>().filter(|list: &Vec<_>| !list.is_empty()).ok_or(wrong)?;
            edits.push(Edit::RemoveTime { ranges, keep, fit });
        }
        (None, Some(at)) => edits.push(Edit::InsertTime { at, frames: args.need_int("frames")?, keep }),
        _ => return Err("give \"remove\", or \"insert_at\" and \"frames\"".to_string()),
    }
    let label = edits.last().map_or("Time", Edit::label);
    let mut answer = finish(host, &Edit::Many { label, edits }, false)?;
    let after = host.timeline();
    answer["duration_frames"] = json!(after.duration());
    let sped: Vec<u64> = after.sped_since(&before).into_iter().map(ClipId::number).collect();
    if !sped.is_empty() {
        answer["sped_up"] = json!(sped);
        answer["about"] = json!("these play faster, so any sound they have is higher: mute them, or set_clip with their recommended_pitch");
    }
    Ok(answer)
}

fn set_marker(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let frame = args.need_int("frame")?;
    let there = timeline.markers().into_iter().find(|marker| marker.frame == frame);
    if args.flag("remove")?.unwrap_or(false) {
        there.ok_or_else(|| format!("there is no marker at frame {frame}"))?;
        return Ok(Edit::SetMarker { frame, name: None });
    }
    if let Some(to) = args.int("to")? {
        there.ok_or_else(|| format!("there is no marker at frame {frame}"))?;
        return Ok(Edit::MoveMarker { from: frame, to });
    }
    let name = args.text("name")?.map(str::to_string).or(there.map(|marker| marker.name)).unwrap_or_default();
    Ok(Edit::SetMarker { frame, name: Some(name) })
}

fn paste_look(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let from = find(timeline, args.clip_named("from")?)?.1;
    let known = || Part::ALL.map(Part::key).join(", ");
    let parts = args.get("parts").and_then(Value::as_array).filter(|parts| !parts.is_empty());
    let parts: Vec<Part> = parts
        .ok_or_else(|| format!("\"parts\" must list some of {}", known()))?
        .iter()
        .map(|part| {
            part.as_str().and_then(Part::from_key).ok_or_else(|| format!("{part} is not a part: {}", known()))
        })
        .collect::<Result<_, _>>()?;
    let mut edits = Vec::new();
    for id in args.clip_ids("clips")? {
        edits.extend(cannotcut_timeline::paste_look(from, find(timeline, id)?.1, &parts));
    }
    if edits.is_empty() {
        return Err("none of that is something both clips have".to_string());
    }
    Ok(Edit::Many { label: "Paste look", edits })
}

fn set_frame_rate(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    if args.flag("from_first_clip")?.unwrap_or(false) {
        if args.has("fps") {
            return Err("give \"fps\" or \"from_first_clip\", not both".to_string());
        }
        return Ok(Edit::SetRate { rate: timeline.first_clip_rate().unwrap_or(timeline.rate()), chosen: false });
    }
    let fps = args.need_number("fps")?;
    let rate = Rate::from_f64(fps).filter(|rate| FRAME_RATES.contains(&rate.as_f64()));
    let rate = rate.ok_or_else(|| format!("fps must be from {} to {}", FRAME_RATES.start(), FRAME_RATES.end()))?;
    Ok(Edit::SetRate { rate, chosen: true })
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

/// `edit`, and with it, as one, what moves along the clips and markers it leaves behind on other
/// tracks; how many of those had no room to go all the way.
pub(crate) fn with_others(timeline: &Timeline, edit: &Edit) -> Result<(Edit, usize), String> {
    let mut made = timeline.clone();
    made.apply(edit).map_err(|error| error.to_string())?;
    Ok(match made.left_behind(timeline) {
        Some(left) => (Edit::Many { label: edit.label(), edits: vec![edit.clone(), left.edit] }, left.short),
        None => (edit.clone(), 0),
    })
}

/// What an edit that made `after` out of `before` left behind, to be told.
pub(crate) fn told_left(after: &Timeline, before: &Timeline) -> Option<Value> {
    let left = after.left_behind(before)?;
    Some(json!({
        "moved_frames": left.frames,
        "clips": left.clips,
        "tracks": left.tracks,
        "markers": left.markers,
        "about": "what follows on the magnetic track moved by moved_frames, and these on other tracks did not, so they may be over the wrong picture now. To take them along, undo and do it again with \"move_others\": true",
    }))
}

/// Makes `edit` and says what came of it; with `along`, what it leaves behind on other tracks is
/// moved too.
pub(crate) fn finish(host: &mut dyn Host, edit: &Edit, along: bool) -> Result<Value, String> {
    let before = host.timeline().clone();
    let (whole, short) = if along { with_others(&before, edit)? } else { (edit.clone(), 0) };
    let created = host.apply(&whole)?;
    let mut answer = json!({ "done": edit.label() });
    if short > 0 {
        answer["no_room"] = json!(format!("{short} clips on other tracks could not go all the way: others are in the way"));
    }
    if !along
        && !edit.is_of_all_tracks()
        && let Some(left) = told_left(host.timeline(), &before)
    {
        answer["left_behind"] = left;
    }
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

fn add_media(host: &mut dyn Host, args: &Args, along: bool) -> Result<Value, String> {
    let path = resolve(host, args.need_text("path")?)?;
    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("otio")) {
        return Err("a project goes in as a compound clip from the editor's own media panel; add_media takes videos, photos and sound files".to_string());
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
    // The first video after photos can change the rate frames are counted at.
    let at = args.int("at")?.unwrap_or_else(|| found.map_or(0, Track::duration));
    let at = if timeline.duration() > 0 { timeline.rate().rescale_nearest(at, timeline.rate_with(&asset)) } else { at };
    let mode = found.map_or(Ok(Placement::Overwrite), |found| placement(args, found))?;
    let start = args.number("from")?;
    if start.is_some_and(|start| start < 0.0) {
        return Err("\"from\" cannot be below 0".to_string());
    }
    let end = match (args.number("to")?, args.number("duration")?) {
        (Some(_), Some(_)) => return Err("give \"to\" or \"duration\", not both".to_string()),
        (to, duration) => to.or(duration.map(|duration| start.unwrap_or(0.0) + duration)),
    };
    let part = (start.is_some() || end.is_some()).then(|| start.unwrap_or(0.0)..end.unwrap_or(f64::MAX));
    if part.as_ref().is_some_and(|part| part.end <= part.start) {
        return Err("the part ends before it begins".to_string());
    }
    let short = if part.is_some() { "the file is over before that part begins, or it is shorter than one frame" } else { short };
    let edit = timeline.place_part(&asset, part, track, at, mode).ok_or(short)?;
    finish(host, &edit, along)
}

/// The edit that puts another file in a clip, or in every clip that plays the same one; and how
/// many clips that is.
fn replace_media(host: &dyn Host, args: &Args) -> Result<(Edit, usize), String> {
    let timeline = host.timeline();
    let (_, clip, _) = find(timeline, args.clip_id()?)?;
    if clip.media.title.is_some() {
        return Err("that is a text clip or shape: it plays no file".to_string());
    }
    let path = resolve(host, args.need_text("path")?)?;
    let with = import(&path, timeline.rate())?;
    let start = args.number("from")?.map(|seconds| (seconds * timeline.rate().as_f64()).round() as i64);
    let everywhere = args.flag("everywhere")?.unwrap_or(false);
    let (clips, old) = if everywhere {
        (timeline.clips_of(&clip.media), Some(clip.media.clone()))
    } else {
        (vec![clip.id], None)
    };
    let count = clips.len();
    Ok((Edit::Replace { clips, old, with, start }, count))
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

/// The words, face, size and colour in `args`, over `title`. `time` gives the seconds of the
/// clip's own time at a frame counted from its start.
fn titled(mut title: Title, args: &Args, time: impl Fn(i64) -> f32) -> Result<(Title, bool), String> {
    let mut changed = false;
    if let Some(text) = args.text("text")? {
        title = title.with_text(text);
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
    if let Some(highlight) = args.text("highlight")? {
        let now = title.highlight.take().unwrap_or_default();
        title.highlight = Some(match highlight {
            "off" => Highlight { on: false, ..now },
            "on" => Highlight { on: true, ..now },
            color => {
                let hex = color.strip_prefix('#').unwrap_or(color);
                let bytes = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6);
                let [_, red, green, blue] = bytes
                    .ok_or_else(|| format!("highlight \"{color}\" is not \"#rrggbb\", \"on\" or \"off\""))?
                    .to_be_bytes();
                Highlight { on: true, color: [red, green, blue], ..now }
            }
        });
        changed = true;
    }
    if let Some(starts) = args.get("word_starts") {
        let frames: Option<Vec<i64>> = starts.as_array().and_then(|starts| starts.iter().map(Value::as_i64).collect());
        let frames = frames.ok_or("\"word_starts\" must be a list of frames")?;
        let count = title.text.split_whitespace().count();
        if !frames.is_empty() && frames.len() != count {
            return Err(format!("word_starts has {} frames, and there are {count} words: give one for each, or [] to share the time", frames.len()));
        }
        if !frames.is_sorted() {
            return Err("word_starts must be in order".to_string());
        }
        let now = title.highlight.take().unwrap_or_default();
        title.highlight = Some(Highlight { starts: frames.into_iter().map(time).collect(), ..now });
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
        if let Some(fill) = args.text("fill")? {
            let size = plate.hides.map_or(Hide::USUAL, |hide| hide.size);
            let way = HideWay::ALL.into_iter().find(|way| way.key() == fill);
            if way.is_none() && fill != "color" {
                return Err(format!("fill \"{fill}\" is not one: \"color\", \"blur\" or \"pixels\""));
            }
            plate.hides = way.map(|way| Hide { way, size });
            changed = true;
        }
        if let Some(strength) = args.number("strength")? {
            let Some(hide) = &mut plate.hides else {
                return Err("strength is for a shape whose fill is \"blur\" or \"pixels\"".to_string());
            };
            if !Hide::SIZES.contains(&(strength as f32)) {
                return Err(format!("strength must be from {} to {}", Hide::SIZES.start(), Hide::SIZES.end()));
            }
            hide.size = strength as f32;
            changed = true;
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
    let (shape, _) = titled(Title::shape(Plate { width: 0.5, height: 0.3, round: [0.0; 4], hides: None }), args, |_| 0.0)?;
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
        // One that hides what is under it has to be over all of it.
        None if shape.plate.is_some_and(|plate| plate.hides.is_some()) => {
            Ok(timeline.add_shape_on_top(shape, at, duration))
        }
        None => Ok(timeline.add_shape(shape, at, duration)),
    }
}

fn add_text(timeline: &Timeline, playhead: Option<i64>, args: &Args) -> Result<Edit, String> {
    let rate = timeline.rate();
    let (title, _) = titled(Title::new("Text"), args, |frame| (frame as f64 / rate.as_f64()) as f32)?;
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
    if let Some(volume) = args.number("volume")? {
        if !(0.0..=f64::from(MOST_VOLUME)).contains(&volume) {
            return Err(format!("volume must be from 0 (silent) to {MOST_VOLUME} ({MOST_VOLUME} times as loud)"));
        }
        edits.push(Edit::SetTrackVolume { track, volume: volume as f32 });
    }
    if let Some(hidden) = args.flag("hidden")? {
        edits.push(Edit::SetHidden { track, hidden });
    }
    if let Some(magnetic) = args.flag("magnetic")? {
        edits.push(Edit::SetMagnetic { track, magnetic });
    }
    if let Some(on) = args.flag("subtitles")? {
        edits.push(Edit::SetSubtitles { track, on: Some(on) });
    }
    one_or_many("Track", edits, "give \"muted\", \"volume\", \"hidden\", \"magnetic\" or \"subtitles\"")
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
    if let Some(pitch) = args.number("pitch")? {
        if !PITCHES.contains(&(pitch as f32)) {
            return Err(format!("pitch must be from {} to {} semitones", PITCHES.start(), PITCHES.end()));
        }
        edits.push(Edit::SetPitch { clip: clip.id, pitch: pitch as f32 });
    }
    if args.has("fade_in") || args.has("fade_out") {
        let fade_in = args.int("fade_in")?.unwrap_or(clip.fade_in);
        let fade_out = args.int("fade_out")?.unwrap_or(clip.fade_out);
        if fade_in < 0 || fade_out < 0 || fade_in + fade_out > clip.duration {
            return Err(format!("the fades must be 0 or more frames, and together no more than the clip's {}", clip.duration));
        }
        edits.push(Edit::SetFades { clip: clip.id, fade_in, fade_out });
    }
    if args.has("soften_s") || args.has("soften_p") {
        let mut soften = clip.soften;
        for (name, much) in [("soften_s", &mut soften.s), ("soften_p", &mut soften.p)] {
            if let Some(wanted) = args.number(name)? {
                *much = wanted as f32;
            }
        }
        if !soften.is_valid() {
            return Err("soften_s and soften_p must be from 0 (off) to 1".to_string());
        }
        edits.push(Edit::SetSoften { clip: clip.id, soften });
    }
    if let Some(on) = args.flag("attached")? {
        if on && timeline.host_of(clip.id).is_none() {
            return Err("it starts over no clip on a lower track, or is on a magnetic track, where clips keep together anyway: there is nothing to attach it to".to_string());
        }
        edits.push(Edit::SetAttached { clip: clip.id, on });
    }
    if let Some(on) = args.flag("limit_peaks")? {
        edits.push(Edit::SetLimit { clip: clip.id, on });
    }
    if let Some(on) = args.flag("transparency")? {
        edits.push(Edit::SetTransparency { clip: clip.id, on });
    }
    let words = ["text", "font", "size", "color", "wrap", "highlight", "word_starts"].iter().chain(&SHAPE_ARGUMENTS).any(|name| args.has(name));
    if words {
        let Some(title) = clip.media.title.clone() else {
            return Err("text, font, size, color, wrap, width, height and round are for text clips and shapes".to_string());
        };
        let given = |names: &[&str]| names.iter().any(|name| args.has(name));
        if title.plate.is_some() && given(&["text", "font", "size", "wrap", "highlight", "word_starts"]) {
            return Err("text, font, size, wrap, highlight and word_starts are for text clips; this is a shape".to_string());
        }
        if title.plate.is_none() && given(&SHAPE_ARGUMENTS) {
            return Err("width, height and round are for shapes; this is a text clip".to_string());
        }
        let rate = timeline.rate().as_f64();
        let time = |frame: i64| ((clip.source_start as f64 + frame as f64 * clip.speed) / rate) as f32;
        let (title, _) = titled(title, args, time)?;
        edits.push(Edit::SetMedia { clip: clip.id, media: Arc::new(clip.media.with_title(title)) });
    }
    one_or_many("Clip", edits, "give at least one of volume, vocals, speed, pitch, fade_in, fade_out, soften_s, soften_p, attached, limit_peaks, transparency, text, font, size, color, wrap, highlight, word_starts")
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

const STYLE_PARTS: [&str; 5] = ["shadow", "outline", "inner_line", "inner_shadow", "backdrop"];

/// Whether a clip is words, which alone have a backdrop.
fn need_words(clip: &Clip) -> Result<(), String> {
    let words = clip.media.title.as_ref().is_some_and(|title| title.plate.is_none());
    if words { Ok(()) } else { Err("a backdrop is for text clips".to_string()) }
}

fn set_style(timeline: &Timeline, args: &Args) -> Result<Edit, String> {
    let (_, clip, _) = find(timeline, args.clip_id()?)?;
    let reset = args.flag("reset")?.unwrap_or(false);
    let mut value = if reset { Style::NONE.value() } else { clip.style.value() };
    let mut given = false;
    for part in STYLE_PARTS {
        if let Some(patch) = args.object(part)? {
            given = true;
            if part == "backdrop" {
                need_words(clip)?;
            }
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
        return Err("give shadow, outline, inner_line, inner_shadow or backdrop (each only what changes), or reset".to_string());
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
    let edge = match args.text("edge")? {
        None | Some("in") => Edge::Start,
        Some("out") => Edge::End,
        Some(_) => return Err("\"edge\" must be in or out".to_string()),
    };
    if args.flag("remove")?.unwrap_or(false) {
        return Ok(Edit::SetTransition { clip: clip.id, edge, transition: None });
    }
    let preset = args.text("preset")?;
    let patch = args.object("recipe")?;
    let duration = args.int("duration")?;
    if preset.is_none() && patch.is_none() && duration.is_none() {
        return Err("give a preset, a recipe, a duration, or remove".to_string());
    }
    let existing = match edge {
        Edge::Start => clip.transition_in.as_ref(),
        Edge::End => clip.transition_out.as_ref(),
    };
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
        // One set before the clip was trimmed can be longer than the clip is now.
        .or(existing.map(|transition| transition.duration.min(clip.duration)))
        .unwrap_or_else(|| (TRANSITION_SECONDS * timeline.rate().as_f64()).round() as i64);
    if duration < 1 {
        return Err("\"duration\" must be at least 1 frame".to_string());
    }
    Ok(Edit::SetTransition { clip: clip.id, edge, transition: Some(Transition { recipe, duration, overlap }) })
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
                    StyleProperty::InnerShadowOpacity
                    | StyleProperty::InnerShadowDistance
                    | StyleProperty::InnerShadowRadius
                    | StyleProperty::InnerShadowBlur
                    | StyleProperty::InnerShadowAngle => style.inner_shadow.on = true,
                    StyleProperty::BackdropOpacity
                    | StyleProperty::BackdropSide
                    | StyleProperty::BackdropTop
                    | StyleProperty::BackdropRound => {
                        need_words(clip)?;
                        style.backdrop.on = true;
                    }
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
