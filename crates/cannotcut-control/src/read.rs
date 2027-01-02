//! The answers that only look: the project, a clip, what can be set, a media file.

use std::path::Path;

use cannotcut_timeline::{
    Clip, Curve, Dip, Ease, Field, GROUPS, Grade, Keyed, Keyframes, Media, MOST_BLUR, MOST_DISTANCE,
    MOST_RADIUS, MOST_WIDTH, Motion, Order, PHOTO_SECONDS, Property, Rate, Section, Shape, Side, Slot, StyleProperty,
    TEXT_PROPERTIES, Timeline, Title, TitleFont, TrackKind, Unit, presets, text_presets,
};
use serde_json::{Map, Value, json};

use crate::Host;
use crate::args::find;

/// How things stand, as the answers that change them give it back.
pub fn state(host: &dyn Host) -> Value {
    let state = host.state();
    let mut value = json!({
        "mode": state.mode,
        "path": state.path,
        "saved": state.saved,
        "undo": state.undo,
        "redo": state.redo,
    });
    if let Some(playhead) = state.playhead {
        value["playhead"] = json!(playhead);
    }
    if !state.inside.is_empty() {
        value["inside_compound_clips"] = json!(state.inside);
    }
    value
}

/// The project and every track and clip in it, in brief.
pub fn project(host: &dyn Host) -> Value {
    let timeline = host.timeline();
    let rate = timeline.rate();
    let (subtitles, music) = (timeline.subtitle_tracks(), timeline.music_tracks());
    let tracks: Vec<Value> = timeline
        .tracks()
        .enumerate()
        .map(|(index, track)| {
            let clips: Vec<Value> = track.clips().map(|(start, clip)| clip_brief(clip, start, track.kind)).collect();
            json!({
                "track": index,
                "kind": kind_name(track.kind),
                "name": track.name,
                "magnetic": track.magnetic,
                "muted": track.muted,
                "volume": (f64::from(track.volume) * 1000.0).round() / 1000.0,
                "hidden": !track.is_seen(),
                "subtitles": subtitles.contains(&index),
                "music": music.contains(&index),
                "end": track.duration(),
                "clips": clips,
            })
        })
        .collect();
    json!({
        "state": state(host),
        "name": timeline.name,
        "fps": rate.as_f64(),
        "fps_chosen": timeline.is_rate_chosen(),
        "rate": [rate.num, rate.den],
        "duration_frames": timeline.duration(),
        "duration_seconds": seconds(timeline, timeline.duration()),
        "light_angle": timeline.light(),
        "canvas": timeline.canvas().map_or_else(|| json!("from the first clip"), |(width, height)| json!([width, height])),
        "markers": timeline.markers().iter().map(|marker| json!([marker.frame, marker.name])).collect::<Vec<_>>(),
        "tracks": tracks,
        "media": timeline.assets().iter().map(|asset| json!({
            "folder": asset.folder,
            "path": asset.media.path().map(|path| path.to_string_lossy().into_owned()),
            "kind": if asset.media.is_project() { "project" } else if asset.sound { "sound" } else if asset.media.is_photo() { "photo" } else { "video" },
        })).collect::<Vec<_>>(),
        "notes": "media is what has been imported, on the timeline or not; add_media puts it there. Times are in frames of the project. Track 0 is the bottom (main) track; higher tracks cover lower ones. Clips are named by their number.",
    })
}

fn kind_name(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Video => "video",
        TrackKind::Audio => "audio",
    }
}

fn clip_kind(clip: &Clip, track: TrackKind) -> &'static str {
    if clip.media.title.as_ref().is_some_and(|title| title.plate.is_some()) {
        "shape"
    } else if clip.media.title.is_some() {
        "text"
    } else if clip.media.is_project() {
        "compound"
    } else if clip.media.is_photo() {
        "photo"
    } else {
        kind_name(track)
    }
}

fn seconds(timeline: &Timeline, frames: i64) -> f64 {
    (frames as f64 / timeline.rate().as_f64() * 1000.0).round() / 1000.0
}

