//! A request's arguments, read with messages that say what was wrong.

use cannotcut_timeline::{Clip, ClipId, Timeline};
use serde_json::{Map, Value};

pub struct Args<'a>(&'a Map<String, Value>);

static EMPTY: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);

impl<'a> Args<'a> {
    pub fn new(value: &'a Value) -> Result<Self, String> {
        match value {
            Value::Object(map) => Ok(Self(map)),
            Value::Null => Ok(Self(&EMPTY)),
            _ => Err("the arguments must be an object".to_string()),
        }
    }

    pub fn get(&self, name: &str) -> Option<&'a Value> {
        self.0.get(name).filter(|value| !value.is_null())
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn int(&self, name: &str) -> Result<Option<i64>, String> {
        match self.get(name) {
            None => Ok(None),
            Some(value) => match value.as_i64().or_else(|| {
                value.as_f64().filter(|number| number.fract() == 0.0 && number.abs() < 1e15).map(|number| number as i64)
            }) {
                Some(number) => Ok(Some(number)),
                None => Err(format!("\"{name}\" must be a whole number")),
            },
        }
    }

    pub fn need_int(&self, name: &str) -> Result<i64, String> {
        self.int(name)?.ok_or_else(|| format!("\"{name}\" is needed"))
    }

    pub fn index(&self, name: &str) -> Result<Option<usize>, String> {
        match self.int(name)? {
            Some(number) if number < 0 => Err(format!("\"{name}\" cannot be below 0")),
            other => Ok(other.map(|number| number as usize)),
        }
    }

    pub fn number(&self, name: &str) -> Result<Option<f64>, String> {
        match self.get(name) {
            None => Ok(None),
            Some(value) => match value.as_f64().filter(|number| number.is_finite()) {
                Some(number) => Ok(Some(number)),
                None => Err(format!("\"{name}\" must be a number")),
            },
        }
    }

    pub fn need_number(&self, name: &str) -> Result<f64, String> {
        self.number(name)?.ok_or_else(|| format!("\"{name}\" is needed"))
    }

    pub fn text(&self, name: &str) -> Result<Option<&'a str>, String> {
        match self.get(name) {
            None => Ok(None),
            Some(value) => value.as_str().map(Some).ok_or_else(|| format!("\"{name}\" must be text")),
        }
    }

    pub fn need_text(&self, name: &str) -> Result<&'a str, String> {
        self.text(name)?.ok_or_else(|| format!("\"{name}\" is needed"))
    }

    pub fn flag(&self, name: &str) -> Result<Option<bool>, String> {
        match self.get(name) {
            None => Ok(None),
            Some(value) => value.as_bool().map(Some).ok_or_else(|| format!("\"{name}\" must be true or false")),
        }
    }

    pub fn object(&self, name: &str) -> Result<Option<&'a Map<String, Value>>, String> {
        match self.get(name) {
            None => Ok(None),
            Some(value) => value.as_object().map(Some).ok_or_else(|| format!("\"{name}\" must be an object")),
        }
    }

    /// The clip named by the number in `clip`.
    pub fn clip_id(&self) -> Result<ClipId, String> {
        self.clip_named("clip")
    }

    /// The clips whose numbers are listed in `name`, one at least.
    pub fn clip_ids(&self, name: &str) -> Result<Vec<ClipId>, String> {
        let wrong = || format!("\"{name}\" must be a list of clip numbers");
        let list = self.get(name).and_then(Value::as_array).filter(|list| !list.is_empty()).ok_or_else(wrong)?;
        list.iter().map(|number| number.as_u64().map(ClipId::from_number).ok_or_else(wrong)).collect()
    }

    pub fn clip_named(&self, name: &str) -> Result<ClipId, String> {
        let number = self.need_int(name)?;
        u64::try_from(number)
            .map(ClipId::from_number)
            .map_err(|_| format!("\"{name}\" must be a clip's number"))
    }
}

/// The clip `id` on `timeline`: its track, itself, and the frame it starts at.
pub fn find(timeline: &Timeline, id: ClipId) -> Result<(usize, &Clip, i64), String> {
    timeline.clip(id).ok_or_else(|| {
        format!(
            "there is no clip {} on the timeline (get_project lists the clips; numbers change when a project is opened again)",
            id.number()
        )
    })
}
