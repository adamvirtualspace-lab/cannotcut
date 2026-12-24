//! Transitions: a clip coming in over the one before it on its track, instead of cutting to it.
//! For the first frames of the clip, the clip before carries on beneath it (past its end, as
//! far as its media goes). Where nothing comes before, it comes in over whatever is below.
//!
//! How it comes in is a [`Recipe`]: a few building blocks, each with its settings. Both clips
//! can move (slide, push, zoom, spin), the one coming in can be revealed by a shape (a wipe, a
//! circle opening, a clock hand) or fade in, and both can blur, or wash towards black or white
//! on the way. Every way in that is offered is one of these put together: the [`presets`].

use std::f32::consts::{PI, TAU};
use std::fmt;
use std::sync::LazyLock;

use serde_json::{Value, json};

use crate::transform::Transform;

/// The side of the frame the clip coming in comes in from; the way it travels is away from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    pub const ALL: [Side; 4] = [Self::Left, Self::Right, Self::Top, Self::Bottom];

    /// The way things travel, a step of the frame's units (-1 to 1 across it, y up).
    pub fn travel(self) -> [f32; 2] {
        match self {
            Self::Left => [1.0, 0.0],
            Self::Right => [-1.0, 0.0],
            Self::Top => [0.0, -1.0],
            Self::Bottom => [0.0, 1.0],
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Left => "From the left",
            Self::Right => "From the right",
            Self::Top => "From the top",
            Self::Bottom => "From the bottom",
        })
    }
}

/// How the pictures move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    None,
    /// The new picture slides in over the old one, which stays.
    Slide,
    /// The new picture pushes the old one out of the frame.
    Push,
    /// Into the old picture, the new one growing into place.
    ZoomIn,
    /// Back from the old picture, the new one shrinking into place.
    ZoomOut,
    /// A half turn out of the old picture and into the new.
    Spin,
}

impl Motion {
    pub const ALL: [Motion; 6] = [
        Self::None,
        Self::Slide,
        Self::Push,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::Spin,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Slide => "slide",
            Self::Push => "push",
            Self::ZoomIn => "zoom_in",
            Self::ZoomOut => "zoom_out",
            Self::Spin => "spin",
        }
    }

    /// Whether which side it comes from makes a difference.
    pub fn has_side(self) -> bool {
        matches!(self, Self::Slide | Self::Push)
    }
}

impl fmt::Display for Motion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::None => "Still",
            Self::Slide => "Slide",
            Self::Push => "Push",
            Self::ZoomIn => "Zoom in",
            Self::ZoomOut => "Zoom out",
            Self::Spin => "Spin",
        })
    }
}

/// The shape the new picture is revealed in, growing until it fills the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// All of it at once.
    None,
    /// An edge sweeping across from one side.
    Wipe,
    /// A circle opening from the middle.
    Iris,
    /// A hand sweeping round from twelve o'clock.
    Clock,
    /// Stripes, each opening as a wipe does.
    Blinds,
    /// A diamond opening from the middle.
    Diamond,
    /// Two doors opening from the middle, out to two sides.
    BarnDoors,
}

impl Shape {
    pub const ALL: [Shape; 7] = [
        Self::None,
        Self::Wipe,
        Self::Iris,
        Self::Clock,
        Self::Blinds,
        Self::Diamond,
        Self::BarnDoors,
    ];

    /// Its number for the viewer's shader; 0 for none.
    pub fn number(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Wipe => 1,
            Self::Iris => 2,
            Self::Clock => 3,
            Self::Blinds => 4,
            Self::Diamond => 5,
            Self::BarnDoors => 6,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Wipe => "wipe",
            Self::Iris => "iris",
            Self::Clock => "clock",
            Self::Blinds => "blinds",
            Self::Diamond => "diamond",
            Self::BarnDoors => "barn_doors",
        }
    }

    /// Whether which side it comes from makes a difference.
    pub fn has_side(self) -> bool {
        matches!(self, Self::Wipe | Self::Blinds | Self::BarnDoors)
    }
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::None => "Whole",
            Self::Wipe => "Wipe",
            Self::Iris => "Circle",
            Self::Clock => "Clock",
            Self::Blinds => "Blinds",
            Self::Diamond => "Diamond",
            Self::BarnDoors => "Barn doors",
        })
    }
}