fn clip_brief(clip: &Clip, start: i64, track: TrackKind) -> Value {
    let mut brief = json!({
        "clip": clip.id.number(),
        "name": clip.name,
        "kind": clip_kind(clip, track),
        "start": start,
        "end": start + clip.duration,
        "duration": clip.duration,
    });
    if let Some(title) = &clip.media.title {
        brief["text"] = json!(title.text);
    } else if let Some(path) = clip.media.path() {
        brief["media"] = json!(path);
    }
    let mut has = Vec::new();
    if clip.attached {
        has.push("attached");
    }
    if !clip.transform.is_identity() || !clip.keyframes.is_empty() {
        has.push("transform");
    }
    if !clip.grade.is_neutral() || !clip.grade_keys.is_empty() {
        has.push("colour");
    }
    if clip.style.is_on() || !clip.style_keys.is_empty() {
        has.push("style");
    }
    if !clip.animation.is_none() {
        has.push("text_animation");
    }
    if clip.transition_in.is_some() {
        has.push("transition");
    }
    if clip.transition_out.is_some() {
        has.push("transition_out");
    }
    if clip.steady.is_some() {
        has.push("stabilize");
    }
    if clip.speed != 1.0 {
        has.push("speed");
    }
    if clip.volume != 1.0 || !clip.volume_keys.is_empty() {
        has.push("volume");
    }
    if !has.is_empty() {
        brief["has"] = json!(has);
    }
    brief
}

/// Everything about one clip.
pub fn clip(timeline: &Timeline, id: cannotcut_timeline::ClipId) -> Result<Value, String> {
    let (track, clip, start) = find(timeline, id)?;
    let kind = timeline.track(track).map_or(TrackKind::Video, |track| track.kind);
    let mut value = clip_brief(clip, start, kind);
    value["track"] = json!(track);
    value["source_start"] = json!(clip.source_start);
    value["speed"] = json!(clip.speed);
    value["volume"] = json!(clip.volume);
    value["vocals"] = json!(clip.vocals.key());
    value["pitch"] = json!(clip.pitch);
    // What puts right how the speed changes it.
    value["recommended_pitch"] = json!(clip.counter_pitch());
    value["fade_in"] = json!(clip.fade_in);
    value["fade_out"] = json!(clip.fade_out);
    value["soften_s"] = json!((f64::from(clip.soften.s) * 1000.0).round() / 1000.0);
    value["soften_p"] = json!((f64::from(clip.soften.p) * 1000.0).round() / 1000.0);
    value["attached"] = json!(clip.attached);
    if clip.attached {
        value["attached_to"] = json!(timeline.host_of(clip.id).map(|host| host.number()));
    }
    value["limit_peaks"] = json!(clip.limit);
    value["transparency"] = json!(clip.transparency);
    value["enabled"] = json!(clip.enabled);
    value["transform"] = clip.transform.value();
    value["colour"] = clip.grade.value();
    value["style"] = clip.style.value();
    if let Some(steady) = &clip.steady {
        value["stabilize"] = crate::steady::described(steady);
    }
    if let Some(title) = &clip.media.title {
        value["title"] = title.value();
        if let Some(highlight) = &title.highlight {
            let rate = timeline.rate().as_f64();
            let from = clip.source_start as f64;
            let second = |at: f64| (at / rate) as f32;
            let starts = highlight.starts_of(&title.text, second(from), second(from + clip.duration as f64 * clip.speed));
            let frame = |start: &f32| ((f64::from(*start) * rate - from) / clip.speed).round() as i64;
            value["word_starts"] = json!(starts.iter().map(frame).collect::<Vec<_>>());
        }
        value["text_animation"] = clip.animation.value();
    }
    if let Some(transition) = &clip.transition_in {
        value["transition"] = json!({
            "name": transition.recipe.name(),
            "duration": transition.duration,
            "crossfade": transition.overlap,
            "recipe": transition.recipe.value(),
        });
    }
    if let Some(transition) = &clip.transition_out {
        let ways = timeline.track(track).and_then(|track| track.ways().find(|(_, seen, ..)| seen.id == id));
        value["transition_out"] = json!({
            "name": transition.recipe.name(),
            "duration": transition.duration,
            "recipe": transition.recipe.value(),
            // Not while the clip right after it comes in over it by its own transition.
            "seen": ways.is_some_and(|(.., way_out)| way_out.is_some()),
        });
    }
    let mut keys = Map::new();
    keys_of(&clip.keyframes, "transform", clip, start, &mut keys);
    keys_of(&clip.style_keys, "style", clip, start, &mut keys);
    keys_of(&clip.grade_keys, "colour", clip, start, &mut keys);
    keys_of(&clip.animation_keys, "text", clip, start, &mut keys);
    if let Some(volume) = clip.volume_keys.value().get("volume").and_then(Value::as_array) {
        let at_frames = volume.iter().filter_map(|key| Some(json!([start + clip.offset_of(key.get(0)?.as_i64()?), key.get(1)?])));
        keys.insert("volume".to_string(), Value::Array(at_frames.collect()));
    }
    value["keyframes"] = Value::Object(keys);
    value["notes"] = json!(
        "Keyframes are [frame, value] pairs at frames of the project. A keyed number goes by its keyframes, not by the value set on the clip."
    );
    Ok(value)
}

