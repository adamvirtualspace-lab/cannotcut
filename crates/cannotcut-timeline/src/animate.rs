//! Words that come in, go out and move while on screen, a character, a word or a line at a
//! time. A text clip has three places for an [`Animator`]: one that brings it in from its
//! start, one that takes it out by its end, and one that loops while it is on screen. Each
//! sweeps across the text's units one after another, and each unit does what the animator says
//! (moves, scales, turns, fades, blurs) as the sweep passes it.
//!
//! Every number of every animator has keyframes of its own (see [`TextProperty`]). Moves and
//! blurs are shares of the frame's height, so a film looks the same at any size.

use std::f32::consts::TAU;
use std::fmt;

use serde_json::{Value, json};

use crate::transform::Keyed;

/// What an animator takes one at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Character,
    Word,
    Line,
}

impl Unit {
    pub const ALL: [Unit; 3] = [Self::Character, Self::Word, Self::Line];

    pub fn key(self) -> &'static str {
        match self {
            Self::Character => "character",
            Self::Word => "word",
            Self::Line => "line",
        }
    }
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Character => "By character",
            Self::Word => "By word",
            Self::Line => "By line",
        })
    }
}

/// The order the units go in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Forward,
    Backward,
    /// From the middle out to both ends.
    Middle,
    /// Shuffled, the same way each time.
    Random,
}

impl Order {
    pub const ALL: [Order; 4] = [Self::Forward, Self::Backward, Self::Middle, Self::Random];

    pub fn key(self) -> &'static str {
        match self {
            Self::Forward => "forward",
            Self::Backward => "backward",
            Self::Middle => "middle",
            Self::Random => "random",
        }
    }

    /// When unit `index` of `count` goes: 0 first, `count - 1` last.
    fn rank(self, index: usize, count: usize) -> f32 {
        let last = count.saturating_sub(1) as f32;
        match self {
            Self::Forward => index as f32,
            Self::Backward => last - index as f32,
            Self::Middle => (index as f32 - last / 2.0).abs() * 2.0,
            Self::Random => {
                // A fixed shuffle: the units in the order of a hash of their places.
                let hash = |at: usize| (at as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(17);
                (0..count).filter(|other| hash(*other) < hash(index)).count() as f32
            }
        }
    }
}

impl fmt::Display for Order {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Forward => "First to last",
            Self::Backward => "Last to first",
            Self::Middle => "From the middle",
            Self::Random => "Shuffled",
        })
    }
}

/// How each unit's move speeds up and slows down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Curve {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    /// Past where it is going, and back.
    Overshoot,
    /// All at once, at the end of its turn: as typed.
    Step,
}

impl Curve {
    pub const ALL: [Curve; 6] = [
        Self::Linear,
        Self::EaseIn,
        Self::EaseOut,
        Self::EaseInOut,
        Self::Overshoot,
        Self::Step,
    ];

    /// How far along `progress` (0 to 1) of its time a unit is.
    pub fn apply(self, progress: f32) -> f32 {
        let t = progress.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseIn => t * t * t,
            Self::EaseOut => 1.0 - (1.0 - t).powi(3),
            Self::EaseInOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
            Self::Overshoot => {
                let back = 1.70158;
                1.0 + (back + 1.0) * (t - 1.0).powi(3) + back * (t - 1.0).powi(2)
            }
            Self::Step => {
                if t >= 1.0 {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::EaseIn => "ease_in",
            Self::EaseOut => "ease_out",
            Self::EaseInOut => "ease_in_out",
            Self::Overshoot => "overshoot",
            Self::Step => "step",
        }
    }
}

impl fmt::Display for Curve {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Linear => "Steady",
            Self::EaseIn => "Speed up",
            Self::EaseOut => "Slow down",
            Self::EaseInOut => "Smooth",
            Self::Overshoot => "Overshoot",
            Self::Step => "Typed",
        })
    }
}