/// How the way in speeds up and slows down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ease {
    /// At one speed throughout.
    Linear,
    /// Slow, then fast.
    In,
    /// Fast, then slow.
    Out,
    /// Slow at both ends.
    InOut,
}

impl Ease {
    pub const ALL: [Ease; 4] = [Self::Linear, Self::In, Self::Out, Self::InOut];

    /// How far along `progress` (0 to 1) of the time is.
    pub fn apply(self, progress: f32) -> f32 {
        let t = progress.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::In => t * t * t,
            Self::Out => 1.0 - (1.0 - t).powi(3),
            Self::InOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::In => "in",
            Self::Out => "out",
            Self::InOut => "in_out",
        }
    }
}

impl fmt::Display for Ease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Linear => "Steady",
            Self::In => "Speed up",
            Self::Out => "Slow down",
            Self::InOut => "Smooth",
        })
    }
}

/// A colour both pictures go through on the way: the old one to it, the new one from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dip {
    None,
    Black,
    White,
}

impl Dip {
    pub const ALL: [Dip; 3] = [Self::None, Self::Black, Self::White];

    pub fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Black => "black",
            Self::White => "white",
        }
    }

    fn color(self) -> Option<[f32; 3]> {
        match self {
            Self::None => None,
            Self::Black => Some([0.0; 3]),
            Self::White => Some([1.0; 3]),
        }
    }
}

impl fmt::Display for Dip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::None => "No dip",
            Self::Black => "Through black",
            Self::White => "Through white",
        })
    }
}

/// How a clip comes in: the building blocks of the way in, each with its setting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recipe {
    pub motion: Motion,
    pub shape: Shape,
    /// Where the new picture comes from, for a motion or shape that goes one way.
    pub from: Side,
    /// How soft a shape's edge is: 0 sharp to 1 very soft.
    pub softness: f32,
    /// The new picture fades in over the old.
    pub dissolve: bool,
    pub dip: Dip,
    /// How bright a flash of white comes in the middle: 0 none to 1 all white.
    pub flash: f32,
    /// How blurred both pictures go in the middle: 0 not at all to 2, twice a clip's most.
    pub blur: f32,
    pub ease: Ease,
}

/// The most blur a way in reaches, in a clip's blur's units.
pub const MOST_BLUR: f32 = 2.0;
/// How many stripes blinds have.
const BLINDS: f32 = 8.0;

impl Recipe {
    /// A cross dissolve, which every other recipe starts from.
    pub const DISSOLVE: Recipe = Recipe {
        motion: Motion::None,
        shape: Shape::None,
        from: Side::Left,
        softness: 0.0,
        dissolve: true,
        dip: Dip::None,
        flash: 0.0,
        blur: 0.0,
        ease: Ease::Linear,
    };

    /// The same with nothing fading, so that only what is put in shows.
    const CUT: Recipe = Recipe {
        dissolve: false,
        ..Self::DISSOLVE
    };

    /// Whether every setting is within its range.
    pub fn is_valid(&self) -> bool {
        (0.0..=1.0).contains(&self.softness)
            && (0.0..=1.0).contains(&self.flash)
            && (0.0..=MOST_BLUR).contains(&self.blur)
    }

    /// What it is called: the name of the built-in way in it is, or a description of it.
    pub fn name(&self) -> String {
        presets()
            .iter()
            .find(|preset| preset.recipe == *self)
            .map_or_else(|| "Custom".to_string(), |preset| preset.name.to_string())
    }

