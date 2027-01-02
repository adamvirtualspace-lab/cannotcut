//! The word being spoken, shown in a colour of its own on a subtitle: when each word of it starts.

use serde_json::{Value, json};

use crate::title::{Title, parse_color};

/// The words of a text clip lighting up as they are spoken.
#[derive(Clone, Debug, PartialEq)]
pub struct Highlight {
    /// Off, the words are all alike, and when they start is still known.
    pub on: bool,
    pub color: [u8; 3],
    /// When each word starts, in seconds of the clip's own time, as `Clip::source_start` counts.
    /// Empty when nothing is known: they share the time the line is shown.
    pub starts: Vec<f32>,
    /// For a title about to be drawn: which word is lit. Never kept in a project.
    pub word: Option<usize>,
}

impl Highlight {
    /// The orange it is in until another colour is picked.
    pub const COLOR: [u8; 3] = [255, 157, 0];
    /// For how long the last word is taken to be spoken, where that is not known, in seconds.
    const LAST: f32 = 0.4;

    pub fn new() -> Self {
        Self { on: true, color: Self::COLOR, starts: Vec::new(), word: None }
    }

    /// When each word of `text` starts, on a clip showing its seconds from `from` to `to`.
    pub fn starts_of(&self, text: &str, from: f32, to: f32) -> Vec<f32> {
        let count = text.split_whitespace().count();
        if self.starts.len() == count {
            return self.starts.clone();
        }
        filled(&vec![None; count], &lengths(text), from, to)
    }

    /// The word of `text` spoken at `at`, all in seconds as [`starts_of`](Self::starts_of) has
    /// them; None before the first.
    pub fn word_at(&self, text: &str, at: f32, from: f32, to: f32) -> Option<usize> {
        self.starts_of(text, from, to).iter().rposition(|start| *start <= at)
    }

    /// The same for other words: those it still has start when they did, and new ones share the
    /// time of those they are in place of.
    pub(crate) fn reworded(&self, was: &str, now: &str) -> Self {
        let (old, new): (Vec<&str>, Vec<&str>) = (was.split_whitespace().collect(), now.split_whitespace().collect());
        if self.starts.len() != old.len() || old.is_empty() || old.len() == new.len() {
            return self.clone();
        }
        let same = old.iter().zip(&new).take_while(|(old, new)| old == new).count();
        let most = old.len().min(new.len()) - same;
        let after = old.iter().rev().zip(new.iter().rev()).take(most).take_while(|(old, new)| old == new).count();
        let mut known: Vec<Option<f32>> = vec![None; new.len()];
        for (index, known) in known.iter_mut().enumerate() {
            if index < same {
                *known = Some(self.starts[index]);
            } else if index + after >= new.len() {
                *known = Some(self.starts[index + old.len() - new.len().min(index + old.len())]);
            } else if index == same && same + after < old.len() {
                *known = Some(self.starts[same]);
            }
        }
        let end = self.starts.last().copied().unwrap_or(0.0) + Self::LAST;
        Self { starts: filled(&known, &lengths(now), self.starts[0], end), ..self.clone() }
    }

    pub(crate) fn value(&self) -> Value {
        let [red, green, blue] = self.color;
        let mut value = json!({ "on": self.on, "color": format!("#{red:02x}{green:02x}{blue:02x}") });
        if !self.starts.is_empty() {
            let short = |start: &f32| (f64::from(*start) * 1000.0).round() / 1000.0;
            value["starts"] = json!(self.starts.iter().map(short).collect::<Vec<_>>());
        }
        value
    }

    pub(crate) fn from_value(value: &Value) -> Self {
        let color = value.get("color").and_then(Value::as_str).and_then(parse_color);
        let starts: Option<Vec<f32>> = value.get("starts").and_then(Value::as_array).and_then(|starts| {
            starts.iter().map(|start| start.as_f64().map(|start| start as f32).filter(|start| start.is_finite())).collect()
        });
        Self {
            on: value.get("on").and_then(Value::as_bool).unwrap_or(true),
            color: color.map_or(Self::COLOR, |[red, green, blue, _]| [red, green, blue]),
            starts: starts.unwrap_or_default(),
            word: None,
        }
    }
}