/// Sweeps across a text's units, each doing what it says as the sweep passes it. Coming in,
/// a unit starts as it says and ends at rest; going out, the other way round; looping, it
/// swings from rest to as it says, to the other side of rest, and back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Animator {
    pub unit: Unit,
    pub order: Order,
    pub curve: Curve,
    /// How long the sweep across all the units takes, in seconds: for a loop, how long one
    /// swing takes.
    pub duration: f32,
    /// How much the units' moves overlap: 0 one after another, 1 all together.
    pub overlap: f32,
    /// How far a unit moves across and down, as shares of the frame's height.
    pub move_x: f32,
    pub move_y: f32,
    /// How big a unit is: 1 as it is.
    pub scale: f32,
    /// How far a unit turns, in degrees clockwise.
    pub rotation: f32,
    /// How much of a unit is seen: 1 all of it.
    pub opacity: f32,
    /// How blurred a unit is, as a share of the frame's height.
    pub blur: f32,
}

impl Animator {
    /// Nothing moving: the start for every animator.
    pub const STILL: Animator = Animator {
        unit: Unit::Character,
        order: Order::Forward,
        curve: Curve::EaseOut,
        duration: 1.0,
        overlap: 0.5,
        move_x: 0.0,
        move_y: 0.0,
        scale: 1.0,
        rotation: 0.0,
        opacity: 1.0,
        blur: 0.0,
    };

    /// How a unit looks `amount` of the way from rest (0) to as this says (1); a loop goes to
    /// -1 as well.
    fn look(&self, amount: f32) -> UnitLook {
        UnitLook {
            dx: self.move_x * amount,
            dy: self.move_y * amount,
            scale: 1.0 + (self.scale - 1.0) * amount,
            rotation: self.rotation * amount,
            opacity: 1.0 - (1.0 - self.opacity) * amount.abs(),
            blur: self.blur * amount.abs(),
        }
    }
}

/// Which of a text clip's animators: the one that brings it in, takes it out, or loops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    In,
    Out,
    Loop,
}

impl Slot {
    pub const ALL: [Slot; 3] = [Self::In, Self::Out, Self::Loop];

    fn index(self) -> usize {
        self as usize
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Out => "out",
            Self::Loop => "loop",
        }
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::In => "In",
            Self::Out => "Out",
            Self::Loop => "Loop",
        })
    }
}

/// A text clip's animators: in, out and loop, each there or not.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextAnimation(pub [Option<Animator>; 3]);

impl TextAnimation {
    pub const NONE: TextAnimation = TextAnimation([None; 3]);

    pub fn get(&self, slot: Slot) -> Option<Animator> {
        self.0[slot.index()]
    }

    pub fn set(&mut self, slot: Slot, animator: Option<Animator>) {
        self.0[slot.index()] = animator;
    }

    pub fn is_none(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }

    /// Whether every number of every animator is within its range.
    pub fn is_valid(&self) -> bool {
        TEXT_PROPERTIES.iter().all(|property| {
            self.get(property.slot)
                .is_none_or(|animator| property.allows(property.field.of(&animator)))
        })
    }

    pub fn value(&self) -> Value {
        let slots: serde_json::Map<String, Value> = Slot::ALL
            .iter()
            .filter_map(|slot| {
                let animator = self.get(*slot)?;
                let mut kept = json!({
                    "unit": animator.unit.key(),
                    "order": animator.order.key(),
                    "curve": animator.curve.key(),
                });
                for field in Field::ALL {
                    kept[field.key()] = json!(field.of(&animator));
                }
                Some((slot.key().to_string(), kept))
            })
            .collect();
        Value::Object(slots)
    }

    /// Animators as kept in a file; numbers out of range are brought within it.
    pub fn from_value(value: &Value) -> Self {
        fn find<T: Copy>(all: &[T], key: fn(T) -> &'static str, word: Option<&str>, default: T) -> T {
            all.iter()
                .copied()
                .find(|one| Some(key(*one)) == word)
                .unwrap_or(default)
        }
        let mut animation = Self::NONE;
        for slot in Slot::ALL {
            let Some(kept) = value.get(slot.key()) else {
                continue;
            };
            let word = |name: &str| kept.get(name).and_then(Value::as_str);
            let mut animator = Animator {
                unit: find(&Unit::ALL, Unit::key, word("unit"), Unit::Character),
                order: find(&Order::ALL, Order::key, word("order"), Order::Forward),
                curve: find(&Curve::ALL, Curve::key, word("curve"), Curve::EaseOut),
                ..Animator::STILL
            };
            for field in Field::ALL {
                if let Some(number) = kept.get(field.key()).and_then(Value::as_f64) {
                    let (low, high) = field.range();
                    let number = number as f32;
                    if number.is_finite() {
                        field.set(&mut animator, number.clamp(low, high));
                    }
                }
            }
            animation.set(slot, Some(animator));
        }
        animation
    }
}

