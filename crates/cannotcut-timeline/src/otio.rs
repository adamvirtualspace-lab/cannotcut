//! Reading and writing timelines as OpenTimelineIO JSON.
//!
//! The file is the standard format, so other tools can open it. What cannotcut cannot edit yet
//! (transitions, generated media) is refused by name when reading, instead of being dropped
//! quietly. A linked project used inside another is a clip whose media is the other `.otio`
//! file; one kept inside it (a compound clip) is a stack of tracks in place of a clip, as
//! OpenTimelineIO nests timelines. See the `nest` module. Metadata, effects and markers it does
//! not understand are carried through unchanged.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::Grade;
use crate::Error;
use crate::model::{
    Asset, CANVAS_SIDES, Clip, ClipId, Dips, Extras, FrameRange, Item, LIGHT, MAX_FRAMES, Media, PITCHES, Rate, SPEEDS, Timeline, Track,
    Soften, TrackKind, Vocals, new_id, tidy_folder,
};
use crate::animate::{TextAnimation, TextProperty};
use crate::steady::Steady;
use crate::style::{Aim, Style, StyleProperty};
use crate::transform::{Key, Keyframes, Transform};
use crate::title::Title;
use crate::rest::{self, known, put_back, put_back_clip, unknown};
use crate::transition::{Recipe, Transition};

/// The metadata key under which cannotcut keeps what the format has no field for.
const OWN_METADATA: &str = "cannotcut";
/// What the files written here are numbered. It goes up when an older cannotcut would do harm by
/// saving over a newer file, more than it can help by keeping what it does not know.
pub const FORMAT: u64 = 2;
/// The `generator_kind` of a text clip's media.
const TITLE_GENERATOR: &str = "cannotcut.text";
/// The name OpenTimelineIO gives a clip's media reference when there is only one.
const DEFAULT_MEDIA: &str = "DEFAULT_MEDIA";
/// The rate of a timeline whose file gives no hint of one.
const FALLBACK_RATE: Rate = Rate::new(30, 1);

type Object = Map<String, Value>;

impl Timeline {
    /// Writes the file under another name first and swaps it in, so a crash while saving cannot
    /// leave half a project behind. A file of a newer cannotcut is not written over.
    pub fn save(&self, path: &Path) -> Result<(), Error> {
        if self.newer && fs::read_to_string(path).is_ok_and(|text| format_of(&text) > FORMAT) {
            return Err(Error(
                "this project was saved by a newer cannotcut: update this one, or save under another name".to_string(),
            ));
        }
        let mut partial = path.as_os_str().to_owned();
        partial.push(".saving");
        let partial = Path::new(&partial);
        fs::write(partial, self.to_otio()).map_err(|error| Error::new("write project", error))?;
        fs::rename(partial, path).map_err(|error| Error::new("write project", error))
    }

    pub fn to_otio(&self) -> String {
        let mut metadata = self.metadata.clone();
        let mut own = json!({ "format": FORMAT, "rate": rate_json(self.rate), "light": self.light });
        if self.rate_chosen {
            own["rate_chosen"] = json!(true);
        }
        if let Some((width, height)) = self.canvas {
            own["canvas"] = json!([width, height]);
        }
        if !self.assets.is_empty() {
            own["assets"] = write_assets(&self.assets);
        }
        if !self.folders.is_empty() {
            own["folders"] = json!(self.folders);
        }
        if let (Value::Object(own), Some(Value::Object(rest))) = (&mut own, metadata.get(OWN_METADATA)) {
            put_back(own, rest);
        }
        metadata.insert(OWN_METADATA.to_string(), own);
        // Clips are given new ids each time a project is read, so a shadow that follows
        // another clip names that clip by its place among the clips, in order.
        let mut placed = self.clone();
        let order: Vec<ClipId> = self.tracks().flat_map(|track| track.clips()).map(|(_, clip)| clip.id).collect();
        placed.retarget_aims(|id| order.iter().position(|kept| *kept == id).map(|place| ClipId(place as u64)));
        let tracks: Vec<Value> = placed
            .tracks()
            .enumerate()
            .map(|(index, track)| write_track(track, index, self.rate))
            .collect();
        let timeline = json!({
            "OTIO_SCHEMA": "Timeline.1",
            "metadata": metadata,
            "name": self.name,
            "global_start_time": time(self.start, self.rate),
            "tracks": {
                "OTIO_SCHEMA": "Stack.1",
                "children": tracks,
                "effects": self.stack.effects,
                "enabled": true,
                "markers": self.stack.markers,
                "metadata": self.stack.metadata,
                "name": "tracks",
                "source_range": null,
            },
        });
        let mut text = serde_json::to_string_pretty(&timeline)
            .expect("a JSON value with text keys always serializes");
        text.push('\n');
        text
    }

    pub fn from_otio(text: &str) -> Result<Self, Error> {
        // Some Windows tools start a UTF-8 file with a byte-order mark, which JSON does not
        // allow; it says nothing, so it goes.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let root: Value =
            serde_json::from_str(text).map_err(|error| Error::new("read project", error))?;
        let root = object(&root, "the project file")?;
        if schema_name(root) != "Timeline" {
            return Err(Error(format!(
                "the file holds a {}, not a timeline",
                schema(root)
            )));
        }
        let mut metadata = child_object(root, "metadata");
        let own = metadata.remove(OWN_METADATA);
        keep_rest(&mut metadata, own.as_ref(), &known().project);
        let stack = match root.get("tracks") {
            Some(stack) => object(stack, "the timeline's tracks")?,
            None => return Err(Error("the timeline has no tracks".to_string())),
        };
        refuse_source_range(stack, "the timeline's stack")?;

        let global_start = read_time(root.get("global_start_time"))?;
        let rate = own
            .as_ref()
            .and_then(read_own_rate)
            .or_else(|| global_start.and_then(|(_, rate)| Rate::from_f64(rate)))
            .or_else(|| first_rate(stack))
            .unwrap_or(FALLBACK_RATE);

        let mut timeline = Timeline {
            name: text_of(root, "name"),
            metadata,
            rate,
            start: global_start.map_or(0, |(value, from)| frames(value, from, rate)),
            tracks: Vec::new(),
            stack: extras(stack),
            next_id: 0,
            light: LIGHT,
            canvas: own.as_ref().and_then(read_canvas),
            rate_chosen: own.as_ref().is_some_and(is_rate_chosen),
            assets: own.as_ref().map(read_assets).unwrap_or_default(),
            folders: Vec::new(),
            newer: own.as_ref().is_some_and(|own| format_in(own) > FORMAT),
        };
        read_folders(&mut timeline, own.as_ref().unwrap_or(&Value::Null));
        for (index, child) in children(stack).enumerate() {
            let child = object(child, "a track")?;
            if schema_name(child) != "Track" {
                return Err(unsupported(schema(child), "in place of a track"));
            }
            let track = read_track(child, index, rate, &mut timeline.next_id)?;
            timeline.tracks.push(Arc::new(track));
        }
        if let Some(light) = own.as_ref().and_then(|own| own.get("light")?.as_f64()) {
            let light = light as f32;
            if light.is_finite() {
                timeline.light = (light + 180.0).rem_euclid(360.0) - 180.0;
            }
        }
        // Shadows following another clip named it by its place among the clips.
        let order: Vec<ClipId> = timeline.tracks().flat_map(|track| track.clips()).map(|(_, clip)| clip.id).collect();
        timeline.retarget_aims(|place| order.get(place.0 as usize).copied());
        Ok(timeline)
    }
}

/// The number a project's own data has it was written as; those before there were numbers are 1.
fn format_in(own: &Value) -> u64 {
    own.get("format").and_then(Value::as_u64).unwrap_or(1)
}

fn format_of(text: &str) -> u64 {
    let root: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or(Value::Null);
    format_in(&root["metadata"][OWN_METADATA])
}

/// Keeps in `metadata`, from which our own data was taken, what of that is not known here.
fn keep_rest(metadata: &mut Object, own: Option<&Value>, known: &Value) {
    let rest = own.map(|own| unknown(own, known)).unwrap_or_default();
    if !rest.is_empty() {
        metadata.insert(OWN_METADATA.to_string(), Value::Object(rest));
    }
}