impl Default for Highlight {
    fn default() -> Self {
        Self::new()
    }
}

impl Title {
    /// With other words: see [`Highlight`] for when those are spoken.
    pub fn with_text(&self, text: impl Into<String>) -> Self {
        let text = text.into();
        let highlight = self.highlight.as_ref().map(|highlight| highlight.reworded(&self.text, &text));
        Self { text, highlight, ..self.clone() }
    }
}

/// How much of a line's time each word of `text` takes, beside the others: by its letters, and a
/// little for the space.
pub(crate) fn lengths(text: &str) -> Vec<f32> {
    text.split_whitespace().map(|word| word.chars().count() as f32 + 1.0).collect()
}

/// Times for all from those `known`, in order: the others share what is between, by their
/// `lengths`. The first is at `from` and the last ends at `to`, when that is not known.
pub(crate) fn filled(known: &[Option<f32>], lengths: &[f32], from: f32, to: f32) -> Vec<f32> {
    let mut made: Vec<f32> = Vec::with_capacity(known.len());
    let mut at = 0;
    while at < known.len() {
        let next = (at + 1..known.len()).find(|next| known[*next].is_some()).unwrap_or(known.len());
        let least = made.last().copied().unwrap_or(f32::MIN);
        let start = known[at].unwrap_or(from).max(least);
        let end = known.get(next).copied().flatten().unwrap_or(to).max(start);
        let whole: f32 = lengths[at..next].iter().sum();
        let mut passed = 0.0;
        for length in &lengths[at..next] {
            made.push(start + (end - start) * passed / whole.max(1.0));
            passed += length;
        }
        at = next;
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(starts: &[f32]) -> Title {
        Title { highlight: Some(Highlight { starts: starts.to_vec(), ..Highlight::new() }), ..Title::new("we made it fly") }
    }

    #[test]
    fn words_without_times_share_the_line_by_their_length() {
        let even = Highlight::new();
        // 3, 5, 3 and 4 of 15 letters and spaces.
        assert_eq!(even.starts_of("we made it fly", 1.0, 2.5), [1.0, 1.3, 1.8, 2.1]);
        let word = |at| even.word_at("we made it fly", at, 1.0, 2.5);
        assert_eq!((word(0.5), word(1.0), word(1.79), word(9.0)), (None, Some(0), Some(1), Some(3)));
        assert_eq!(even.word_at("  ", 1.0, 0.0, 2.0), None);
        let known = [None, Some(1.0), None, Some(2.0), None];
        assert_eq!(filled(&known, &[1.0; 5], 0.0, 3.0), [0.0, 1.0, 1.5, 2.0, 2.5]);
        // Times that go back wait for the one before.
        assert_eq!(filled(&[Some(2.0), Some(1.0)], &[1.0; 2], 0.0, 3.0), [2.0, 2.0]);
    }

    #[test]
    fn words_keep_their_times_when_others_are_changed() {
        let title = lit(&[0.0, 1.0, 2.0, 3.0]);
        let starts = |text: &str| title.with_text(text).highlight.unwrap().starts;
        assert_eq!(starts("we built it fly"), [0.0, 1.0, 2.0, 3.0]);
        assert_eq!(starts("we made fly"), [0.0, 1.0, 3.0]);
        assert_eq!(starts("we have made it fly")[3..], [2.0, 3.0]);
        assert_eq!(starts("we all did it fly"), [0.0, 1.0, 1.5, 2.0, 3.0]);
        assert_eq!(starts("we made it fly high")[..4], [0.0, 1.0, 2.0, 3.0]);
        assert_eq!(starts("fly"), [3.0]);
        assert_eq!(starts("other words"), [0.0, 0.0 + 3.4 * 6.0 / 12.0]);
        assert_eq!(starts(""), [0.0; 0]);
    }

    #[test]
    fn it_survives_a_project_file() {
        let title = Title { highlight: Some(Highlight { on: false, color: [1, 2, 3], starts: vec![0.0, 0.25, 0.5, 1.125], word: None }), ..lit(&[]) };
        assert_eq!(Title::from_value(&title.value()), title);
        assert!(Title::new("x").value().get("highlight").is_none());
    }
}