/// One of an animator's numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Duration,
    Overlap,
    MoveX,
    MoveY,
    Scale,
    Rotation,
    Opacity,
    Blur,
}

impl Field {
    pub const ALL: [Field; 8] = [
        Self::Duration,
        Self::Overlap,
        Self::MoveX,
        Self::MoveY,
        Self::Scale,
        Self::Rotation,
        Self::Opacity,
        Self::Blur,
    ];

    fn value_of(self, animator: &mut Animator) -> &mut f32 {
        match self {
            Self::Duration => &mut animator.duration,
            Self::Overlap => &mut animator.overlap,
            Self::MoveX => &mut animator.move_x,
            Self::MoveY => &mut animator.move_y,
            Self::Scale => &mut animator.scale,
            Self::Rotation => &mut animator.rotation,
            Self::Opacity => &mut animator.opacity,
            Self::Blur => &mut animator.blur,
        }
    }

    pub fn of(self, animator: &Animator) -> f32 {
        let mut copy = *animator;
        *self.value_of(&mut copy)
    }

    pub fn set(self, animator: &mut Animator, value: f32) {
        *self.value_of(animator) = value;
    }

    /// The lowest and highest it goes.
    pub fn range(self) -> (f32, f32) {
        match self {
            Self::Duration => (0.05, 10.0),
            Self::Overlap | Self::Opacity => (0.0, 1.0),
            Self::MoveX | Self::MoveY => (-1.0, 1.0),
            Self::Scale => (0.0, 4.0),
            Self::Rotation => (-720.0, 720.0),
            Self::Blur => (0.0, 0.1),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Duration => "duration",
            Self::Overlap => "overlap",
            Self::MoveX => "move_x",
            Self::MoveY => "move_y",
            Self::Scale => "scale",
            Self::Rotation => "rotation",
            Self::Opacity => "opacity",
            Self::Blur => "blur",
        }
    }
}

/// One number of one of a text clip's animators, which has keyframes of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextProperty {
    pub slot: Slot,
    pub field: Field,
}

/// Every [`TextProperty`]: each slot's numbers, in order.
pub const TEXT_PROPERTIES: [TextProperty; 24] = {
    let mut all = [TextProperty {
        slot: Slot::In,
        field: Field::Duration,
    }; 24];
    let mut place = 0;
    while place < 24 {
        all[place] = TextProperty {
            slot: Slot::ALL[place / 8],
            field: Field::ALL[place % 8],
        };
        place += 1;
    }
    all
};

/// Their names in a project file, in the same order.
const TEXT_PROPERTY_NAMES: [&str; 24] = [
    "in_duration", "in_overlap", "in_move_x", "in_move_y", "in_scale", "in_rotation", "in_opacity",
    "in_blur", "out_duration", "out_overlap", "out_move_x", "out_move_y", "out_scale",
    "out_rotation", "out_opacity", "out_blur", "loop_duration", "loop_overlap", "loop_move_x",
    "loop_move_y", "loop_scale", "loop_rotation", "loop_opacity", "loop_blur",
];

impl TextProperty {
    pub fn allows(self, value: f32) -> bool {
        let (low, high) = self.field.range();
        value.is_finite() && (low..=high).contains(&value)
    }
}

impl Keyed for TextProperty {
    const EVERY: &'static [Self] = &TEXT_PROPERTIES;

    fn place(self) -> usize {
        self.slot.index() * 8 + self.field as usize
    }

    fn key_name(self) -> &'static str {
        TEXT_PROPERTY_NAMES[self.place()]
    }

    fn takes(self, value: f32) -> bool {
        self.allows(value)
    }
}

