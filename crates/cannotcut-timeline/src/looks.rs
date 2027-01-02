//! Giving clips some of what another clip has: its look, without its media or its place.

use crate::edit::Edit;
use crate::model::Clip;
use crate::transform::{Keyed, Keyframes};

/// Something of a clip that others can be given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Transform,
    Colour,
    Style,
    Speed,
    Volume,
    /// Its text animation.
    Animation,
}

impl Part {
    pub const ALL: [Self; 6] = [Self::Transform, Self::Colour, Self::Style, Self::Speed, Self::Volume, Self::Animation];

    pub fn key(self) -> &'static str {
        match self {
            Self::Transform => "transform",
            Self::Colour => "colour",
            Self::Style => "style",
            Self::Speed => "speed",
            Self::Volume => "volume",
            Self::Animation => "text_animation",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|part| part.key() == key)
    }

    /// Whether clips of this one's kind have it.
    pub fn is_of(self, clip: &Clip) -> bool {
        let words = clip.media.title.as_ref();
        match self {
            Self::Transform | Self::Style => true,
            Self::Speed | Self::Volume | Self::Colour => words.is_none(),
            Self::Animation => words.is_some_and(|title| title.plate.is_none()),
        }
    }
}

/// `keyframes` of `from` as `onto` has to have them: as far from its start as they were.
fn carried<P: Keyed>(keyframes: &Keyframes<P>, from: &Clip, onto: &Clip) -> Keyframes<P> {
    let mut keyframes = keyframes.clone();
    keyframes.shift(onto.source_start - from.source_start);
    keyframes
}

/// The edits that give `onto` the chosen `parts` of `from`, keyframes and all; those one of the
/// two does not have are passed over.
pub fn paste_look(from: &Clip, onto: &Clip, parts: &[Part]) -> Vec<Edit> {
    let clip = onto.id;
    let mut edits = Vec::new();
    for part in parts.iter().filter(|part| part.is_of(from) && part.is_of(onto)) {
        match part {
            Part::Transform => {
                edits.push(Edit::SetTransform { clip, transform: from.transform });
                edits.push(Edit::SetKeyframes { clip, keyframes: carried(&from.keyframes, from, onto) });
            }
            Part::Colour => {
                edits.push(Edit::SetGrade { clip, grade: from.grade });
                edits.push(Edit::SetGradeKeys { clip, keyframes: carried(&from.grade_keys, from, onto) });
            }
            Part::Style => {
                edits.push(Edit::SetStyle { clip, style: from.style, keyframes: carried(&from.style_keys, from, onto) });
            }
            Part::Speed => edits.push(Edit::SetSpeed { clip, speed: from.speed }),
            Part::Volume => {
                edits.push(Edit::SetVolume { clip, volume: from.volume });
                edits.push(Edit::SetVolumeKeys { clip, keyframes: carried(&from.volume_keys, from, onto) });
                edits.push(Edit::SetLimit { clip, on: from.limit });
                edits.push(Edit::SetSoften { clip, soften: from.soften });
            }
            Part::Animation => {
                let keyframes = carried(&from.animation_keys, from, onto);
                edits.push(Edit::SetAnimation { clip, animation: from.animation, keyframes });
            }
        }
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewClip, Placement, Property, Rate, Timeline, Title, Transform};

    #[test]
    fn only_what_is_chosen_goes_over_with_its_keyframes_in_place() {
        let rate = Rate::new(25, 1);
        let mut timeline = Timeline::new("test", rate);
        let mut put = |at, source_start| {
            let clip = NewClip { source_start, ..NewClip::title(Title::new("a"), 25, rate) };
            timeline.apply(&Edit::Place { track: 0, at, clip, mode: Placement::Insert }).unwrap().unwrap()
        };
        let (first, second) = (put(0, 10), put(25, 100));
        let mut keyframes = Keyframes::default();
        keyframes.put(Property::X, 15, 0.5);
        timeline.apply(&Edit::SetKeyframes { clip: first, keyframes }).unwrap();
        let transform = Transform { y: 0.25, ..Transform::IDENTITY };
        timeline.apply(&Edit::SetTransform { clip: first, transform }).unwrap();
        let clip = |timeline: &Timeline, id| timeline.clip(id).unwrap().1.clone();
        let made = |parts: &[Part]| {
            let mut timeline = timeline.clone();
            let edits = paste_look(&clip(&timeline, first), &clip(&timeline, second), parts);
            timeline.apply(&Edit::Many { label: "Paste look", edits }).unwrap();
            clip(&timeline, second)
        };
        let moved = made(&[Part::Transform, Part::Volume]);
        assert_eq!((moved.transform.y, moved.keyframes.times()), (0.25, vec![105]));
        assert_eq!(made(&[Part::Style, Part::Speed]), clip(&timeline, second));
    }
}
