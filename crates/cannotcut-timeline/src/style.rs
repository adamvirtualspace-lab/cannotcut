//! How a clip's picture is set off from what is under it: a shadow falling from it, a line
//! round its outside, a line just inside its edge, and a shadow falling inside it. Each follows
//! the picture's shape: the letters of words, or a picture's own transparency; otherwise its
//! rectangle, as placed. Words can have a backdrop too: a box behind all of them.
//!
//! Sizes are shares of the frame's height, so a film looks the same at any size. Directions are
//! the way a shadow falls, in degrees clockwise from straight right on screen: 90 is down.

use serde_json::{Value, json};

use crate::model::ClipId;
use crate::transform::Keyed;

/// Where a shadow's direction comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aim {
    /// Its own angle.
    Own,
    /// The project's light (see `Timeline::light`), so every shadow that follows it falls the
    /// same way.
    Light,
    /// The way another clip's drop shadow falls.
    Clip(ClipId),
}

/// A shadow: falling from the picture (a drop shadow), or inside its edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub on: bool,
    /// Red, green and blue.
    pub color: [u8; 3],
    /// 0 unseen to 1 solid.
    pub opacity: f32,
    /// How far it falls from the picture.
    pub distance: f32,
    /// How much bigger than the picture's shape it is: for a shadow inside, how far in from
    /// the edge it reaches.
    pub radius: f32,
    /// How soft its edge is.
    pub blur: f32,
    /// The way it falls, when `aim` is its own.
    pub angle: f32,
    pub aim: Aim,
}

/// A line along the picture's edge: outside it, or just inside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub on: bool,
    pub color: [u8; 3],
    pub opacity: f32,
    pub width: f32,
}

/// A box behind words, as large as they are and some room round them. Its sizes are shares of
/// the height of a line, so they suit words of any size. Pictures and shapes have none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    pub on: bool,
    pub color: [u8; 3],
    pub opacity: f32,
    /// The room left and right of the words.
    pub side: f32,
    /// The room above and below them.
    pub top: f32,
    /// How round its corners are: at 1, one of a single line has round ends. More lines do not
    /// make them rounder.
    pub round: f32,
}

/// Everything that sets a clip's picture off from what is under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub shadow: Shadow,
    pub outline: Line,
    pub inner_line: Line,
    pub inner_shadow: Shadow,
    pub backdrop: Backdrop,
}

/// The longest a shadow falls, as a share of the frame's height.
pub const MOST_DISTANCE: f32 = 0.5;
/// The most a shadow grows, and the softest its edge goes.
pub const MOST_RADIUS: f32 = 0.2;
pub const MOST_BLUR: f32 = 0.2;
/// The widest a line goes.
pub const MOST_WIDTH: f32 = 0.05;
/// The most room a backdrop leaves round the words, in heights of a line.
pub const MOST_ROOM: f32 = 2.0;

impl Shadow {
    /// Off; down and to the right, soft and black when turned on.
    pub const NONE: Shadow = Shadow {
        on: false,
        color: [0, 0, 0],
        opacity: 0.6,
        distance: 0.02,
        radius: 0.0,
        blur: 0.02,
        angle: 45.0,
        aim: Aim::Light,
    };
}

impl Line {
    /// Off; thin and black when turned on.
    pub const NONE: Line = Line {
        on: false,
        color: [0, 0, 0],
        opacity: 1.0,
        width: 0.004,
    };
}

impl Backdrop {
    /// Off; dark, nearly solid and a little round when turned on.
    pub const NONE: Backdrop = Backdrop {
        on: false,
        color: [16, 20, 30],
        opacity: 0.85,
        side: 0.5,
        top: 0.2,
        round: 0.35,
    };
}

impl Default for Style {
    fn default() -> Self {
        Self::NONE
    }
}

impl Style {
    /// Nothing on.
    pub const NONE: Style = Style {
        shadow: Shadow::NONE,
        outline: Line::NONE,
        inner_line: Line {
            color: [255, 255, 255],
            ..Line::NONE
        },
        inner_shadow: Shadow {
            distance: 0.01,
            ..Shadow::NONE
        },
        backdrop: Backdrop::NONE,
    };

    /// Whether any of it is on.
    pub fn is_on(&self) -> bool {
        self.has_edges() || self.backdrop.on
    }

    /// Whether any shadow or line is on: what follows the picture's edge.
    pub fn has_edges(&self) -> bool {
        self.shadow.on || self.outline.on || self.inner_line.on || self.inner_shadow.on
    }

