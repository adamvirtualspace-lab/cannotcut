//! What a project file says that this cannotcut does not know: something a newer one wrote.
//! It is kept where the rest of our own data was, and written back with it, so that an older
//! program (an MCP server not rebuilt, say) does not take it out of the file by saving.

use std::sync::OnceLock;

use serde_json::{Map, Value, json};

use crate::Grade;
use crate::animate::{Animator, Slot, TextAnimation, TextProperty};
use crate::grade::GradeProperty;
use crate::model::VolumeProperty;
use crate::style::{Style, StyleProperty};
use crate::transform::{Keyed, Property, Transform};

/// The key under which what is not known of a clip's colour is kept, among the rest of the clip's
/// own data; in the file it goes back to the colour's.
pub(crate) const GRADE: &str = "grade_rest";

/// The names of what can be keyed, as keyframes are kept under.
fn keys<P: Keyed + 'static>() -> Value {
    Value::Object(P::EVERY.iter().map(|property| (property.key_name().to_string(), Value::Null)).collect())
}

/// What is known of each thing's own data: an object where what is in it is known by name too.
pub(crate) struct Known {
    pub project: Value,
    pub track: Value,
    pub clip: Value,
    /// A compound clip's: the clip's and the project's in one.
    pub inside: Value,
    pub media: Value,
    pub title: Value,
    pub grade: Value,
}

pub(crate) fn known() -> &'static Known {
    static KNOWN: OnceLock<Known> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let mut animation = TextAnimation::NONE;
        for slot in Slot::ALL {
            animation.set(slot, Some(Animator::STILL));
        }
        let mut transform = Transform::IDENTITY.value();
        // As files had it before width and height were apart.
        transform["scale"] = Value::Null;
        let project = json!({ "format": 0, "rate": null, "rate_chosen": 0, "light": 0, "canvas": 0, "assets": 0, "folders": 0 });
        let clip = json!({
            "volume": 0, "volume_keys": keys::<VolumeProperty>(), "vocals": 0, "transparency": 0,
            "pitch": 0, "fade_in": 0, "fade_out": 0, "limit": 0, "attached": 0, "soften": { "s": 0, "p": 0 }, "dips": 0, "steady": 0, "transition_out": 0,
            "transform": transform, "keys": keys::<Property>(), "keyframes": 0,
            "style": Style::NONE.value(), "style_keys": keys::<StyleProperty>(),
            "grade_keys": keys::<GradeProperty>(),
            "animation": animation.value(), "animation_keys": keys::<TextProperty>(),
        });
        let mut inside = clip.clone();
        for (key, value) in project.as_object().into_iter().flatten() {
            inside[key] = value.clone();
        }
        inside["markers"] = json!(0);
        inside["name"] = Value::Null;
        inside["metadata"] = Value::Null;
        let mut grade: Map<String, Value> =
            Grade::SETTINGS.iter().map(|setting| (setting.key.to_string(), Value::Null)).collect();
        grade.insert("wheels".to_string(), Value::Null);
        grade.insert("curves".to_string(), Value::Null);
        Known {
            project,
            track: json!({ "muted": 0, "volume": 0, "hidden": 0, "magnetic": 0, "subtitles": 0, "music": 0 }),
            clip,
            inside,
            media: json!({ "rate": 0 }),
            title: json!({
                "text": 0, "font": 0, "size": 0, "color": 0, "wrap": 0,
                "shape": { "width": 0, "height": 0, "round": 0, "hides": { "way": 0, "size": 0 } },
                "highlight": { "on": 0, "color": 0, "starts": 0 },
            }),
            grade: Value::Object(grade),
        }
    })
}

/// What of `read` is not in `known`.
pub(crate) fn unknown(read: &Value, known: &Value) -> Map<String, Value> {
    let mut rest = Map::new();
    for (key, value) in read.as_object().into_iter().flatten() {
        match known.get(key) {
            None => drop(rest.insert(key.clone(), value.clone())),
            Some(inside) if inside.is_object() && value.is_object() => {
                let inside = unknown(value, inside);
                if !inside.is_empty() {
                    rest.insert(key.clone(), Value::Object(inside));
                }
            }
            Some(_) => {}
        }
    }
    rest
}

/// Puts `rest` back into what is written now, which goes before it.
pub(crate) fn put_back(written: &mut Map<String, Value>, rest: &Map<String, Value>) {
    for (key, value) in rest {
        match (written.get_mut(key), value) {
            (None, _) => drop(written.insert(key.clone(), value.clone())),
            (Some(Value::Object(written)), Value::Object(rest)) => put_back(written, rest),
            (Some(_), _) => {}
        }
    }
}

/// Puts `rest`, as it was kept in some metadata, back into a clip's own data. An animator taken
/// off since does not come back by it.
pub(crate) fn put_back_clip(written: &mut Map<String, Value>, rest: Option<&Value>) {
    let Some(rest) = rest.and_then(Value::as_object) else {
        return;
    };
    let mut rest = rest.clone();
    rest.remove(GRADE);
    if let Some(Value::Object(slots)) = rest.get_mut("animation") {
        slots.retain(|slot, _| {
            Slot::ALL.iter().all(|known| known.key() != slot)
                || written.get("animation").is_some_and(|animation| animation.get(slot).is_some())
        });
        if slots.is_empty() {
            rest.remove("animation");
        }
    }
    put_back(written, &rest);
}