/// The track at `index` of its stack, for the file. Whether it is magnetic is written down
/// only where it differs from what a file without it means: the main track (the first)
/// magnetic, the others not.
fn write_track(track: &Track, index: usize, rate: Rate) -> Value {
    let children: Vec<Value> = track
        .items()
        .iter()
        .flat_map(|item| match item {
            Item::Clip(clip) => {
                let inside = clip.media.project.as_ref().filter(|_| clip.media.is_inside());
                let written = match inside {
                    Some(nested) => write_inside(clip, &nested.timeline, rate),
                    None => write_clip(clip, rate),
                };
                // A transition stands between the clips it joins.
                let way_in = clip.transition_in.map(|way| write_transition(&way, rate));
                way_in.into_iter().chain([written]).collect::<Vec<_>>()
            }
            Item::Gap(duration) => vec![json!({
                "OTIO_SCHEMA": "Gap.1",
                "effects": [],
                "enabled": true,
                "markers": [],
                "metadata": {},
                "name": "",
                "source_range": range(0, *duration, rate),
            })],
        })
        .collect();
    let mut metadata = track.extras.metadata.clone();
    let mut own = serde_json::Map::new();
    if track.muted {
        own.insert("muted".to_string(), json!(true));
    }
    if track.volume != 1.0 {
        own.insert("volume".to_string(), json!(track.volume));
    }
    if track.hidden {
        own.insert("hidden".to_string(), json!(true));
    }
    if track.magnetic != (index == 0) {
        own.insert("magnetic".to_string(), json!(track.magnetic));
    }
    if let Some(subtitles) = track.subtitles {
        own.insert("subtitles".to_string(), json!(subtitles));
    }
    if let Some(music) = track.music {
        own.insert("music".to_string(), json!(music));
    }
    if let Some(Value::Object(rest)) = metadata.get(OWN_METADATA) {
        put_back(&mut own, rest);
    }
    if !own.is_empty() {
        metadata.insert(OWN_METADATA.to_string(), Value::Object(own));
    }
    json!({
        "OTIO_SCHEMA": "Track.1",
        "children": children,
        "effects": track.extras.effects,
        "enabled": track.enabled,
        "kind": match track.kind {
            TrackKind::Video => "Video",
            TrackKind::Audio => "Audio",
        },
        "markers": track.extras.markers,
        "metadata": metadata,
        "name": track.name,
        "source_range": null,
    })
}

/// The media at hand, for the project's own metadata, each as a clip's media is written. The
/// format has no place for media no clip plays, so other tools pass it by.
fn write_assets(assets: &[Asset]) -> Value {
    assets
        .iter()
        .map(|asset| {
            let mut written = json!({ "media": write_media(&asset.media), "sound": asset.sound });
            if !asset.folder.is_empty() {
                written["folder"] = json!(asset.folder);
            }
            written
        })
        .collect()
}

/// The media at hand from a project's own metadata; what cannot be made out is left out.
fn read_assets(own: &Value) -> Vec<Asset> {
    let assets = own.get("assets").and_then(Value::as_array);
    assets
        .into_iter()
        .flatten()
        .filter_map(|asset| {
            let media = read_media(asset.get("media")?.as_object()?, None, "").ok()?;
            media.target.as_ref()?;
            Some(Asset {
                media: Arc::new(media),
                sound: asset.get("sound").and_then(Value::as_bool).unwrap_or(false),
                folder: tidy_folder(asset.get("folder").and_then(Value::as_str).unwrap_or("")),
            })
        })
        .collect()
}

/// The media panel's folders from a project's own metadata, and any its media says it is in.
fn read_folders(timeline: &mut Timeline, own: &Value) {
    let kept = own.get("folders").and_then(Value::as_array);
    let kept = kept.into_iter().flatten().filter_map(Value::as_str).map(tidy_folder);
    let used: Vec<String> = timeline.assets.iter().map(|asset| asset.folder.clone()).collect();
    for folder in kept.chain(used) {
        timeline.add_folder(&folder);
    }
}

/// A media reference, as a clip has one.
fn write_media(media: &Media) -> Value {
    let mut metadata = media.metadata.clone();
    let mut own = metadata.remove(OWN_METADATA).and_then(|own| own.as_object().cloned()).unwrap_or_default();
    let title_rest = own.remove(TITLE_REST);
    if media.available.is_none() {
        // Without an available range nothing else in the file says how fast the media runs.
        own.insert("rate".to_string(), rate_json(media.rate));
    }
    if !own.is_empty() {
        metadata.insert(OWN_METADATA.to_string(), Value::Object(own));
    }
    let mut reference = json!({
        "OTIO_SCHEMA": "MissingReference.1",
        "available_image_bounds": null,
        "available_range": media
            .available
            .map(|available| range(available.start, available.duration, media.rate)),
        "metadata": metadata,
        "name": media.name,
    });
    if let Some(target) = &media.target {
        reference["OTIO_SCHEMA"] = json!("ExternalReference.1");
        reference["target_url"] = json!(target);
    } else if let Some(title) = &media.title {
        reference["OTIO_SCHEMA"] = json!("GeneratorReference.1");
        reference["generator_kind"] = json!(TITLE_GENERATOR);
        let mut parameters = title.value();
        if let (Value::Object(parameters), Some(Value::Object(rest))) = (&mut parameters, &title_rest) {
            put_back(parameters, rest);
        }
        reference["parameters"] = parameters;
    }
    reference
}

fn write_clip(clip: &Clip, rate: Rate) -> Value {
    let media = &*clip.media;
    let reference = write_media(media);
    // The range is written at the timeline's rate, where its numbers are whole.
    let source_start = media_start(media, rate) + clip.source_start;
    let mut clip_metadata = clip.extras.metadata.clone();
    let mut own = serde_json::Map::new();
    if clip.volume != 1.0 {
        own.insert("volume".to_string(), json!(clip.volume));
    }
    if !clip.volume_keys.is_empty() {
        own.insert("volume_keys".to_string(), clip.volume_keys.value());
    }
    write_sound(clip, |key, value| drop(own.insert(key.to_string(), value)));
    if let Some(way) = &clip.transition_out {
        own.insert("transition_out".to_string(), write_way_out(way));
    }
    if !clip.transparency {
        own.insert("transparency".to_string(), json!(false));
    }
    if !clip.transform.is_identity() {
        own.insert("transform".to_string(), clip.transform.value());
    }
    if !clip.keyframes.is_empty() {
        own.insert("keys".to_string(), clip.keyframes.value());
    }
    if clip.style != Style::NONE {
        own.insert("style".to_string(), clip.style.value());
    }
    if !clip.style_keys.is_empty() {
        own.insert("style_keys".to_string(), clip.style_keys.value());
    }
    if let Some(steady) = &clip.steady {
        own.insert("steady".to_string(), steady.value());
    }
    if !clip.grade_keys.is_empty() {
        own.insert("grade_keys".to_string(), clip.grade_keys.value());
    }
    if !clip.animation.is_none() {
        own.insert("animation".to_string(), clip.animation.value());
    }
    if !clip.animation_keys.is_empty() {
        own.insert("animation_keys".to_string(), clip.animation_keys.value());
    }
    put_back_clip(&mut own, clip_metadata.get(OWN_METADATA));
    clip_metadata.remove(OWN_METADATA);
    if !own.is_empty() {
        clip_metadata.insert(OWN_METADATA.to_string(), Value::Object(own));
    }
    json!({
        "OTIO_SCHEMA": "Clip.2",
        "active_media_reference_key": DEFAULT_MEDIA,
        "effects": effects_with_speed(clip),
        "enabled": clip.enabled,
        "markers": clip.extras.markers,
        "media_references": { DEFAULT_MEDIA: reference },
        "metadata": clip_metadata,
        "name": clip.name,
        "source_range": range(source_start, clip.duration, rate),
    })
}

/// A clip's way in, as OpenTimelineIO has transitions: over the cut, here all of it after the
/// cut, where the clip before carries on beneath the clip coming in.
fn write_transition(transition: &Transition, rate: Rate) -> Value {
    json!({
        "OTIO_SCHEMA": "Transition.1",
        "name": transition.recipe.name(),
        "metadata": { OWN_METADATA: { "recipe": transition.recipe.value(), "overlap": transition.overlap } },
        "transition_type": transition.recipe.otio_type(),
        "in_offset": time(0, rate),
        "out_offset": time(transition.duration, rate),
    })
}

/// A transition from a file: ours by its recipe, or by its kind as older files kept it;
/// others' as a dissolve, as long as both its offsets together.
fn read_transition(transition: &Object, rate: Rate) -> Result<Transition, Error> {
    let own = transition
        .get("metadata")
        .and_then(|metadata| metadata.get(OWN_METADATA));
    let older = || {
        own.and_then(|own| own.get("kind"))
            .and_then(Value::as_str)
            .and_then(Recipe::from_old_key)
    };
    let recipe = own
        .and_then(|own| own.get("recipe"))
        .map(Recipe::from_value)
        .or_else(older)
        .unwrap_or(Recipe::DISSOLVE);
    let offset = |name: &str| -> Result<i64, Error> {
        Ok(read_time(transition.get(name))?
            .map_or(0, |(value, from_rate)| frames(value, from_rate, rate)))
    };
    Ok(Transition {
        recipe,
        duration: offset("in_offset")?.max(0) + offset("out_offset")?.max(0),
        overlap: own.and_then(|own| own.get("overlap")?.as_bool()).unwrap_or(false),
    })
}