    /// Whether every setting is within its range.
    pub fn is_valid(&self) -> bool {
        StyleProperty::ALL
            .iter()
            .all(|property| property.allows(property.of(self)))
    }

    /// As kept in a file. A shadow following another clip names that clip's place in its
    /// project (see `Timeline::to_otio`).
    pub fn value(&self) -> Value {
        let shadow = |shadow: &Shadow| {
            let aim = match shadow.aim {
                Aim::Own => json!("own"),
                Aim::Light => json!("light"),
                Aim::Clip(clip) => json!({ "clip": clip.0 }),
            };
            json!({
                "on": shadow.on,
                "color": shadow.color,
                "opacity": shadow.opacity,
                "distance": shadow.distance,
                "radius": shadow.radius,
                "blur": shadow.blur,
                "angle": shadow.angle,
                "aim": aim,
            })
        };
        let line = |line: &Line| {
            json!({ "on": line.on, "color": line.color, "opacity": line.opacity, "width": line.width })
        };
        json!({
            "shadow": shadow(&self.shadow),
            "outline": line(&self.outline),
            "inner_line": line(&self.inner_line),
            "inner_shadow": shadow(&self.inner_shadow),
            "backdrop": {
                "on": self.backdrop.on,
                "color": self.backdrop.color,
                "opacity": self.backdrop.opacity,
                "side": self.backdrop.side,
                "top": self.backdrop.top,
                "round": self.backdrop.round,
            },
        })
    }

    /// A style as kept in a file; what is missing is as it starts, and what is out of range is
    /// brought within it.
    pub fn from_value(value: &Value) -> Self {
        let number = |value: &Value, name: &str, start: f32| {
            value
                .get(name)
                .and_then(Value::as_f64)
                .map_or(start, |number| number as f32)
        };
        let color = |value: &Value, start: [u8; 3]| {
            let kept = value.get("color").and_then(Value::as_array);
            let mut color = start;
            for (channel, kept) in color.iter_mut().zip(kept.into_iter().flatten()) {
                if let Some(kept) = kept.as_u64() {
                    *channel = kept.min(255) as u8;
                }
            }
            color
        };
        let on = |value: &Value| value.get("on").and_then(Value::as_bool).unwrap_or(false);
        let shadow = |value: Option<&Value>, start: Shadow| {
            let Some(value) = value else {
                return start;
            };
            let aim = match value.get("aim") {
                Some(Value::String(word)) if word == "own" => Aim::Own,
                Some(Value::Object(clip)) => clip
                    .get("clip")
                    .and_then(Value::as_u64)
                    .map_or(Aim::Light, |clip| Aim::Clip(ClipId(clip))),
                _ => Aim::Light,
            };
            Shadow {
                on: on(value),
                color: color(value, start.color),
                opacity: number(value, "opacity", start.opacity),
                distance: number(value, "distance", start.distance),
                radius: number(value, "radius", start.radius),
                blur: number(value, "blur", start.blur),
                angle: number(value, "angle", start.angle),
                aim,
            }
        };
        let line = |value: Option<&Value>, start: Line| {
            let Some(value) = value else {
                return start;
            };
            Line {
                on: on(value),
                color: color(value, start.color),
                opacity: number(value, "opacity", start.opacity),
                width: number(value, "width", start.width),
            }
        };
        let backdrop = value.get("backdrop").map_or(Backdrop::NONE, |value| {
            let start = Backdrop::NONE;
            Backdrop {
                on: on(value),
                color: color(value, start.color),
                opacity: number(value, "opacity", start.opacity),
                side: number(value, "side", start.side),
                top: number(value, "top", start.top),
                round: number(value, "round", start.round),
            }
        });
        let mut style = Style {
            shadow: shadow(value.get("shadow"), Style::NONE.shadow),
            outline: line(value.get("outline"), Style::NONE.outline),
            inner_line: line(value.get("inner_line"), Style::NONE.inner_line),
            inner_shadow: shadow(value.get("inner_shadow"), Style::NONE.inner_shadow),
            backdrop,
        };
        for property in StyleProperty::ALL {
            let (low, high) = property.range();
            let kept = property.of(&style);
            property.set(&mut style, if kept.is_finite() { kept.clamp(low, high) } else { low });
        }
        style
    }
}

/// One of the numbers of a [`Style`], each of which has keyframes of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StyleProperty {
    ShadowOpacity,
    ShadowDistance,
    ShadowRadius,
    ShadowBlur,
    ShadowAngle,
    OutlineOpacity,
    OutlineWidth,
    InnerLineOpacity,
    InnerLineWidth,
    InnerShadowOpacity,
    InnerShadowDistance,
    InnerShadowRadius,
    InnerShadowBlur,
    InnerShadowAngle,
    BackdropOpacity,
    BackdropSide,
    BackdropTop,
    BackdropRound,
}