/// How a unit of text looks at a moment, against how it rests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitLook {
    /// How far it has moved across and down, as shares of the frame's height.
    pub dx: f32,
    pub dy: f32,
    pub scale: f32,
    /// Degrees, clockwise.
    pub rotation: f32,
    pub opacity: f32,
    /// As a share of the frame's height.
    pub blur: f32,
}

impl UnitLook {
    pub const REST: UnitLook = UnitLook {
        dx: 0.0,
        dy: 0.0,
        scale: 1.0,
        rotation: 0.0,
        opacity: 1.0,
        blur: 0.0,
    };
}

/// What one animator does to a text at a moment: which unit each character belongs to (None
/// for spaces and line ends), and how each unit looks.
#[derive(Clone, Debug, PartialEq)]
pub struct PoseLayer {
    pub unit: Unit,
    pub of_character: Vec<Option<usize>>,
    pub looks: Vec<UnitLook>,
}

/// How a text looks at a moment: what each of its animators does to it, in turn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pose(pub Vec<PoseLayer>);

impl Pose {
    /// Whether every unit is at rest: the text looks as it does without animators.
    pub fn is_rest(&self) -> bool {
        self.0
            .iter()
            .all(|layer| layer.looks.iter().all(|look| *look == UnitLook::REST))
    }

    /// How much is seen of the character most is seen of, 0 to 1: a backdrop shows as much, so
    /// it is there from the first letter to the last.
    pub fn most_seen(&self) -> f32 {
        let characters = self.0.iter().map(|layer| layer.of_character.len()).max().unwrap_or(0);
        let seen = (0..characters).filter_map(|character| {
            let mut looks = self.0.iter().filter_map(|layer| {
                let unit = (*layer.of_character.get(character)?)?;
                Some(layer.looks.get(unit)?.opacity)
            });
            let first = looks.next()?;
            Some(looks.fold(first, |seen, opacity| seen * opacity))
        });
        seen.reduce(f32::max).unwrap_or(1.0).clamp(0.0, 1.0)
    }
}

/// Whether the character at `at` of `letters` is part of what is before it, as one sign: a skin
/// tone, the mark that asks for an emoji in colour, what is joined on to one (a family is three
/// people joined), the second letter of a flag.
pub fn is_joined(letters: &[char], at: usize) -> bool {
    let sign = |letter: char| letter >= '\u{2190}';
    let of_flag = |letter: &char| ('\u{1F1E6}'..='\u{1F1FF}').contains(letter);
    let (Some(letter), Some(before)) = (letters.get(at), at.checked_sub(1).map(|before| letters[before])) else {
        return false;
    };
    if before.is_whitespace() {
        return false;
    }
    match letter {
        '\u{FE0E}' | '\u{FE0F}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}' => true,
        '\u{200D}' => sign(before),
        // Letters come in pairs: the third is the first of another flag.
        letter if of_flag(letter) => letters[..at].iter().rev().take_while(|letter| of_flag(letter)).count() % 2 == 1,
        letter => before == '\u{200D}' && sign(*letter),
    }
}

/// Which unit each character of `text` belongs to, and how many units there are. Spaces and
/// line ends belong to none.
pub fn units_of(text: &str, unit: Unit) -> (Vec<Option<usize>>, usize) {
    let mut of_character = Vec::new();
    let mut count = 0;
    let mut in_unit = false;
    let letters: Vec<char> = text.chars().collect();
    for (at, &character) in letters.iter().enumerate() {
        let blank = character.is_whitespace();
        let starts = match unit {
            Unit::Character => !blank && !is_joined(&letters, at),
            Unit::Word => !blank && !in_unit,
            Unit::Line => !blank && !in_unit,
        };
        if starts {
            count += 1;
        }
        in_unit = match unit {
            Unit::Character => false,
            Unit::Word => !blank,
            Unit::Line => (in_unit || !blank) && character != '\n',
        };
        of_character.push((!blank).then(|| count - 1));
    }
    (of_character, count)
}