/// `keyframes`' keyed numbers, by `family.name`, each a list of [frame, value] at frames of
/// the project.
fn keys_of<P: Keyed>(keyframes: &Keyframes<P>, family: &str, clip: &Clip, start: i64, into: &mut Map<String, Value>) {
    for &property in P::EVERY {
        if !keyframes.is_keyed(property) {
            continue;
        }
        let keys: Vec<Value> = keyframes
            .of(property)
            .iter()
            .map(|key| json!([start + clip.offset_of(key.at), key.value]))
            .collect();
        into.insert(format!("{family}.{}", property.key_name()), Value::Array(keys));
    }
}

/// What can be set, for one `topic` or all of them.
pub fn options(topic: &str) -> Result<Value, String> {
    let mut all = Map::new();
    let every = topic == "all";
    let mut known = false;
    if every || topic == "transform" {
        known = true;
        let numbers: Map<String, Value> = Property::ALL
            .iter()
            .map(|property| {
                let about = match property {
                    Property::X => "how far the centre moves right, as a share of the frame's width (0 centred)",
                    Property::Y => "how far the centre moves down, as a share of the frame's height (0 centred)",
                    Property::ScaleX => "width: 1 as fitted to the frame, 0.5 half",
                    Property::ScaleY => "height: 1 as fitted to the frame, 0.5 half",
                    Property::Rotation => "degrees, clockwise",
                    Property::SkewX => "degrees the sides lean",
                    Property::SkewY => "degrees the top and bottom lean",
                    Property::Opacity => "0 unseen to 1 covering what is below",
                };
                (property.name().to_string(), json!(about))
            })
            .collect();
        all.insert(
            "transform".to_string(),
            json!({
                "numbers": numbers,
                "neutral": cannotcut_timeline::Transform::IDENTITY.value(),
                "set_with": "set_transform (\"scale\" sets both scale_x and scale_y); keyframes as \"transform.<name>\"",
            }),
        );
    }
    if every || topic == "colour" || topic == "color" {
        known = true;
        let sliders: Vec<Value> = Grade::SETTINGS
            .iter()
            .map(|setting| {
                json!({
                    "key": setting.key,
                    "name": setting.name,
                    "section": section_name(setting.section),
                    "min": setting.min,
                    "max": setting.max,
                    "neutral": setting.neutral,
                })
            })
            .collect();
        all.insert(
            "colour".to_string(),
            json!({
                "sliders": sliders,
                "wheels": "three wheels, lift (shadows), gamma (midtones) and gain (highlights): [x, y] each within the unit circle; the direction is the hue pushed towards (0 degrees red, counter-clockwise), the length how strongly. Their brightness is the sliders lift_level, gamma_level and gain_level.",
                "curves": "four curves, master, red, green and blue: up to 8 [x, y] points from 0 to 1, put in order, with ends at x 0 and 1 added when missing; [[0,0],[1,1]] leaves the picture as it is.",
                "set_with": "set_grade; keyframes as \"colour.<key>\" (sliders only)",
            }),
        );
    }
    if every || topic == "style" {
        known = true;
        let numbers: Map<String, Value> = StyleProperty::ALL
            .iter()
            .map(|property| {
                let (low, high) = property.range();
                (property.name().to_string(), json!([low, high]))
            })
            .collect();
        all.insert(
            "style".to_string(),
            json!({
                "parts": {
                    "shadow": "drop shadow under the picture: on, color [r,g,b] 0-255, opacity 0-1, distance, radius (how far it spreads past the edge), blur, angle (degrees clockwise from right), aim",
                    "outline": "line round the outside: on, color, opacity, width",
                    "inner_line": "line just inside the edge: on, color, opacity, width",
                    "inner_shadow": "shadow cast inwards from the edge: as shadow",
                    "backdrop": "text clips only: a box behind the words that fits itself to them: on, color, opacity, side and top (the room beside and above them, in heights of a line), round (0 square to 1 round ends)",
                },
                "aim": "\"light\" follows the project's light angle (set_light), \"own\" uses the shadow's own angle, {\"clip\": n} falls the way clip n's shadow does",
                "units": format!("distance (to {MOST_DISTANCE}), radius (to {MOST_RADIUS}), blur (to {}) and width (to {MOST_WIDTH}) are shares of the frame's height", StyleProperty::ShadowBlur.range().1),
                "keyable_numbers": numbers,
                "set_with": "set_style with any of the parts, each only what changes; keyframes as \"style.<name>\"",
            }),
        );
    }
    if every || topic == "text" {
        known = true;
        let fields: Map<String, Value> = Field::ALL
            .iter()
            .map(|field| {
                let (low, high) = field.range();
                (field.key().to_string(), json!([low, high]))
            })
            .collect();
        let presets: Map<String, Value> = Slot::ALL
            .iter()
            .map(|slot| {
                let names: Vec<&str> = text_presets(*slot).iter().map(|(name, _)| *name).collect();
                (slot.key().to_string(), json!(names))
            })
            .collect();
        let keyable: Vec<String> = TEXT_PROPERTIES.iter().map(|property| format!("text.{}", property.key_name())).collect();
        all.insert(
            "text".to_string(),
            json!({
                "title": {
                    "fonts": TitleFont::ALL.iter().map(TitleFont::key).collect::<Vec<_>>(),
                    "installed_fonts": format!("any of the {} faces installed on this computer, by name (\"Segoe UI Bold\"); list_options with topic \"fonts\" lists them", cannotcut_export::installed_fonts().len()),
                    "missing_characters": "a character the face lacks (an arrow, a tick, another script) is drawn from an installed face that has it",
                    "size": format!("height of a line as a share of the frame's height, {} to {}", Title::SIZES.start(), Title::SIZES.end()),
                    "color": "\"#rrggbb\" or \"#rrggbbaa\"",
                    "wrap": format!("the width lines are kept within, as a share of the frame's width, {} to {} ({} for new text); longer lines go on in the next, evenly. 0 leaves them as they are written", Title::WRAPS.start(), Title::WRAPS.end(), Title::DEFAULT_WRAP),
                },
                "animation": {
                    "slots": "in (coming in: each unit starts as the animator says and ends at rest), out (going out: from rest to as it says), loop (swinging while shown)",
                    "unit": Unit::ALL.iter().map(|unit| unit.key()).collect::<Vec<_>>(),
                    "order": Order::ALL.iter().map(|order| order.key()).collect::<Vec<_>>(),
                    "curve": Curve::ALL.iter().map(|curve| curve.key()).collect::<Vec<_>>(),
                    "numbers": fields,
                    "number_meanings": "duration: seconds the sweep takes; overlap: 0 one unit after another, 1 all together; move_x, move_y: shares of the frame's height; scale: 1 as it is; rotation: degrees; opacity: 0-1; blur: share of the frame's height",
                    "presets": presets,
                },
                "keyable_numbers": keyable,
                "set_with": "add_text, set_clip (words, font, size, colour, wrap), set_text_animation; keyframes as \"text.<slot>_<number>\"",
            }),
        );
    }
    if every || topic == "transitions" {
        known = true;
        let groups: Map<String, Value> = GROUPS
            .iter()
            .map(|group| {
                let names: Vec<&str> = presets().iter().filter(|preset| preset.group == *group).map(|preset| preset.name).collect();
                (group.to_string(), json!(names))
            })
            .collect();
        all.insert(
            "transitions".to_string(),
            json!({
                "presets": groups,
                "recipe": {
                    "motion": Motion::ALL.iter().map(|motion| motion.key()).collect::<Vec<_>>(),
                    "shape": Shape::ALL.iter().map(|shape| shape.key()).collect::<Vec<_>>(),
                    "from": Side::ALL.iter().map(|side| side.key()).collect::<Vec<_>>(),
                    "ease": Ease::ALL.iter().map(|ease| ease.key()).collect::<Vec<_>>(),
                    "dip": Dip::ALL.iter().map(|dip| dip.key()).collect::<Vec<_>>(),
                    "dissolve": "true or false",
                    "softness": "0 to 1, the shape's edge",
                    "flash": "0 to 1",
                    "blur": format!("0 to {MOST_BLUR}"),
                },
                "set_with": "set_transition on the clip coming in (or with edge out, on the one going out, where it is played backwards), with a preset's name or a recipe, and a duration in frames",
            }),
        );
    }
    // Not in "all": a computer can have hundreds.
    if topic == "fonts" {
        known = true;
        all.insert(
            "fonts".to_string(),
            json!({
                "shipped": TitleFont::ALL.iter().map(TitleFont::key).collect::<Vec<_>>(),
                "installed": cannotcut_export::installed_fonts(),
            }),
        );
    }
    if !known {
        return Err(format!(
            "topic \"{topic}\" is not one: transform, colour, style, text, fonts, transitions or all"
        ));
    }
    Ok(Value::Object(all))
}