/// A clip that plays a project kept inside this one, `inner`: a stack of its tracks in place of
/// the clip. What the stack has no field for (the project's rate, the clip's volume) goes in its
/// metadata.
fn write_inside(clip: &Clip, inner: &Timeline, rate: Rate) -> Value {
    let mut own = json!({ "rate": rate_json(inner.rate), "light": inner.light });
    if inner.rate_chosen {
        own["rate_chosen"] = json!(true);
    }
    if let Some((width, height)) = inner.canvas {
        own["canvas"] = json!([width, height]);
    }
    if !inner.assets.is_empty() {
        own["assets"] = write_assets(&inner.assets);
    }
    if !inner.folders.is_empty() {
        own["folders"] = json!(inner.folders);
    }
    if !inner.stack.markers.is_empty() {
        own["markers"] = json!(inner.stack.markers);
    }
    if clip.volume != 1.0 {
        own["volume"] = json!(clip.volume);
    }
    write_sound(clip, |key, value| own[key] = value);
    if let Some(way) = &clip.transition_out {
        own["transition_out"] = write_way_out(way);
    }
    if !clip.volume_keys.is_empty() {
        own["volume_keys"] = clip.volume_keys.value();
    }
    if !clip.transform.is_identity() {
        own["transform"] = clip.transform.value();
    }
    if !clip.keyframes.is_empty() {
        own["keys"] = clip.keyframes.value();
    }
    if clip.style != Style::NONE {
        own["style"] = clip.style.value();
    }
    if !clip.style_keys.is_empty() {
        own["style_keys"] = clip.style_keys.value();
    }
    if !clip.grade_keys.is_empty() {
        own["grade_keys"] = clip.grade_keys.value();
    }
    if !clip.animation.is_none() {
        own["animation"] = clip.animation.value();
    }
    if !clip.animation_keys.is_empty() {
        own["animation_keys"] = clip.animation_keys.value();
    }
    if inner.name != clip.name {
        own["name"] = json!(inner.name);
    }
    if !inner.metadata.is_empty() {
        own["metadata"] = Value::Object(inner.metadata.clone());
    }
    let mut metadata = clip.extras.metadata.clone();
    if let Value::Object(own) = &mut own {
        put_back_clip(own, metadata.get(OWN_METADATA));
    }
    metadata.insert(OWN_METADATA.to_string(), own);
    let tracks: Vec<Value> = inner
        .tracks()
        .enumerate()
        .map(|(index, track)| write_track(track, index, inner.rate))
        .collect();
    json!({
        "OTIO_SCHEMA": "Stack.1",
        "children": tracks,
        "effects": effects_with_speed(clip),
        "enabled": clip.enabled,
        "markers": clip.extras.markers,
        "metadata": metadata,
        "name": clip.name,
        "source_range": range(clip.source_start, clip.duration, rate),
    })
}

/// The media's first frame as a time at the timeline's rate: its start timecode.
fn media_start(media: &Media, rate: Rate) -> i64 {
    media
        .available
        .map_or(0, |available| media.rate.rescale_nearest(available.start, rate))
}

fn read_track(
    track: &Object,
    index: usize,
    rate: Rate,
    next_id: &mut u64,
) -> Result<Track, Error> {
    refuse_source_range(track, "a track")?;
    let kind = match text_of(track, "kind").as_str() {
        "Video" | "" => TrackKind::Video,
        "Audio" => TrackKind::Audio,
        other => return Err(Error(format!("cannotcut has no {other} tracks yet"))),
    };
    let mut items = Vec::new();
    // A transition read, for the clip after it.
    let mut way_in: Option<Transition> = None;
    for child in children(track) {
        let child = object(child, "an item on a track")?;
        match schema_name(child) {
            "Clip" | "Stack" => {
                let mut clip = if schema_name(child) == "Clip" {
                    read_clip(child, rate, next_id)?
                } else {
                    read_inside(child, rate, next_id)?
                };
                clip.transition_in = way_in
                    .take()
                    .map(|way| Transition {
                        duration: way.duration.min(clip.duration),
                        ..way
                    })
                    .filter(|way| way.duration >= 1);
                items.push(Item::Clip(clip));
            }
            "Transition" => way_in = Some(read_transition(child, rate)?),
            "Gap" => {
                way_in = None;
                let Some((_, duration)) = read_range(child.get("source_range"))? else {
                    return Err(Error("a gap has no length".to_string()));
                };
                items.push(Item::Gap(frames(duration.0, duration.1, rate)));
            }
            _ => return Err(unsupported(schema(child), "on a track")),
        }
    }
    let mut extras = extras(track);
    let own = extras.metadata.remove(OWN_METADATA);
    keep_rest(&mut extras.metadata, own.as_ref(), &known().track);
    let mut track = Track {
        name: text_of(track, "name"),
        kind,
        enabled: flag(track, "enabled"),
        muted: own
            .as_ref()
            .and_then(|own| own.get("muted")?.as_bool())
            .unwrap_or(false),
        volume: own
            .as_ref()
            .and_then(|own| own.get("volume")?.as_f64())
            .map(|volume| volume as f32)
            .filter(|volume| (0.0..=crate::MOST_VOLUME).contains(volume))
            .unwrap_or(1.0),
        hidden: own
            .as_ref()
            .and_then(|own| own.get("hidden")?.as_bool())
            .unwrap_or(false),
        magnetic: own
            .as_ref()
            .and_then(|own| own.get("magnetic")?.as_bool())
            .unwrap_or(index == 0),
        subtitles: own.as_ref().and_then(|own| own.get("subtitles")?.as_bool()),
        music: own.as_ref().and_then(|own| own.get("music")?.as_bool()),
        extras,
        items,
    };
    track.tidy();
    Ok(track)
}

fn read_clip(clip: &Object, rate: Rate, next_id: &mut u64) -> Result<Clip, Error> {
    let name = text_of(clip, "name");
    // Clip.1 has a single media reference; Clip.2 has several by name, one of them in use.
    let reference = clip.get("media_reference").or_else(|| {
        let active = clip.get("active_media_reference_key")?.as_str()?;
        clip.get("media_references")?.get(active)
    });
    let reference = match reference {
        Some(reference) => object(reference, "a media reference")?,
        None => return Err(Error(format!("clip \"{name}\" has no media"))),
    };
    let source = read_range(clip.get("source_range"))?;
    let available = read_range(reference.get("available_range"))?;
    let Some((source_start, source_duration)) = source.or(available) else {
        return Err(Error(format!("clip \"{name}\" has no length")));
    };
    let media = read_media(reference, Some(source_duration.1), &name)?;
    let mut extras = extras(clip);
    let speed = take_speed(&mut extras.effects);
    let (grade, grade_rest) = take_grade(&mut extras.effects);
    let own = extras.metadata.remove(OWN_METADATA);
    keep_rest(&mut extras.metadata, own.as_ref(), &known().clip);
    keep_grade_rest(&mut extras.metadata, grade_rest);
    let grade_keys = own
        .as_ref()
        .and_then(|own| own.get("grade_keys"))
        .map(Keyframes::from_value)
        .unwrap_or_default();
    let volume_keys = own
        .as_ref()
        .and_then(|own| own.get("volume_keys"))
        .map(Keyframes::from_value)
        .unwrap_or_default();
    let volume = own
        .as_ref()
        .and_then(|own| own.get("volume")?.as_f64())
        .filter(|volume| volume.is_finite() && *volume >= 0.0)
        .map_or(1.0, |volume| volume as f32);
    let (transform, keyframes) = own
        .as_ref()
        .map_or((Transform::IDENTITY, Keyframes::default()), placement);
    let (style, style_keys) = own.as_ref().map_or_else(|| (Style::NONE, Keyframes::default()), styling);
    let (animation, animation_keys) =
        own.as_ref().map_or_else(|| (TextAnimation::NONE, Keyframes::default()), animating);
    let transparency = own
        .as_ref()
        .and_then(|own| own.get("transparency")?.as_bool())
        .unwrap_or(true);
    Ok(Clip {
        id: new_id(next_id),
        name,
        source_start: frames(source_start.0, source_start.1, rate) - media_start(&media, rate),
        duration: frames(source_duration.0, source_duration.1, rate),
        media: Arc::new(media),
        enabled: flag(clip, "enabled"),
        volume,
        volume_keys,
        transform,
        keyframes,
        transition_in: None,
        transition_out: own.as_ref().and_then(read_way_out),
        speed,
        grade,
        grade_keys,
        style,
        style_keys,
        animation,
        animation_keys,
        transparency,
        vocals: own.as_ref().map(read_vocals).unwrap_or_default(),
        pitch: own.as_ref().map_or(0.0, read_pitch),
        fade_in: own.as_ref().map_or(0, |own| read_fade(own, "fade_in")),
        fade_out: own.as_ref().map_or(0, |own| read_fade(own, "fade_out")),
        limit: own.as_ref().is_some_and(|own| own.get("limit") == Some(&Value::Bool(true))),
        soften: own.as_ref().map(read_soften).unwrap_or_default(),
        attached: own.as_ref().is_some_and(|own| own.get("attached") == Some(&Value::Bool(true))),
        dips: own.as_ref().and_then(read_dips),
        steady: own.as_ref().and_then(|own| Steady::from_value(own.get("steady")?)),
        extras,
    })
}