    /// How the clip going out and the clip coming in are seen, `progress` of the way in (0 to
    /// 1).
    pub fn phases(&self, progress: f32) -> (Phase, Phase) {
        let t = progress.clamp(0.0, 1.0);
        let along = self.ease.apply(t);
        // Highest in the middle, nothing at either end.
        let middle = (PI * t).sin();
        let travel = self.from.travel();
        let (mut out, mut coming) = (Phase::FULL, Phase::FULL);

        // A step of `share` of the frame along `travel`, as a transform.
        let moved = |share: f32| Transform {
            x: travel[0] * share,
            // A transform's y goes down.
            y: -travel[1] * share,
            ..Transform::IDENTITY
        };
        let scaled = |scale: f32| Transform {
            scale_x: scale,
            scale_y: scale,
            ..Transform::IDENTITY
        };
        match self.motion {
            Motion::None => {}
            Motion::Slide => coming.motion = moved(along - 1.0),
            Motion::Push => {
                coming.motion = moved(along - 1.0);
                out.motion = moved(along);
            }
            Motion::ZoomIn => {
                out.motion = scaled(1.0 + along);
                coming.motion = scaled(0.6 + 0.4 * along);
            }
            Motion::ZoomOut => {
                out.motion = scaled(1.0 - 0.4 * along);
                coming.motion = scaled(1.6 - 0.6 * along);
            }
            Motion::Spin => {
                let shrink = 1.0 - 0.3 * middle;
                out.motion = Transform {
                    rotation: 180.0 * along,
                    ..scaled(shrink)
                };
                coming.motion = Transform {
                    rotation: -180.0 * (1.0 - along),
                    ..scaled(shrink)
                };
            }
        }

        if self.dissolve {
            coming.reveal.fade = along;
        }
        if self.shape != Shape::None {
            coming.reveal.mask = Some(Mask {
                shape: self.shape,
                travel,
                progress: along,
                softness: self.softness,
            });
        }
        if let Some(color) = self.dip.color() {
            // The old picture goes all the way to the colour by the middle; the new one comes
            // out of it from there.
            out.reveal.wash = Some(Wash {
                color,
                amount: (2.0 * along).min(1.0),
            });
            coming.reveal.wash = Some(Wash {
                color,
                amount: (2.0 - 2.0 * along).min(1.0),
            });
            if along < 0.5 {
                coming.reveal.fade = 0.0;
            }
        }
        if self.flash > 0.0 {
            let flash = self.flash * middle;
            for phase in [&mut out, &mut coming] {
                let washed = phase.reveal.wash.map_or(0.0, |wash| wash.amount);
                // Whichever is stronger.
                if flash > washed {
                    phase.reveal.wash = Some(Wash {
                        color: [1.0; 3],
                        amount: flash,
                    });
                }
            }
        }
        out.blur = self.blur * middle;
        coming.blur = self.blur * middle;
        (out, coming)
    }

    /// As kept in a file.
    pub fn value(&self) -> Value {
        json!({
            "motion": self.motion.key(),
            "shape": self.shape.key(),
            "from": self.from.key(),
            "softness": self.softness,
            "dissolve": self.dissolve,
            "dip": self.dip.key(),
            "flash": self.flash,
            "blur": self.blur,
            "ease": self.ease.key(),
        })
    }

    /// A recipe as kept in a file; what is missing or unknown is as in a dissolve, and a
    /// setting out of range is brought within it.
    pub fn from_value(value: &Value) -> Self {
        let word = |name: &str| value.get(name).and_then(Value::as_str).unwrap_or("");
        let number = |name: &str, most: f32| {
            value
                .get(name)
                .and_then(Value::as_f64)
                .map_or(0.0, |number| number as f32)
                .clamp(0.0, most)
        };
        fn find<T: Copy>(all: &[T], key: fn(T) -> &'static str, word: &str, default: T) -> T {
            all.iter().copied().find(|one| key(*one) == word).unwrap_or(default)
        }
        Recipe {
            motion: find(&Motion::ALL, Motion::key, word("motion"), Motion::None),
            shape: find(&Shape::ALL, Shape::key, word("shape"), Shape::None),
            from: find(&Side::ALL, Side::key, word("from"), Side::Left),
            softness: number("softness", 1.0),
            dissolve: value.get("dissolve").and_then(Value::as_bool).unwrap_or(false),
            dip: find(&Dip::ALL, Dip::key, word("dip"), Dip::None),
            flash: number("flash", 1.0),
            blur: number("blur", MOST_BLUR),
            ease: find(&Ease::ALL, Ease::key, word("ease"), Ease::Linear),
        }
    }