fn section_name(section: Section) -> &'static str {
    match section {
        Section::Basic => "basic",
        Section::Tone => "light",
        Section::Color => "colour",
        Section::Bands => "colour bands (HSL)",
        Section::Wheels => "wheels",
        Section::Curves => "curves",
        Section::Filters => "filters",
    }
}

/// What a media file holds.
pub fn media_info(path: &Path) -> Result<Value, String> {
    let facts = cannotcut_media::probe(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let seconds = (facts.seconds * 1000.0).round() / 1000.0;
    if !facts.has_pictures {
        return Ok(json!({
            "path": path,
            "kind": "sound only",
            "seconds": seconds,
            "codec": facts.codec,
            "has_sound": true,
            "notes": "add_media puts it on an audio track",
        }));
    }
    if Media::from_photo(path, Rate::new(1, 1)).is_photo() {
        return Ok(json!({
            "path": path,
            "kind": "photo",
            "width": facts.width,
            "height": facts.height,
            "codec": facts.codec,
            "has_sound": false,
            "has_alpha": facts.has_alpha,
            "notes": format!("add_media puts it on the timeline for {PHOTO_SECONDS} seconds, or for \"duration\"; it can be trimmed as long as wanted"),
        }));
    }
    let fps = f64::from(facts.frame_rate.num) / f64::from(facts.frame_rate.den.max(1));
    Ok(json!({
        "path": path,
        "kind": "video",
        "width": facts.width,
        "height": facts.height,
        "fps": fps,
        "frames": facts.frame_count,
        "seconds": seconds,
        "codec": facts.codec,
        "has_sound": facts.has_sound,
        "has_alpha": facts.has_alpha,
    }))
}