impl StyleProperty {
    pub const ALL: [Self; 18] = [
        Self::ShadowOpacity,
        Self::ShadowDistance,
        Self::ShadowRadius,
        Self::ShadowBlur,
        Self::ShadowAngle,
        Self::OutlineOpacity,
        Self::OutlineWidth,
        Self::InnerLineOpacity,
        Self::InnerLineWidth,
        Self::InnerShadowOpacity,
        Self::InnerShadowDistance,
        Self::InnerShadowRadius,
        Self::InnerShadowBlur,
        Self::InnerShadowAngle,
        Self::BackdropOpacity,
        Self::BackdropSide,
        Self::BackdropTop,
        Self::BackdropRound,
    ];

    fn field(self, style: &mut Style) -> &mut f32 {
        match self {
            Self::ShadowOpacity => &mut style.shadow.opacity,
            Self::ShadowDistance => &mut style.shadow.distance,
            Self::ShadowRadius => &mut style.shadow.radius,
            Self::ShadowBlur => &mut style.shadow.blur,
            Self::ShadowAngle => &mut style.shadow.angle,
            Self::OutlineOpacity => &mut style.outline.opacity,
            Self::OutlineWidth => &mut style.outline.width,
            Self::InnerLineOpacity => &mut style.inner_line.opacity,
            Self::InnerLineWidth => &mut style.inner_line.width,
            Self::InnerShadowOpacity => &mut style.inner_shadow.opacity,
            Self::InnerShadowDistance => &mut style.inner_shadow.distance,
            Self::InnerShadowRadius => &mut style.inner_shadow.radius,
            Self::InnerShadowBlur => &mut style.inner_shadow.blur,
            Self::InnerShadowAngle => &mut style.inner_shadow.angle,
            Self::BackdropOpacity => &mut style.backdrop.opacity,
            Self::BackdropSide => &mut style.backdrop.side,
            Self::BackdropTop => &mut style.backdrop.top,
            Self::BackdropRound => &mut style.backdrop.round,
        }
    }

    pub fn of(self, style: &Style) -> f32 {
        let mut copy = *style;
        *self.field(&mut copy)
    }

    pub fn set(self, style: &mut Style, value: f32) {
        *self.field(style) = value;
    }

    /// The lowest and highest it goes.
    pub fn range(self) -> (f32, f32) {
        match self {
            Self::ShadowOpacity
            | Self::OutlineOpacity
            | Self::InnerLineOpacity
            | Self::InnerShadowOpacity
            | Self::BackdropOpacity
            | Self::BackdropRound => (0.0, 1.0),
            Self::BackdropSide | Self::BackdropTop => (0.0, MOST_ROOM),
            Self::ShadowDistance | Self::InnerShadowDistance => (0.0, MOST_DISTANCE),
            Self::ShadowRadius | Self::InnerShadowRadius => (0.0, MOST_RADIUS),
            Self::ShadowBlur | Self::InnerShadowBlur => (0.0, MOST_BLUR),
            Self::ShadowAngle | Self::InnerShadowAngle => (-180.0, 180.0),
            Self::OutlineWidth | Self::InnerLineWidth => (0.0, MOST_WIDTH),
        }
    }

    pub fn allows(self, value: f32) -> bool {
        let (low, high) = self.range();
        value.is_finite() && (low..=high).contains(&value)
    }

    /// Its name in a project file.
    pub fn name(self) -> &'static str {
        match self {
            Self::ShadowOpacity => "shadow_opacity",
            Self::ShadowDistance => "shadow_distance",
            Self::ShadowRadius => "shadow_radius",
            Self::ShadowBlur => "shadow_blur",
            Self::ShadowAngle => "shadow_angle",
            Self::OutlineOpacity => "outline_opacity",
            Self::OutlineWidth => "outline_width",
            Self::InnerLineOpacity => "inner_line_opacity",
            Self::InnerLineWidth => "inner_line_width",
            Self::InnerShadowOpacity => "inner_shadow_opacity",
            Self::InnerShadowDistance => "inner_shadow_distance",
            Self::InnerShadowRadius => "inner_shadow_radius",
            Self::InnerShadowBlur => "inner_shadow_blur",
            Self::InnerShadowAngle => "inner_shadow_angle",
            Self::BackdropOpacity => "backdrop_opacity",
            Self::BackdropSide => "backdrop_side",
            Self::BackdropTop => "backdrop_top",
            Self::BackdropRound => "backdrop_round",
        }
    }
}