    /// The recipe of a way in as files kept it before there were recipes, by its name there.
    pub(crate) fn from_old_key(key: &str) -> Option<Self> {
        let wipe = |from| Recipe {
            shape: Shape::Wipe,
            from,
            ..Self::CUT
        };
        match key {
            "dissolve" => Some(Self::DISSOLVE),
            "wipe_left" => Some(wipe(Side::Left)),
            "wipe_right" => Some(wipe(Side::Right)),
            "wipe_top" => Some(wipe(Side::Top)),
            "wipe_bottom" => Some(wipe(Side::Bottom)),
            _ => None,
        }
    }

    /// The transition type OpenTimelineIO names: a dissolve is SMPTE's; the rest are ours.
    pub(crate) fn otio_type(&self) -> &'static str {
        if *self == Self::DISSOLVE {
            "SMPTE_Dissolve"
        } else {
            "Custom_Transition"
        }
    }
}

/// A way in offered by name, in a group of its kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    pub name: &'static str,
    pub group: &'static str,
    pub recipe: Recipe,
}

/// The groups the built-in ways in come in, in the order they are offered.
pub const GROUPS: [&str; 6] = ["Dissolves", "Slides and pushes", "Zooms", "Spins", "Shapes", "Blurs and flashes"];

/// Every built-in way in, made once.
pub fn presets() -> &'static [Preset] {
    static PRESETS: LazyLock<Vec<Preset>> = LazyLock::new(built_in);
    &PRESETS
}

fn built_in() -> Vec<Preset> {
    let preset = |name, group, recipe| Preset {
        name,
        group,
        recipe,
    };
    let dissolve = Recipe::DISSOLVE;
    let cut = Recipe::CUT;
    let sides = [
        (Side::Left, "left"),
        (Side::Right, "right"),
        (Side::Top, "top"),
        (Side::Bottom, "bottom"),
    ];
    let mut all = vec![
        preset("Cross dissolve", "Dissolves", dissolve),
        preset(
            "Smooth dissolve",
            "Dissolves",
            Recipe {
                ease: Ease::InOut,
                ..dissolve
            },
        ),
        preset(
            "Dip to black",
            "Dissolves",
            Recipe {
                dip: Dip::Black,
                ..cut
            },
        ),
        preset(
            "Dip to white",
            "Dissolves",
            Recipe {
                dip: Dip::White,
                ..cut
            },
        ),
    ];
    // Names put together here live as long as the program: the list is made once.
    let named = |words: String| -> &'static str { Box::leak(words.into_boxed_str()) };
    for (motion, verb) in [(Motion::Slide, "Slide"), (Motion::Push, "Push")] {
        for (side, word) in sides {
            all.push(preset(
                named(format!("{verb} from {word}")),
                "Slides and pushes",
                Recipe {
                    motion,
                    from: side,
                    ease: Ease::InOut,
                    ..cut
                },
            ));
        }
    }
    for (side, word) in sides {
        all.push(preset(
            named(format!("Whip from {word}")),
            "Slides and pushes",
            Recipe {
                motion: Motion::Push,
                from: side,
                blur: MOST_BLUR,
                ease: Ease::InOut,
                ..cut
            },
        ));
    }
    let zoom = |motion| Recipe {
        motion,
        ease: Ease::InOut,
        ..dissolve
    };
    all.extend([
        preset("Zoom in", "Zooms", zoom(Motion::ZoomIn)),
        preset("Zoom out", "Zooms", zoom(Motion::ZoomOut)),
        preset(
            "Zoom in, blurred",
            "Zooms",
            Recipe {
                blur: 1.5,
                ..zoom(Motion::ZoomIn)
            },
        ),
        preset(
            "Zoom out, flash",
            "Zooms",
            Recipe {
                flash: 0.8,
                ..zoom(Motion::ZoomOut)
            },
        ),
        preset("Spin", "Spins", zoom(Motion::Spin)),
        preset(
            "Spin, blurred",
            "Spins",
            Recipe {
                blur: 1.5,
                ..zoom(Motion::Spin)
            },
        ),
    ]);
    for (side, word) in sides {
        all.push(preset(
            named(format!("Wipe from {word}")),
            "Shapes",
            Recipe {
                shape: Shape::Wipe,
                from: side,
                ..cut
            },
        ));
    }
    let shape = |shape, from, softness| Recipe {
        shape,
        from,
        softness,
        ease: Ease::InOut,
        ..cut
    };
    all.extend([
        preset("Soft wipe from left", "Shapes", shape(Shape::Wipe, Side::Left, 0.3)),
        preset("Soft wipe from right", "Shapes", shape(Shape::Wipe, Side::Right, 0.3)),
        preset("Circle", "Shapes", shape(Shape::Iris, Side::Left, 0.05)),
        preset("Clock", "Shapes", shape(Shape::Clock, Side::Left, 0.02)),
        preset("Blinds across", "Shapes", shape(Shape::Blinds, Side::Top, 0.1)),
        preset("Blinds down", "Shapes", shape(Shape::Blinds, Side::Left, 0.1)),
        preset("Diamond", "Shapes", shape(Shape::Diamond, Side::Left, 0.05)),
        preset("Barn doors", "Shapes", shape(Shape::BarnDoors, Side::Left, 0.05)),
        preset("Barn doors, up and down", "Shapes", shape(Shape::BarnDoors, Side::Top, 0.05)),
        preset(
            "Blur dissolve",
            "Blurs and flashes",
            Recipe {
                blur: 1.5,
                ..dissolve
            },
        ),
        preset(
            "Flash",
            "Blurs and flashes",
            Recipe {
                flash: 1.0,
                ..dissolve
            },
        ),
        preset(
            "Soft flash",
            "Blurs and flashes",
            Recipe {
                flash: 0.5,
                blur: 0.8,
                ease: Ease::InOut,
                ..dissolve
            },
        ),
    ]);
    all
}