/// The media a media reference is; of the clip `name`, for what is said when it cannot be read.
/// Without a rate of its own it runs at `rate`.
fn read_media(reference: &Object, rate: Option<f64>, name: &str) -> Result<Media, Error> {
    let mut title = None;
    let target = match schema_name(reference) {
        "ExternalReference" => Some(text_of(reference, "target_url")),
        "MissingReference" => None,
        "GeneratorReference" if text_of(reference, "generator_kind") == TITLE_GENERATOR => {
            title = Some(Title::from_value(
                reference.get("parameters").unwrap_or(&Value::Null),
            ));
            None
        }
        _ => return Err(unsupported(schema(reference), "as a clip's media")),
    };
    let available = read_range(reference.get("available_range"))?;
    let mut media_metadata = child_object(reference, "metadata");
    let own = media_metadata.remove(OWN_METADATA);
    keep_rest(&mut media_metadata, own.as_ref(), &known().media);
    let title_rest = title.as_ref().and(reference.get("parameters")).map(|read| unknown(read, &known().title));
    if let Some(rest) = title_rest.filter(|rest| !rest.is_empty()) {
        keep_in_own(&mut media_metadata, TITLE_REST, rest);
    }
    let media_rate = own
        .as_ref()
        .and_then(read_own_rate)
        .or_else(|| available.and_then(|(_, duration)| Rate::from_f64(duration.1)))
        .or_else(|| Rate::from_f64(rate?))
        .ok_or_else(|| Error(format!("clip \"{name}\" has no usable frame rate")))?;
    let mut media = Media {
        target,
        rate: media_rate,
        available: available.map(|(start, duration)| FrameRange {
            start: frames(start.0, start.1, media_rate),
            duration: frames(duration.0, duration.1, media_rate),
        }),
        name: text_of(reference, "name"),
        metadata: media_metadata,
        // Loaded by `Timeline::load`, which knows where the file is.
        project: None,
        title,
    };
    // Photos were once kept as films a frame or two long.
    if media.is_photo() && media.available.is_some_and(|available| available.start == 0) {
        media.available = None;
    }
    Ok(media)
}

/// Among what is kept of a text clip's media: what is not known of how its words look.
const TITLE_REST: &str = "title_rest";

fn keep_in_own(metadata: &mut Object, key: &str, rest: Object) {
    let own = metadata.entry(OWN_METADATA).or_insert_with(|| json!({}));
    own[key] = Value::Object(rest);
}

fn keep_grade_rest(metadata: &mut Object, rest: Object) {
    if !rest.is_empty() {
        keep_in_own(metadata, rest::GRADE, rest);
    }
}

/// A clip's transform and keyframes, from its own metadata. Keyframes as files kept them
/// before each number of a transform had its own are made over into the new kind.
fn placement(own: &Value) -> (Transform, Keyframes) {
    let transform = own
        .get("transform")
        .map_or(Transform::IDENTITY, Transform::from_value);
    match (own.get("keys"), own.get("keyframes")) {
        (Some(keys), _) => (transform, Keyframes::from_value(keys)),
        (None, Some(whole)) => Keyframes::from_whole(whole, transform),
        (None, None) => (transform, Keyframes::default()),
    }
}

/// A text clip's animators and their keyframes, from its own metadata.
fn animating(own: &Value) -> (TextAnimation, Keyframes<TextProperty>) {
    let animation = own.get("animation").map_or(TextAnimation::NONE, TextAnimation::from_value);
    let keys = own.get("animation_keys").map(Keyframes::from_value).unwrap_or_default();
    (animation, keys)
}

/// A clip's shadows and lines and their keyframes, from its own metadata.
fn styling(own: &Value) -> (Style, Keyframes<StyleProperty>) {
    let style = own.get("style").map_or(Style::NONE, Style::from_value);
    let keys = own.get("style_keys").map(Keyframes::from_value).unwrap_or_default();
    (style, keys)
}

impl Timeline {
    /// Points every shadow that follows another clip where `retarget` says that clip is now;
    /// one it has no answer for follows the light instead.
    fn retarget_aims(&mut self, retarget: impl Fn(ClipId) -> Option<ClipId>) {
        for track in &mut self.tracks {
            let aimed = track.clips().any(|(_, clip)| {
                [clip.style.shadow.aim, clip.style.inner_shadow.aim]
                    .iter()
                    .any(|aim| matches!(aim, Aim::Clip(_)))
            });
            if !aimed {
                continue;
            }
            for item in &mut Arc::make_mut(track).items {
                if let Item::Clip(clip) = item {
                    for shadow in [&mut clip.style.shadow, &mut clip.style.inner_shadow] {
                        if let Aim::Clip(target) = shadow.aim {
                            shadow.aim = retarget(target).map_or(Aim::Light, Aim::Clip);
                        }
                    }
                }
            }
        }
    }
}

/// A stack of tracks on a track: a clip playing the project it makes up, kept inside this one.
fn read_inside(stack: &Object, rate: Rate, next_id: &mut u64) -> Result<Clip, Error> {
    let name = text_of(stack, "name");
    let mut extras = extras(stack);
    let speed = take_speed(&mut extras.effects);
    let (grade, grade_rest) = take_grade(&mut extras.effects);
    let own = extras.metadata.remove(OWN_METADATA).unwrap_or(Value::Null);
    keep_rest(&mut extras.metadata, Some(&own), &known().inside);
    keep_grade_rest(&mut extras.metadata, grade_rest);
    let inner_rate = read_own_rate(&own)
        .or_else(|| first_rate(stack))
        .unwrap_or(rate);
    let mut inner = Timeline {
        name: own
            .get("name")
            .and_then(Value::as_str)
            .map_or_else(|| name.clone(), str::to_string),
        metadata: own
            .get("metadata")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        rate: inner_rate,
        start: 0,
        light: own
            .get("light")
            .and_then(Value::as_f64)
            .map(|light| light as f32)
            .filter(|light| light.is_finite())
            .unwrap_or(LIGHT),
        canvas: read_canvas(&own),
        rate_chosen: is_rate_chosen(&own),
        assets: read_assets(&own),
        folders: Vec::new(),
        tracks: Vec::new(),
        stack: Extras {
            markers: own.get("markers").and_then(Value::as_array).cloned().unwrap_or_default(),
            ..Extras::default()
        },
        next_id: 0,
        newer: false,
    };
    read_folders(&mut inner, &own);
    for (index, child) in children(stack).enumerate() {
        let child = object(child, "a track")?;
        if schema_name(child) != "Track" {
            return Err(unsupported(schema(child), "in place of a track"));
        }
        let track = read_track(child, index, inner_rate, &mut inner.next_id)?;
        inner.tracks.push(Arc::new(track));
    }
    let media = Media::inside(inner);
    let length = media
        .available
        .map_or(0, |available| inner_rate.rescale(available.duration, rate));
    let (source_start, duration) = match read_range(stack.get("source_range"))? {
        Some((start, duration)) => (
            frames(start.0, start.1, rate),
            frames(duration.0, duration.1, rate),
        ),
        None => (0, length),
    };
    if duration <= 0 {
        return Err(Error(format!("compound clip \"{name}\" has no length")));
    }
    let volume_keys = own.get("volume_keys").map(Keyframes::from_value).unwrap_or_default();
    let volume = own
        .get("volume")
        .and_then(Value::as_f64)
        .filter(|volume| volume.is_finite() && *volume >= 0.0)
        .map_or(1.0, |volume| volume as f32);
    let (transform, keyframes) = placement(&own);
    let (style, style_keys) = styling(&own);
    let grade_keys = own.get("grade_keys").map(Keyframes::from_value).unwrap_or_default();
    let (animation, animation_keys) = animating(&own);
    Ok(Clip {
        id: new_id(next_id),
        name,
        media: Arc::new(media),
        source_start,
        duration,
        enabled: flag(stack, "enabled"),
        volume,
        volume_keys,
        transform,
        keyframes,
        transition_in: None,
        transition_out: read_way_out(&own),
        speed,
        grade,
        grade_keys,
        style,
        style_keys,
        animation,
        animation_keys,
        transparency: true,
        vocals: read_vocals(&own),
        pitch: read_pitch(&own),
        fade_in: read_fade(&own, "fade_in"),
        fade_out: read_fade(&own, "fade_out"),
        limit: own.get("limit") == Some(&Value::Bool(true)),
        soften: read_soften(&own),
        attached: own.get("attached") == Some(&Value::Bool(true)),
        dips: read_dips(&own),
        steady: None,
        extras,
    })
}