impl Keyed for StyleProperty {
    const EVERY: &'static [Self] = &StyleProperty::ALL;

    fn place(self) -> usize {
        self as usize
    }

    fn key_name(self) -> &'static str {
        self.name()
    }

    fn takes(self, value: f32) -> bool {
        self.allows(value)
    }
}

/// A style as drawn at one frame: its numbers as their keyframes have them, and each shadow's
/// direction worked out, in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drawn {
    pub style: Style,
    pub shadow_angle: f32,
    pub inner_shadow_angle: f32,
    /// What the picture leaves see-through is seen through (see `Clip::transparency`).
    pub see_through: bool,
    /// Where in the picture is read what is seen at a point of it, when its shake is taken out
    /// (see `Steady::at`); each point's own place otherwise.
    pub steady: [f32; 6],
}

/// [`Drawn::steady`] of a picture as recorded.
const AS_RECORDED: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

impl Default for Drawn {
    fn default() -> Self {
        Self::NONE
    }
}

impl Drawn {
    pub const NONE: Drawn = Drawn {
        style: Style::NONE,
        shadow_angle: 45.0,
        inner_shadow_angle: 45.0,
        see_through: true,
        steady: AS_RECORDED,
    };

    /// How it is held steady, when it is.
    pub fn steadied(&self) -> Option<[f32; 6]> {
        (self.steady != AS_RECORDED).then_some(self.steady)
    }

    /// Whether it has shadows or lines; a backdrop is a picture of its own, under this one.
    pub fn has_edges(&self) -> bool {
        self.style.has_edges()
    }
}

/// The offset of a shadow falling `distance` at `angle` degrees (clockwise from right, on
/// screen), in the frame's units (-1 to 1 across it, y up), for a frame `aspect` times as
/// wide as high.
pub fn shadow_offset(angle: f32, distance: f32, aspect: f32) -> [f32; 2] {
    let (sin, cos) = angle.to_radians().sin_cos();
    // A distance is a share of the frame's height: two units of it up and down, two units of
    // the width across.
    [2.0 * distance * cos / aspect, -2.0 * distance * sin]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transform::Keyframes;

    #[test]
    fn a_style_comes_back_from_its_file_form() {
        let style = Style {
            shadow: Shadow {
                on: true,
                color: [10, 20, 30],
                angle: -30.0,
                aim: Aim::Clip(ClipId(3)),
                ..Shadow::NONE
            },
            outline: Line {
                on: true,
                width: 0.01,
                ..Line::NONE
            },
            inner_shadow: Shadow {
                on: true,
                aim: Aim::Own,
                ..Style::NONE.inner_shadow
            },
            backdrop: Backdrop { on: true, color: [1, 2, 3], side: 1.25, ..Backdrop::NONE },
            ..Style::NONE
        };
        assert_eq!(Style::from_value(&style.value()), style);
        assert!(style.is_valid() && style.is_on());
        assert!(!Style::NONE.is_on());
        // Out of range comes back within it.
        let wild = Style::from_value(&json!({ "outline": { "on": true, "width": 9.0 } }));
        assert_eq!(wild.outline.width, MOST_WIDTH);
        // A file from before there were backdrops has none.
        assert_eq!(wild.backdrop, Backdrop::NONE);
        let boxed = Style { backdrop: style.backdrop, ..Style::NONE };
        assert!(boxed.is_on() && !boxed.has_edges());
        let mut keys = Keyframes::<StyleProperty>::default();
        keys.put(StyleProperty::ShadowAngle, 10, 90.0);
        keys.put(StyleProperty::ShadowAngle, 20, 0.0);
        assert_eq!(keys.value_at(StyleProperty::ShadowAngle, 15), Some(45.0));
        assert_eq!(Keyframes::<StyleProperty>::from_value(&keys.value()), keys);
        keys.put(StyleProperty::OutlineWidth, 0, 1.0);
        assert!(!keys.is_valid());
    }

    #[test]
    fn a_shadow_falls_the_way_it_points() {
        // Down: y goes up in the frame's units, so down is negative.
        let down = shadow_offset(90.0, 0.25, 16.0 / 9.0);
        assert!(down[0].abs() < 1e-6 && (down[1] + 0.5).abs() < 1e-6);
        let right = shadow_offset(0.0, 0.25, 2.0);
        assert!((right[0] - 0.25).abs() < 1e-6);
    }
}