/// How `text` looks `seconds` into a clip `length` seconds long, by `animation`.
pub fn pose(text: &str, animation: &TextAnimation, seconds: f32, length: f32) -> Pose {
    let mut layers = Vec::new();
    for slot in Slot::ALL {
        let Some(animator) = animation.get(slot) else {
            continue;
        };
        let (of_character, count) = units_of(text, animator.unit);
        let duration = animator.duration.max(0.01);
        let stagger = 1.0 - animator.overlap.clamp(0.0, 1.0);
        let looks = (0..count)
            .map(|index| {
                let rank = animator.order.rank(index, count);
                match slot {
                    Slot::In | Slot::Out => {
                        let elapsed = match slot {
                            Slot::In => seconds,
                            _ => seconds - (length - duration),
                        };
                        let sweep = (elapsed / duration).clamp(0.0, 1.0);
                        let total = 1.0 + stagger * count.saturating_sub(1) as f32;
                        let own = (sweep * total - rank * stagger).clamp(0.0, 1.0);
                        let along = animator.curve.apply(own);
                        let amount = if slot == Slot::In { 1.0 - along } else { along };
                        // Going out has not begun before its time.
                        if slot == Slot::Out && elapsed <= 0.0 {
                            UnitLook::REST
                        } else {
                            animator.look(amount)
                        }
                    }
                    Slot::Loop => {
                        let phase = seconds / duration - rank * stagger / count.max(1) as f32;
                        animator.look((TAU * phase).sin())
                    }
                }
            })
            .collect();
        layers.push(PoseLayer {
            unit: animator.unit,
            of_character,
            looks,
        });
    }
    Pose(layers)
}