fn rate_json(rate: Rate) -> Value {
    json!({ "num": rate.num, "den": rate.den })
}

fn read_own_rate(own: &Value) -> Option<Rate> {
    let rate = own.get("rate")?;
    let part = |name: &str| {
        u32::try_from(rate.get(name)?.as_u64()?)
            .ok()
            .filter(|part| *part > 0)
    };
    Some(Rate::new(part("num")?, part("den")?))
}

/// A clip's way out. It stays in the clip's own data, as a transition on the track is the way in
/// of the clip after it, for other programs and for a cannotcut from before there were ways out.
fn write_way_out(way: &Transition) -> Value {
    json!({ "recipe": way.recipe.value(), "duration": way.duration })
}

fn read_way_out(own: &Value) -> Option<Transition> {
    let way = own.get("transition_out")?;
    let duration = way.get("duration")?.as_i64().filter(|frames| (1..=MAX_FRAMES).contains(frames))?;
    Some(Transition { recipe: Recipe::from_value(way.get("recipe")?), duration, overlap: false })
}

/// What is done to a clip's sound besides its volume, a key at a time to `put`.
fn write_sound(clip: &Clip, mut put: impl FnMut(&str, Value)) {
    if clip.vocals != Vocals::Keep {
        put("vocals", json!(clip.vocals.key()));
    }
    if clip.pitch != 0.0 {
        put("pitch", json!(clip.pitch));
    }
    if clip.fade_in != 0 {
        put("fade_in", json!(clip.fade_in));
    }
    if clip.fade_out != 0 {
        put("fade_out", json!(clip.fade_out));
    }
    if clip.limit {
        put("limit", json!(true));
    }
    if clip.attached {
        put("attached", json!(true));
    }
    if (clip.soften.s, clip.soften.p) != (0.0, 0.0) {
        put("soften", json!({ "s": clip.soften.s, "p": clip.soften.p }));
    }
    if let Some(dips) = &clip.dips {
        let made: Vec<Value> = dips.made.iter().map(|key| json!([key.at, key.value])).collect();
        put("dips", json!({
            "voice": dips.voice, "under": dips.under, "between": dips.between,
            "pause": dips.pause, "change": dips.change, "made": made,
        }));
    }
}

fn read_pitch(own: &Value) -> f32 {
    let pitch = own.get("pitch").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    if pitch.is_finite() { pitch.clamp(*PITCHES.start(), *PITCHES.end()) } else { 0.0 }
}

fn read_dips(own: &Value) -> Option<Dips> {
    let dips = own.get("dips")?;
    let number = |key: &str| dips.get(key).and_then(Value::as_f64).filter(|number| (0.0..1000.0).contains(number));
    let made = dips.get("made").and_then(Value::as_array).into_iter().flatten().filter_map(|key| {
        Some(Key { at: key.get(0)?.as_i64()?, value: key.get(1)?.as_f64()? as f32 })
    });
    Some(Dips {
        voice: dips.get("voice")?.as_u64()? as usize,
        under: number("under")? as f32,
        between: number("between")? as f32,
        pause: number("pause")?,
        change: number("change")?,
        made: made.collect(),
    })
}

fn read_fade(own: &Value, key: &str) -> i64 {
    own.get(key).and_then(Value::as_i64).unwrap_or(0).clamp(0, MAX_FRAMES)
}

/// What is heard of a clip's sound, from its own metadata.
fn read_soften(own: &Value) -> Soften {
    let much = |key: &str| own.get("soften").and_then(|soften| soften.get(key)?.as_f64()).map_or(0.0, |much| much as f32);
    let soften = Soften { s: much("s"), p: much("p"), taken: false };
    if soften.is_valid() { soften } else { Soften::default() }
}

fn read_vocals(own: &Value) -> Vocals {
    own.get("vocals").and_then(Value::as_str).and_then(Vocals::from_key).unwrap_or_default()
}

fn is_rate_chosen(own: &Value) -> bool {
    own.get("rate_chosen") == Some(&Value::Bool(true))
}

/// The canvas kept in a project's own part; one no film can have is ignored.
fn read_canvas(own: &Value) -> Option<(u32, u32)> {
    let side = |at: usize| {
        u32::try_from(own.get("canvas")?.get(at)?.as_u64()?)
            .ok()
            .filter(|side| CANVAS_SIDES.contains(side))
            .map(|side| side & !1)
    };
    Some((side(0)?, side(1)?))
}

fn time(value: i64, rate: Rate) -> Value {
    json!({
        "OTIO_SCHEMA": "RationalTime.1",
        "rate": rate.as_f64(),
        "value": value as f64,
    })
}

fn range(start: i64, duration: i64, rate: Rate) -> Value {
    json!({
        "OTIO_SCHEMA": "TimeRange.1",
        "duration": time(duration, rate),
        "start_time": time(start, rate),
    })
}

/// A time as the file has it: a count and the rate it is counted at. None for null.
fn read_time(time: Option<&Value>) -> Result<Option<(f64, f64)>, Error> {
    let Some(time) = time.filter(|time| !time.is_null()) else {
        return Ok(None);
    };
    let part = |name: &str| time.get(name).and_then(Value::as_f64);
    match (part("value"), part("rate")) {
        (Some(value), Some(rate)) if value.is_finite() && rate.is_finite() && rate > 0.0 => {
            Ok(Some((value, rate)))
        }
        _ => Err(Error(format!("{time} is not a time"))),
    }
}

/// A range's start and duration. None for null.
fn read_range(range: Option<&Value>) -> Result<Option<((f64, f64), (f64, f64))>, Error> {
    let Some(range) = range.filter(|range| !range.is_null()) else {
        return Ok(None);
    };
    match (
        read_time(range.get("start_time"))?,
        read_time(range.get("duration"))?,
    ) {
        (Some(start), Some(duration)) => Ok(Some((start, duration))),
        _ => Err(Error(format!("{range} is not a time range"))),
    }
}

/// A time from the file as a whole number of frames at `rate`.
fn frames(value: f64, from_rate: f64, rate: Rate) -> i64 {
    (value / from_rate * rate.as_f64()).round() as i64
}

/// The rate of the first clip or gap in the stack, for files that state no rate of their own.
fn first_rate(stack: &Object) -> Option<Rate> {
    children(stack)
        .flat_map(|track| track.as_object().into_iter().flat_map(children))
        .find_map(|item| read_range(item.get("source_range")).ok()?)
        .and_then(|(_, duration)| Rate::from_f64(duration.1))
}

fn object<'a>(value: &'a Value, what: &str) -> Result<&'a Object, Error> {
    value
        .as_object()
        .ok_or_else(|| Error(format!("{what} is not an object")))
}

/// The object's type with its version, such as `Clip.2`.
fn schema(object: &Object) -> &str {
    object
        .get("OTIO_SCHEMA")
        .and_then(Value::as_str)
        .unwrap_or("thing without a type")
}

fn schema_name(object: &Object) -> &str {
    let schema = schema(object);
    schema.split_once('.').map_or(schema, |(name, _)| name)
}