/// A clip's way in: how, and over how many timeline frames from its start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transition {
    pub recipe: Recipe,
    pub duration: i64,
    /// A crossfade: the two clips were pushed into each other this far. The clip before ends
    /// where this one starts, but gave up as many frames of its own to the way in, which it gets
    /// back once they are pulled apart; and their sound fades from one to the other.
    pub overlap: bool,
}

/// How one of the two clips of a way in is seen at a frame of it, beyond its own transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Phase {
    pub reveal: Reveal,
    /// Moves its picture in the frame, after its own transform has placed it.
    pub motion: Transform,
    /// Blur on top of its own, in a clip's blur's units.
    pub blur: f32,
}

impl Phase {
    /// As it is outside a way in.
    pub const FULL: Phase = Phase {
        reveal: Reveal::FULL,
        motion: Transform::IDENTITY,
        blur: 0.0,
    };
}

/// How much of a picture is seen at a frame, beyond its transform: all of it, save during a
/// transition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reveal {
    /// Its opacity is multiplied by this.
    pub fade: f32,
    /// Only part of the frame shows it.
    pub mask: Option<Mask>,
    /// Its colours go this far towards one.
    pub wash: Option<Wash>,
}

/// The part of the frame a picture shows in during a way in: `shape` grown `progress` of the
/// way, with an edge `softness` wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mask {
    pub shape: Shape,
    /// The way a one-way shape travels, in the frame's units (see [`Side::travel`]).
    pub travel: [f32; 2],
    pub progress: f32,
    pub softness: f32,
}

impl Mask {
    /// How much of the picture shows at `point` of the frame (-1 to 1 across it, y up), 0 to
    /// 1, in a frame `aspect` times as wide as it is high. The viewer's shader works it the
    /// same way.
    pub fn seen(&self, [x, y]: [f32; 2], aspect: f32) -> f32 {
        let along = self.travel[0] * x + self.travel[1] * y;
        // When each point is reached, 0 first to 1 last.
        let reached = match self.shape {
            Shape::None => 0.0,
            Shape::Wipe => (along + 1.0) / 2.0,
            Shape::Iris => {
                (x * x * aspect * aspect + y * y).sqrt() / (aspect * aspect + 1.0).sqrt()
            }
            Shape::Clock => (x * aspect).atan2(y).rem_euclid(TAU) / TAU,
            Shape::Blinds => ((along + 1.0) / 2.0 * BLINDS).fract(),
            Shape::Diamond => (x.abs() + y.abs()) / 2.0,
            Shape::BarnDoors => along.abs(),
        };
        let soft = self.softness.max(1e-3);
        ((self.progress * (1.0 + soft) - reached) / soft).clamp(0.0, 1.0)
    }
}