/// The ready-made animators for `slot`, by name.
pub fn text_presets(slot: Slot) -> Vec<(&'static str, Animator)> {
    let still = Animator::STILL;
    match slot {
        Slot::In | Slot::Out => vec![
            (
                "Typewriter",
                Animator {
                    curve: Curve::Step,
                    overlap: 0.0,
                    opacity: 0.0,
                    ..still
                },
            ),
            (
                "Fade by word",
                Animator {
                    unit: Unit::Word,
                    curve: Curve::EaseInOut,
                    opacity: 0.0,
                    ..still
                },
            ),
            (
                "Fade by character",
                Animator {
                    opacity: 0.0,
                    overlap: 0.7,
                    ..still
                },
            ),
            (
                "Slide up",
                Animator {
                    move_y: 0.08,
                    opacity: 0.0,
                    ..still
                },
            ),
            (
                "Drop in",
                Animator {
                    move_y: -0.15,
                    curve: Curve::Overshoot,
                    opacity: 0.0,
                    ..still
                },
            ),
            (
                "Pop",
                Animator {
                    scale: 0.0,
                    curve: Curve::Overshoot,
                    ..still
                },
            ),
            (
                "Blur in by word",
                Animator {
                    unit: Unit::Word,
                    blur: 0.03,
                    opacity: 0.0,
                    ..still
                },
            ),
            (
                "Spin in",
                Animator {
                    rotation: -180.0,
                    scale: 0.0,
                    ..still
                },
            ),
            (
                "Slide from the side by line",
                Animator {
                    unit: Unit::Line,
                    move_x: -0.6,
                    opacity: 0.0,
                    curve: Curve::EaseInOut,
                    ..still
                },
            ),
        ],
        Slot::Loop => vec![
            (
                "Wave",
                Animator {
                    move_y: -0.02,
                    overlap: 0.0,
                    curve: Curve::Linear,
                    ..still
                },
            ),
            (
                "Pulse",
                Animator {
                    unit: Unit::Word,
                    scale: 1.08,
                    overlap: 1.0,
                    curve: Curve::Linear,
                    ..still
                },
            ),
            (
                "Sway",
                Animator {
                    rotation: 6.0,
                    duration: 2.0,
                    overlap: 0.0,
                    curve: Curve::Linear,
                    ..still
                },
            ),
            (
                "Flicker",
                Animator {
                    opacity: 0.4,
                    duration: 0.6,
                    order: Order::Random,
                    overlap: 0.0,
                    curve: Curve::Linear,
                    ..still
                },
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transform::Keyframes;

    #[test]
    fn what_is_written_as_one_sign_moves_as_one() {
        let units = |text: &str| units_of(text, Unit::Character).1;
        // A heart in colour, a thumb in a skin tone, a family, two flags, a key.
        for (text, count) in [
            ("\u{2764}\u{FE0F}", 1),
            ("a\u{1F44D}\u{1F3FD}b", 3),
            ("\u{1F469}\u{200D}\u{1F469}\u{200D}\u{1F466}", 1),
            ("\u{1F1EE}\u{1F1E9}\u{1F1EF}\u{1F1F5}", 2),
            ("1\u{FE0F}\u{20E3}", 1),
            ("\u{1F923}\u{1F923}", 2),
        ] {
            assert_eq!(units(text), count, "{text}");
        }
    }

    #[test]
    fn text_splits_into_units() {
        let (characters, count) = units_of("ab c\nd", Unit::Character);
        assert_eq!(count, 4);
        assert_eq!(characters, vec![Some(0), Some(1), None, Some(2), None, Some(3)]);
        let (words, count) = units_of("ab c\nd", Unit::Word);
        assert_eq!((words, count), (vec![Some(0), Some(0), None, Some(1), None, Some(2)], 3));
        let (lines, count) = units_of("ab c\nd", Unit::Line);
        assert_eq!((lines, count), (vec![Some(0), Some(0), None, Some(0), None, Some(1)], 2));
    }

    #[test]
    fn coming_in_the_units_go_one_after_another() {
        let fade = Animator {
            opacity: 0.0,
            overlap: 0.0,
            curve: Curve::Linear,
            duration: 2.0,
            ..Animator::STILL
        };
        let mut animation = TextAnimation::NONE;
        animation.set(Slot::In, Some(fade));
        // Two units, one after the other: a second each.
        let at = |seconds| pose("ab", &animation, seconds, 10.0).0[0].looks.clone();
        assert_eq!(at(0.0)[0].opacity, 0.0);
        assert!((at(0.5)[0].opacity - 0.5).abs() < 1e-6 && at(0.5)[1].opacity == 0.0);
        assert!((at(1.5)[1].opacity - 0.5).abs() < 1e-6 && at(1.5)[0].opacity == 1.0);
        assert!(pose("ab", &animation, 3.0, 10.0).is_rest());
        // Going out, it waits for its time at the end.
        let mut out = TextAnimation::NONE;
        out.set(Slot::Out, Some(fade));
        assert!(pose("ab", &out, 5.0, 10.0).is_rest());
        assert_eq!(pose("ab", &out, 10.0, 10.0).0[0].looks[1].opacity, 0.0);
    }

    #[test]
    fn a_typewriter_shows_each_character_whole_in_its_turn() {
        let (_, typewriter) = text_presets(Slot::In)[0];
        let mut animation = TextAnimation::NONE;
        animation.set(Slot::In, Some(typewriter));
        let seen: Vec<f32> = pose("abcd", &animation, 0.6, 5.0).0[0]
            .looks
            .iter()
            .map(|look| look.opacity)
            .collect();
        assert_eq!(seen, vec![1.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn a_loop_swings_both_ways() {
        let (_, wave) = text_presets(Slot::Loop)[0];
        let mut animation = TextAnimation::NONE;
        animation.set(Slot::Loop, Some(wave));
        let first = |seconds| pose("ab", &animation, seconds, 10.0).0[0].looks[0].dy;
        assert!(first(0.25) < 0.0 && first(0.75) > 0.0);
    }

    #[test]
    fn animations_come_back_from_their_file_form() {
        let mut animation = TextAnimation::NONE;
        for slot in Slot::ALL {
            animation.set(slot, Some(text_presets(slot)[1].1));
        }
        assert!(animation.is_valid());
        assert_eq!(TextAnimation::from_value(&animation.value()), animation);
        let mut keys = Keyframes::<TextProperty>::default();
        let property = TextProperty {
            slot: Slot::Loop,
            field: Field::MoveY,
        };
        keys.put(property, 0, 0.1);
        assert_eq!(Keyframes::<TextProperty>::from_value(&keys.value()), keys);
        assert_eq!(property.key_name(), "loop_move_y");
        assert!(TEXT_PROPERTIES.iter().enumerate().all(|(place, property)| property.place() == place));
    }
}