fn children(object: &Object) -> impl Iterator<Item = &Value> {
    object
        .get("children")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn text_of(object: &Object, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A true-or-false field that counts as true when the file leaves it out.
fn flag(object: &Object, key: &str) -> bool {
    object.get(key).and_then(Value::as_bool).unwrap_or(true)
}

fn child_object(object: &Object, key: &str) -> Object {
    object
        .get(key)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

/// A clip's speed, from the effect OpenTimelineIO gives it, taken out of its effects; 1 when it
/// has none. A frozen frame (no speed) is left in and the clip plays as recorded.
fn take_speed(effects: &mut Vec<Value>) -> f64 {
    let speed_of = |effect: &Value| {
        let effect = effect.as_object()?;
        (schema_name(effect) == "LinearTimeWarp")
            .then(|| effect.get("time_scalar")?.as_f64())
            .flatten()
            .filter(|scalar| scalar.is_finite() && *scalar > 0.0)
    };
    match effects.iter().position(|effect| speed_of(effect).is_some()) {
        Some(index) => {
            let speed = speed_of(&effects.remove(index)).unwrap_or(1.0);
            speed.clamp(*SPEEDS.start(), *SPEEDS.end())
        }
        None => 1.0,
    }
}

/// The name cannotcut's own colour and filters go by among a clip's effects.
const GRADE_EFFECT: &str = "cannotcut.grade";

/// A clip's colour and filters, from cannotcut's own effect, taken out of its effects; neutral
/// when it has none, or one that does not make sense. With it, what of the effect is not known.
fn take_grade(effects: &mut Vec<Value>) -> (Grade, Object) {
    let is_grade = |effect: &Value| {
        effect.get("effect_name").and_then(Value::as_str) == Some(GRADE_EFFECT)
    };
    let Some(index) = effects.iter().position(is_grade) else {
        return (Grade::NEUTRAL, Object::new());
    };
    let effect = effects.remove(index);
    match effect.get("metadata") {
        Some(kept) => (Grade::from_value(kept), unknown(kept, &known().grade)),
        None => (Grade::NEUTRAL, Object::new()),
    }
}

/// A clip's effects as written: those read with it, its colour and filters when it has any,
/// and its speed when it has one.
fn effects_with_speed(clip: &Clip) -> Vec<Value> {
    let mut effects = clip.extras.effects.clone();
    let rest = clip.extras.metadata.get(OWN_METADATA).and_then(|own| own.get(rest::GRADE)?.as_object());
    if !clip.grade.is_neutral() || rest.is_some() {
        let mut grade = clip.grade.value();
        if let (Value::Object(grade), Some(rest)) = (&mut grade, rest) {
            put_back(grade, rest);
        }
        effects.push(json!({
            "OTIO_SCHEMA": "Effect.1",
            "name": "",
            "effect_name": GRADE_EFFECT,
            "metadata": grade,
        }));
    }
    if clip.speed != 1.0 {
        effects.push(json!({
            "OTIO_SCHEMA": "LinearTimeWarp.1",
            "name": "",
            "effect_name": "LinearTimeWarp",
            "metadata": {},
            "time_scalar": clip.speed,
        }));
    }
    effects
}

fn extras(object: &Object) -> Extras {
    let list = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    Extras {
        metadata: child_object(object, "metadata"),
        effects: list("effects"),
        markers: list("markers"),
    }
}

fn refuse_source_range(object: &Object, what: &str) -> Result<(), Error> {
    match object.get("source_range") {
        Some(range) if !range.is_null() => Err(Error(format!(
            "{what} is trimmed as a whole, which cannotcut cannot open yet"
        ))),
        _ => Ok(()),
    }
}

fn unsupported(schema: &str, place: &str) -> Error {
    Error(format!(
        "the project has a {schema} {place}, which cannotcut cannot open yet"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Edit, NewClip, Placement};

    /// What OpenTimelineIO itself writes for a 23.976 timeline: a clip from timecoded media, a
    /// gap, and a clip in the older single-reference form whose media is missing.
    const FOREIGN: &str = r#"{
        "OTIO_SCHEMA": "Timeline.1",
        "metadata": { "note": "from elsewhere" },
        "name": "Rough cut",
        "global_start_time": { "OTIO_SCHEMA": "RationalTime.1", "rate": 23.976023976023978, "value": 86400.0 },
        "tracks": {
            "OTIO_SCHEMA": "Stack.1",
            "metadata": {}, "name": "tracks", "source_range": null,
            "effects": [], "markers": [], "enabled": true,
            "children": [
                {
                    "OTIO_SCHEMA": "Track.1",
                    "metadata": { "locked": true }, "name": "V1", "source_range": null,
                    "effects": [], "markers": [], "enabled": true, "kind": "Video",
                    "children": [
                        {
                            "OTIO_SCHEMA": "Clip.2",
                            "metadata": {}, "name": "interview",
                            "source_range": {
                                "OTIO_SCHEMA": "TimeRange.1",
                                "duration": { "OTIO_SCHEMA": "RationalTime.1", "rate": 23.976023976023978, "value": 48.0 },
                                "start_time": { "OTIO_SCHEMA": "RationalTime.1", "rate": 23.976023976023978, "value": 86424.0 }
                            },
                            "effects": [],
                            "markers": [ { "OTIO_SCHEMA": "Marker.2", "name": "good take" } ],
                            "enabled": true,
                            "media_references": {
                                "DEFAULT_MEDIA": {
                                    "OTIO_SCHEMA": "ExternalReference.1",
                                    "metadata": {}, "name": "",
                                    "available_range": {
                                        "OTIO_SCHEMA": "TimeRange.1",
                                        "duration": { "OTIO_SCHEMA": "RationalTime.1", "rate": 23.976023976023978, "value": 1000.0 },
                                        "start_time": { "OTIO_SCHEMA": "RationalTime.1", "rate": 23.976023976023978, "value": 86400.0 }
                                    },
                                    "available_image_bounds": null,
                                    "target_url": "file:///media/interview.mov"
                                }
                            },
                            "active_media_reference_key": "DEFAULT_MEDIA"
                        },
                        {
                            "OTIO_SCHEMA": "Gap.1",
                            "metadata": {}, "name": "",
                            "source_range": {
                                "OTIO_SCHEMA": "TimeRange.1",
                                "duration": { "OTIO_SCHEMA": "RationalTime.1", "rate": 23.976023976023978, "value": 12.0 },
                                "start_time": { "OTIO_SCHEMA": "RationalTime.1", "rate": 23.976023976023978, "value": 0.0 }
                            },
                            "effects": [], "markers": [], "enabled": true
                        },
                        {
                            "OTIO_SCHEMA": "Clip.1",
                            "metadata": {}, "name": "lost",
                            "source_range": {
                                "OTIO_SCHEMA": "TimeRange.1",
                                "duration": { "OTIO_SCHEMA": "RationalTime.1", "rate": 47.952047952047955, "value": 20.0 },
                                "start_time": { "OTIO_SCHEMA": "RationalTime.1", "rate": 47.952047952047955, "value": 10.0 }
                            },
                            "effects": [], "markers": [], "enabled": false,
                            "media_reference": {
                                "OTIO_SCHEMA": "MissingReference.1",
                                "metadata": {}, "name": "", "available_range": null, "available_image_bounds": null
                            }
                        }
                    ]
                }
            ]
        }
    }"#;

    /// Puts `mark` in every object that is cannotcut's own, at every level.
    fn mark(value: &mut Value, own: bool) {
        match value {
            Value::Object(fields) => {
                for (key, value) in fields.iter_mut() {
                    // Not into what keyframes and folders are listed in, nor other tools' data.
                    let plain = ["rate", "aim", "metadata"].contains(&key.as_str());
                    let inner = key == OWN_METADATA || key == "parameters" || (own && !plain);
                    mark(value, inner);
                }
                let grade = fields.get("effect_name").and_then(Value::as_str) == Some(GRADE_EFFECT);
                if grade {
                    mark(&mut fields["metadata"], true);
                }
                if own {
                    fields.insert("of_tomorrow".to_string(), json!({ "deep": [1, 2, 3] }));
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| mark(item, false)),
            _ => {}
        }
    }

    #[test]
    fn what_a_newer_cannotcut_wrote_is_kept_at_every_level() {
        use crate::{Edit, NewClip, Placement};
        let rate = Rate::new(30, 1);
        let mut timeline = Timeline::new("test", rate);
        let title = Title::shape(crate::Plate { width: 0.5, height: 0.2, round: [0.1; 4], hides: None });
        let mut made = Vec::new();
        for (at, clip) in [
            NewClip::title(title, 30, rate),
            NewClip::title(Title::new("words"), 30, rate),
            NewClip::whole("a", Arc::new(Media::from_path(Path::new("/a.mp4"), rate, 60)), rate).unwrap(),
        ]
        .into_iter()
        .enumerate()
        {
            let place = Edit::Place { track: 0, at: at as i64 * 30, clip, mode: Placement::Insert };
            made.push(timeline.apply(&place).unwrap().unwrap());
        }
        for &clip in &made {
            let mut style = Style::NONE;
            style.shadow.on = true;
            let mut animation = TextAnimation::NONE;
            animation.set(crate::Slot::ALL[0], Some(crate::Animator::STILL));
            let transform = Transform { x: 0.25, ..Transform::IDENTITY };
            let grade = Grade { brightness: 0.5, ..Grade::NEUTRAL };
            for edit in [
                Edit::SetVolume { clip, volume: 0.5 },
                Edit::SetTransform { clip, transform },
                Edit::SetGrade { clip, grade },
                Edit::SetStyle { clip, style, keyframes: Keyframes::default() },
                Edit::SetAnimation { clip, animation, keyframes: Keyframes::default() },
            ] {
                timeline.apply(&edit).unwrap();
            }
        }
        // One of them in a compound clip.
        let media = Arc::new(Media::inside(timeline.compound(&made[2..], "inside").unwrap()));
        timeline.apply(&Edit::Compound { clips: made[2..].to_vec(), media }).unwrap();
        timeline.apply(&Edit::SetMuted { track: 0, muted: true }).unwrap();

        let mut file: Value = serde_json::from_str(&timeline.to_otio()).unwrap();
        mark(&mut file, false);
        let text = file.to_string();
        assert!(text.matches("of_tomorrow").count() > 20, "{text}");
        let read = Timeline::from_otio(&text).unwrap();
        let again: Value = serde_json::from_str(&read.to_otio()).unwrap();
        assert_eq!(again, file);
        assert!(read.same_as(&Timeline::from_otio(&read.to_otio()).unwrap()));

        // An edit changes what it changes and leaves the rest; an animator taken off stays off.
        let mut read = read;
        let clip = read.tracks().next().unwrap().clips().next().unwrap().1.id;
        read.apply(&Edit::SetTransform { clip, transform: Transform::IDENTITY }).unwrap();
        read.apply(&Edit::SetAnimation { clip, animation: TextAnimation::NONE, keyframes: Keyframes::default() }).unwrap();
        let own = serde_json::from_str::<Value>(&read.to_otio()).unwrap()["tracks"]["children"][0]["children"][0]
            ["metadata"][OWN_METADATA]
            .clone();
        assert_eq!(own["transform"], json!({ "of_tomorrow": { "deep": [1, 2, 3] } }));
        let again = Timeline::from_otio(&read.to_otio()).unwrap();
        let clip = again.tracks().next().unwrap().clips().next().unwrap().1;
        assert_eq!((clip.transform, clip.animation.is_none()), (Transform::IDENTITY, true));
    }

    #[test]
    fn a_newer_projects_file_is_not_written_over() {
        let folder = std::env::temp_dir().join(format!("cannotcut-newer-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (path, other) = (folder.join("a.otio"), folder.join("b.otio"));
        let mut file: Value = serde_json::from_str(&Timeline::new("test", Rate::new(30, 1)).to_otio()).unwrap();
        file["metadata"][OWN_METADATA]["format"] = json!(FORMAT + 1);
        let text = file.to_string();
        fs::write(&path, &text).unwrap();
        let read = Timeline::from_otio(&text).unwrap();
        assert!(read.save(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        // Elsewhere it can be saved, and goes on there.
        read.save(&other).unwrap();
        read.save(&other).unwrap();
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_file_from_another_tool_is_understood() {
        let timeline = Timeline::from_otio(FOREIGN).unwrap();
        let film = Rate::new(24000, 1001);
        assert_eq!(timeline.name, "Rough cut");
        assert_eq!(timeline.rate(), film);
        assert_eq!(timeline.start, 86400);
        assert_eq!(timeline.duration(), 48 + 12 + 10);

        let track = timeline.track(0).unwrap();
        assert_eq!(track.name, "V1");
        assert_eq!(track.extras.metadata["locked"], json!(true));
        let [Item::Clip(interview), Item::Gap(12), Item::Clip(lost)] = track.items() else {
            panic!("unexpected items: {:?}", track.items());
        };

        // The source range counts in the media's timecode; the clip counts from its first frame.
        assert_eq!((interview.source_start, interview.duration), (24, 48));
        assert_eq!(interview.media.rate, film);
        assert_eq!(
            interview.media.available,
            Some(FrameRange {
                start: 86400,
                duration: 1000
            })
        );
        assert_eq!(interview.media.path(), Some("/media/interview.mov".into()));
        assert_eq!(interview.media_frame(3, film), 27);
        assert_eq!(interview.extras.markers.len(), 1);

        // A range at twice the timeline's rate is half as many timeline frames.
        assert_eq!((lost.source_start, lost.duration), (5, 10));
        assert_eq!(lost.media.target, None);
        assert_eq!(lost.media.rate, Rate::new(48000, 1001));
        assert!(!lost.enabled);
        assert_eq!(lost.media_frame(0, film), 10);
    }

    #[test]
    fn saving_and_loading_gives_the_same_timeline() {
        let foreign = Timeline::from_otio(FOREIGN).unwrap();
        assert_eq!(Timeline::from_otio(&foreign.to_otio()).unwrap(), foreign);
        // As Windows PowerShell writes it: with a byte-order mark first.
        let marked = format!("\u{feff}{FOREIGN}");
        assert_eq!(Timeline::from_otio(&marked).unwrap(), foreign);

        let rate = Rate::new(30000, 1001);
        let sixty = Arc::new(Media::from_path(
            Path::new(r"C:\clips\screen recording.mp4"),
            Rate::new(60, 1),
            53451,
        ));
        let mut timeline = Timeline::new("My project", rate);
        let edits = [
            Edit::AddTrack {
                index: 1,
                kind: TrackKind::Audio,
                name: "Music".to_string(),
            },
            Edit::Place {
                track: 0,
                at: 0,
                clip: NewClip::whole("screen", sixty.clone(), rate).unwrap(),
                mode: Placement::Insert,
            },
            Edit::Split { track: 0, at: 500 },
            Edit::Place {
                track: 1,
                at: 90,
                clip: NewClip {
                    name: "late".to_string(),
                    media: sixty,
                    source_start: 7,
                    duration: 33,
                },
                mode: Placement::Overwrite,
            },
        ];
        for edit in &edits {
            timeline.apply(edit).unwrap();
        }
        let (_, late) = timeline.track(1).unwrap().clips().next().unwrap();
        let late = late.id;
        timeline
            .apply(&Edit::SetVolume {
                clip: late,
                volume: 0.35,
            })
            .unwrap();
        timeline
            .apply(&Edit::SetMuted {
                track: 1,
                muted: true,
            })
            .unwrap();
        let text = timeline.to_otio();
        assert_eq!(Timeline::from_otio(&text).unwrap(), timeline);
        // Other tools read whole numbers at the timeline's rate.
        assert!(text.contains("\"rate\": 29.97002997002997"), "{text}");
    }

    #[test]
    fn a_keyed_volume_and_the_canvas_survive_a_project_file() {
        let mut timeline = Timeline::new("film", Rate::new(25, 1));
        assert!(!timeline.to_otio().contains("canvas"));
        let media = Arc::new(Media::from_path(Path::new("/clips/a.mp4"), Rate::new(25, 1), 100));
        let clip = NewClip { name: "a".to_string(), media, source_start: 0, duration: 100 };
        let place = Edit::Place { track: 0, at: 0, clip, mode: Placement::Insert };
        let clip = timeline.apply(&place).unwrap().unwrap();
        let mut keyframes = Keyframes::default();
        keyframes.put(crate::VolumeProperty, 10, 0.25);
        keyframes.put(crate::VolumeProperty, 50, 4.0);
        timeline.apply(&Edit::SetVolumeKeys { clip, keyframes }).unwrap();
        timeline.apply(&Edit::SetCanvas { size: Some((1081, 1920)) }).unwrap();
        assert_eq!(timeline.canvas(), Some((1080, 1920)));
        let back = Timeline::from_otio(&timeline.to_otio()).unwrap();
        assert_eq!(back, timeline);
        let (_, clip, _) = back.clip(clip).unwrap();
        assert_eq!([0, 30, 99].map(|offset| clip.volume_at(offset)), [0.25, 2.125, 4.0]);
        for size in [(0, 1080), (1920, 100_000)] {
            assert!(timeline.apply(&Edit::SetCanvas { size: Some(size) }).is_err());
        }
        timeline.apply(&Edit::SetCanvas { size: None }).unwrap();
        assert_eq!(timeline.canvas(), None);
    }

    #[test]
    fn which_tracks_are_magnetic_is_kept() {
        // A file that does not say: the main track is, the others are not.
        let foreign = Timeline::from_otio(FOREIGN).unwrap();
        let magnetic: Vec<bool> = foreign.tracks().map(|track| track.magnetic).collect();
        assert!(magnetic[0] && magnetic[1..].iter().all(|magnetic| !magnetic));

        let mut timeline = Timeline::new("magnets", Rate::new(30, 1));
        let overlay = Edit::AddTrack {
            index: 1,
            kind: TrackKind::Video,
            name: "Overlay".to_string(),
        };
        timeline.apply(&overlay).unwrap();
        let text = timeline.to_otio();
        // As files without it would be read: nothing written.
        assert!(!text.contains("magnetic"), "{text}");
        for (track, magnetic) in [(0, false), (1, true)] {
            timeline.apply(&Edit::SetMagnetic { track, magnetic }).unwrap();
        }
        let back = Timeline::from_otio(&timeline.to_otio()).unwrap();
        assert_eq!(back, timeline);
        assert!(!back.track(0).unwrap().magnetic && back.track(1).unwrap().magnetic);
    }

    #[test]
    fn speed_changes_length_media_and_sound_and_is_kept() {
        let rate = Rate::new(30, 1);
        let mut timeline = Timeline::new("speed", rate);
        let media = Arc::new(Media::from_path(Path::new("a.mp4"), rate, 300));
        let clip = |source_start, duration| crate::NewClip {
            name: "a".to_string(),
            media: media.clone(),
            source_start,
            duration,
        };
        let put = |timeline: &mut Timeline, at, clip| {
            let place = Edit::Place {
                track: 0,
                at,
                clip,
                mode: crate::Placement::Insert,
            };
            timeline.apply(&place).unwrap().unwrap()
        };
        let first = put(&mut timeline, 0, clip(100, 100));
        put(&mut timeline, 100, clip(0, 50));
        // Twice as fast: half as long, the clip after moves up, the media goes by twice as fast.
        timeline.apply(&Edit::SetSpeed { clip: first, speed: 2.0 }).unwrap();
        let (_, fast, _) = timeline.clip(first).unwrap();
        assert_eq!(fast.duration, 50);
        assert_eq!(fast.media_frame(10, rate), 120);
        assert_eq!(timeline.duration(), 100);
        // Half as fast: the same 100 frames of media over 200; the media's last 100 frames
        // would make 200 more, and no further.
        timeline.apply(&Edit::SetSpeed { clip: first, speed: 0.5 }).unwrap();
        let (_, slow, _) = timeline.clip(first).unwrap();
        assert_eq!(slow.duration, 200);
        let edge = |frames| Edit::Trim {
            clip: first,
            edge: crate::Edge::End,
            frames,
            ripple: true,
        };
        assert!(timeline.clone().apply(&edge(200)).is_ok());
        assert!(timeline.clone().apply(&edge(201)).is_err());
        assert!(timeline.apply(&Edit::SetSpeed { clip: first, speed: 50.0 }).is_err());

        let sounds = timeline.sounds(48_000);
        assert_eq!(sounds[0].speed, 0.5);
        assert_eq!((sounds[0].begins, sounds[0].ends), (0, 200 * 1600));
        let text = timeline.to_otio();
        assert!(text.contains("LinearTimeWarp.1"), "{text}");
        assert_eq!(Timeline::from_otio(&text).unwrap(), timeline);
    }

    #[test]
    fn colour_and_filters_are_kept_reach_the_picture_and_undo() {
        let rate = Rate::new(30, 1);
        let media = Arc::new(Media::from_path(Path::new("a.mp4"), rate, 300));
        let mut history = crate::History::new(Timeline::new("graded", rate));
        let place = Edit::Place {
            track: 0,
            at: 0,
            clip: crate::NewClip {
                name: "a".to_string(),
                media,
                source_start: 0,
                duration: 60,
            },
            mode: crate::Placement::Insert,
        };
        let id = history.apply(&place).unwrap().unwrap();
        let (_, film) = crate::LOOKS[6];
        history.apply(&Edit::SetGrade { clip: id, grade: film }).unwrap();
        let timeline = history.timeline();
        // Seen by the viewer and the export, through the picture's framing.
        assert_eq!(timeline.shots_at(10)[0].framing.1, film);
        // Kept in the file as an effect of its own, and read back as it was.
        let text = timeline.to_otio();
        assert!(text.contains("cannotcut.grade"), "{text}");
        assert_eq!(Timeline::from_otio(&text).unwrap(), *timeline);
        // Out of range is refused; undo puts it back as recorded.
        let wild = crate::Grade { saturation: 5.0, ..film };
        assert!(history.apply(&Edit::SetGrade { clip: id, grade: wild }).is_err());
        assert!(history.undo());
        assert!(history.timeline().clip(id).unwrap().1.grade.is_neutral());
        assert!(!history.timeline().to_otio().contains("cannotcut.grade"));
    }

    #[test]
    fn text_clips_are_kept_and_not_heard() {
        let rate = Rate::new(30, 1);
        let mut timeline = Timeline::new("words", rate);
        let mut title = Title::new("Hello\nworld");
        title.color = [10, 20, 30, 255];
        let place = Edit::Place {
            track: 0,
            at: 15,
            clip: crate::NewClip::title(title.clone(), 90, rate),
            mode: crate::Placement::Overwrite,
        };
        timeline.apply(&place).unwrap();
        let text = timeline.to_otio();
        assert!(text.contains("GeneratorReference.1"), "{text}");
        let back = Timeline::from_otio(&text).unwrap();
        assert_eq!(back, timeline);
        let (clip, offset) = back.picture_at(20).unwrap();
        assert_eq!((offset, clip.duration), (5, 90));
        assert_eq!(clip.media.title.as_ref(), Some(&title));
        assert_eq!(clip.name, "Hello");
        assert!(back.sounds(48_000).is_empty());
        assert!(back.shots_at(20)[0].file(None).is_none());
    }

    #[test]
    fn what_cannot_be_edited_yet_is_refused_by_name() {
        let with_effect = FOREIGN.replace("\"Gap.1\"", "\"Effect.1\"");
        let error = Timeline::from_otio(&with_effect).unwrap_err();
        assert!(error.to_string().contains("Effect.1"), "{error}");

        let error = Timeline::from_otio(r#"{ "OTIO_SCHEMA": "Clip.2" }"#).unwrap_err();
        assert!(error.to_string().contains("Clip.2"), "{error}");
        assert!(Timeline::from_otio("not json").is_err());
    }

    #[test]
    fn projects_are_saved_to_disk_and_loaded_back() {
        let path = std::env::temp_dir().join(format!("cannotcut-test-{}.otio", std::process::id()));
        let timeline = Timeline::from_otio(FOREIGN).unwrap();
        timeline.save(&path).unwrap();
        // Saving over an existing project replaces it.
        timeline.save(&path).unwrap();
        assert_eq!(Timeline::load(&path).unwrap(), timeline);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn media_at_hand_is_kept_in_the_file_whether_or_not_a_clip_plays_it() {
        let mut timeline = Timeline::new("Film", Rate::new(30, 1));
        let asset = |path: &str, sound, folder: &str| Asset {
            media: Arc::new(Media::from_path(Path::new(path), Rate::new(60, 1), 90)),
            sound,
            folder: folder.to_string(),
        };
        let assets = vec![asset("C:/clips/a b.mp4", false, ""), asset("music/song.mp3", true, "Music/Intro")];
        timeline.apply(&crate::Edit::AddFolder { path: "Empty".to_string() }).unwrap();
        timeline.apply(&crate::Edit::AddAssets { assets: assets.clone() }).unwrap();
        let read = Timeline::from_otio(&timeline.to_otio()).unwrap();
        assert_eq!(read.assets(), assets);
        assert_eq!(read.folders(), ["Empty", "Music", "Music/Intro"]);
        assert!(read.same_as(&timeline));
        assert!(!read.same_as(&Timeline::new("Film", Rate::new(30, 1))));
        // Inside a compound clip too.
        let mut outer = Timeline::new("Outer", Rate::new(30, 1));
        let song = &assets[1];
        timeline.apply(&timeline.append_asset(song).unwrap()).unwrap();
        let compound = Asset::new(Arc::new(Media::inside(timeline)), false);
        let clip = crate::NewClip::from_asset(&compound, outer.rate()).unwrap();
        let place = crate::Edit::Place { track: 0, at: 0, clip, mode: crate::Placement::Insert };
        outer.apply(&place).unwrap();
        let read = Timeline::from_otio(&outer.to_otio()).unwrap();
        let (_, clip) = read.track(0).unwrap().clips().next().unwrap();
        assert_eq!(clip.media.project.as_ref().unwrap().timeline.assets(), assets);
        assert_eq!(clip.media.project.as_ref().unwrap().timeline.folders().len(), 3);
    }
}