/// A colour a picture's own go towards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wash {
    /// Red, green and blue, 0 to 1.
    pub color: [f32; 3],
    /// 0 none of it to 1 all of it.
    pub amount: f32,
}

impl Reveal {
    /// All of it.
    pub const FULL: Reveal = Reveal {
        fade: 1.0,
        mask: None,
        wash: None,
    };

    pub fn is_full(&self) -> bool {
        *self == Self::FULL
    }

    /// How much of the picture the point of the frame `point` (-1 to 1 across it, y up) shows,
    /// 0 to 1, leaving its fade aside.
    pub fn seen(&self, point: [f32; 2], aspect: f32) -> f32 {
        self.mask.map_or(1.0, |mask| mask.seen(point, aspect))
    }

    /// A picture inside a nested project, revealed as `self` there, as seen through the clip
    /// that plays the project, revealed as `outer`. Fades multiply; the outer shape and wash
    /// win.
    pub fn within(&self, outer: &Reveal) -> Reveal {
        Reveal {
            fade: self.fade * outer.fade,
            mask: outer.mask.or(self.mask),
            wash: outer.wash.or(self.wash),
        }
    }
}

/// How far a clip with `transition` is in, `offset` frames from its start: from just after 0
/// on its first frame to just before 1 on the transition's last.
pub(crate) fn progress(transition: &Transition, offset: i64) -> f32 {
    (offset + 1) as f32 / (transition.duration + 1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() < 1e-4
    }

    fn coming(recipe: Recipe, progress: f32) -> Phase {
        recipe.phases(progress).1
    }

    #[test]
    fn a_wipe_from_the_left_shows_more_of_the_frame_as_it_goes() {
        let wipe = Recipe::from_old_key("wipe_left").unwrap();
        let shown = |progress, point| coming(wipe, progress).reveal.seen(point, 16.0 / 9.0);
        assert_eq!(shown(0.0, [-0.99, 0.0]), 0.0);
        assert_eq!(shown(0.5, [-0.5, 0.0]), 1.0);
        assert_eq!(shown(0.5, [0.5, 0.0]), 0.0);
        assert_eq!(shown(1.0, [0.99, 0.5]), 1.0);
        // From the top: the top of the frame (y up) shows first.
        let top = Recipe::from_old_key("wipe_top").unwrap();
        let reveal = coming(top, 0.25).reveal;
        assert_eq!(reveal.seen([0.0, 0.9], 1.0), 1.0);
        assert_eq!(reveal.seen([0.0, 0.0], 1.0), 0.0);
        // Neither moves nor fades.
        assert_eq!(reveal.fade, 1.0);
        assert_eq!(coming(top, 0.25).motion, Transform::IDENTITY);
    }

    #[test]
    fn a_dissolve_fades_in() {
        assert_eq!(coming(Recipe::DISSOLVE, 0.25).reveal.fade, 0.25);
        let transition = Transition {
            recipe: Recipe::DISSOLVE,
            duration: 3,
            overlap: false,
        };
        assert_eq!(progress(&transition, 0), 0.25);
        assert_eq!(progress(&transition, 2), 0.75);
        let wiped = coming(Recipe::from_old_key("wipe_left").unwrap(), 0.5).reveal;
        let nested = Reveal {
            fade: 0.5,
            ..Reveal::FULL
        }
        .within(&wiped);
        assert_eq!(nested.fade, 0.5);
        assert!(nested.mask.is_some());
    }

    #[test]
    fn a_push_moves_both_pictures_the_same_way() {
        let push = Recipe {
            motion: Motion::Push,
            from: Side::Right,
            ..Recipe::CUT
        };
        let (out, coming) = push.phases(0.25);
        // Coming from the right: the new picture starts a frame to the right, and both travel
        // left.
        assert!(near(coming.motion.x, 0.75));
        assert!(near(out.motion.x, -0.25));
        assert!(near(out.motion.y, 0.0));
        // From the bottom: they travel up, which is a transform's negative y.
        let up = Recipe {
            from: Side::Bottom,
            ..push
        };
        assert!(near(up.phases(0.5).0.motion.y, -0.5));
        // A slide leaves the old picture where it is.
        let slide = Recipe {
            motion: Motion::Slide,
            ..push
        };
        assert_eq!(slide.phases(0.5).0.motion, Transform::IDENTITY);
    }

    #[test]
    fn a_dip_goes_through_its_colour_in_the_middle() {
        let dip = Recipe {
            dip: Dip::Black,
            ..Recipe::CUT
        };
        let (out, coming) = dip.phases(0.25);
        assert!(near(out.reveal.wash.unwrap().amount, 0.5));
        assert_eq!(coming.reveal.fade, 0.0);
        let (out, coming) = dip.phases(0.75);
        assert_eq!(out.reveal.wash.unwrap().amount, 1.0);
        assert_eq!(coming.reveal.fade, 1.0);
        assert!(near(coming.reveal.wash.unwrap().amount, 0.5));
        assert_eq!(coming.reveal.wash.unwrap().color, [0.0; 3]);
    }

    #[test]
    fn blur_and_flash_are_strongest_in_the_middle() {
        let flash = Recipe {
            flash: 1.0,
            blur: 2.0,
            ..Recipe::DISSOLVE
        };
        let (out, coming) = flash.phases(0.5);
        assert!(near(out.blur, 2.0) && near(coming.blur, 2.0));
        assert!(near(coming.reveal.wash.unwrap().amount, 1.0));
        let (out, _) = flash.phases(0.0);
        assert!(near(out.blur, 0.0));
    }

    #[test]
    fn shapes_open_from_where_they_should() {
        let mask = |shape, progress| Mask {
            shape,
            travel: Side::Left.travel(),
            progress,
            softness: 0.0,
        };
        // A circle from the middle out.
        let iris = mask(Shape::Iris, 0.2);
        assert_eq!(iris.seen([0.0, 0.0], 1.0), 1.0);
        assert_eq!(iris.seen([0.9, 0.9], 1.0), 0.0);
        // A clock hand from twelve, clockwise: the right before the left.
        let clock = mask(Shape::Clock, 0.3);
        assert_eq!(clock.seen([0.5, 0.0], 1.0), 1.0);
        assert_eq!(clock.seen([-0.5, 0.0], 1.0), 0.0);
        // Doors from the middle out to the sides.
        let doors = mask(Shape::BarnDoors, 0.3);
        assert_eq!(doors.seen([0.1, 0.9], 1.0), 1.0);
        assert_eq!(doors.seen([0.9, 0.0], 1.0), 0.0);
        // Every shape has covered the whole frame by the end.
        for shape in Shape::ALL {
            for point in [[-1.0, -1.0], [1.0, 1.0], [0.0, 0.0], [0.3, -0.7]] {
                assert_eq!(mask(shape, 1.0).seen(point, 16.0 / 9.0), 1.0, "{shape:?}");
            }
        }
        // A soft edge fades in between.
        let soft = Mask {
            softness: 0.5,
            ..mask(Shape::Wipe, 0.5)
        };
        let edge = soft.seen([0.0, 0.0], 1.0);
        assert!(edge > 0.0 && edge < 1.0);
    }

    #[test]
    fn recipes_come_back_from_their_file_form_and_presets_are_named() {
        let presets = presets();
        assert!(presets.len() >= 35);
        for preset in presets {
            assert!(preset.recipe.is_valid(), "{}", preset.name);
            assert!(GROUPS.contains(&preset.group), "{}", preset.group);
            assert_eq!(Recipe::from_value(&preset.recipe.value()), preset.recipe);
            assert_eq!(preset.recipe.name(), preset.name);
        }
        let mut names: Vec<_> = presets.iter().map(|preset| preset.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), presets.len(), "names are told apart");
        let custom = Recipe {
            blur: 0.3,
            ..Recipe::DISSOLVE
        };
        assert_eq!(custom.name(), "Custom");
        // Out of range, brought back in.
        let wild = Recipe::from_value(&json!({ "blur": 99.0, "softness": -1.0 }));
        assert!(wild.is_valid());
    }
}
