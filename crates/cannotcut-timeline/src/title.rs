//! Text clips: words laid over the picture, made by the editor rather than read from a file.

use serde_json::{Value, json};

use crate::highlight::Highlight;

/// The face a title is set in: one of three shipped with the editor, or one installed on the
/// computer, by its name ("Segoe UI Bold").
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum TitleFont {
    #[default]
    Oswald,
    Antonio,
    AntonSc,
    Installed(String),
}

impl TitleFont {
    /// The faces shipped with the editor.
    pub const ALL: [Self; 3] = [Self::Oswald, Self::Antonio, Self::AntonSc];

    /// The face's name, as shown.
    pub fn name(&self) -> &str {
        match self {
            Self::Oswald => "Oswald",
            Self::Antonio => "Antonio",
            Self::AntonSc => "Anton SC",
            Self::Installed(name) => name,
        }
    }

    /// How a project file names the face: a shipped one by a key of its own, an installed one
    /// by its name.
    pub fn key(&self) -> &str {
        match self {
            Self::Oswald => "oswald",
            Self::Antonio => "antonio",
            Self::AntonSc => "anton_sc",
            Self::Installed(name) => name,
        }
    }

    /// The face a project file names: any name not a shipped face's key is taken for an
    /// installed face, kept even on a computer without it.
    pub fn from_key(key: &str) -> Option<Self> {
        let key = key.trim();
        if key.is_empty() {
            return None;
        }
        let shipped = Self::ALL.into_iter().find(|font| font.key() == key);
        Some(shipped.unwrap_or_else(|| Self::Installed(key.to_string())))
    }
}

/// Words to lay over the picture: one line or several, centred in the frame until the clip's
/// transform moves them.
#[derive(Clone, Debug, PartialEq)]
pub struct Title {
    pub text: String,
    pub font: TitleFont,
    /// How tall a line of it is, as a share of the frame's height.
    pub size: f32,
    /// Red, green, blue, and how opaque, 0 to 255.
    pub color: [u8; 4],
    /// The width its lines are kept within, as a share of the frame's: longer ones go on in the
    /// next line. None leaves each line as long as it is written.
    pub wrap: Option<f32>,
    /// A shape drawn in the colour instead of words, which there are none of then.
    pub plate: Option<Plate>,
    /// Its words lighting up as they are spoken.
    pub highlight: Option<Highlight>,
}

/// A shape that hides what is under it, rather than covering it with its colour. What is under
/// it is averaged in square cells, so that nothing smaller than one is left to be read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hide {
    pub way: HideWay,
    /// A cell's side, as a share of the frame's height.
    pub size: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HideWay {
    /// The cells run into each other.
    Blur,
    /// Each cell is one big pixel.
    Pixels,
}

impl Hide {
    /// The smallest and largest cells: never so small that words could be made out.
    pub const SIZES: std::ops::RangeInclusive<f32> = 0.03..=0.2;
    pub const USUAL: f32 = 0.05;

    pub fn new(way: HideWay) -> Self {
        Self { way, size: Self::USUAL }
    }
}

impl HideWay {
    pub const ALL: [Self; 2] = [Self::Blur, Self::Pixels];

    pub fn key(self) -> &'static str {
        match self {
            Self::Blur => "blur",
            Self::Pixels => "pixels",
        }
    }
}

/// A box with rounded corners, in the middle of the frame until the clip's transform moves it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plate {
    /// As shares of the frame's width and height.
    pub width: f32,
    pub height: f32,
    /// How round each corner is, from 0, square, to 1, as round as goes: half the shorter side.
    /// Top left, top right, bottom right, bottom left.
    pub round: [f32; 4],
    /// Hides what is under it; its colour is not seen then.
    pub hides: Option<Hide>,
}

impl Plate {
    /// The smallest and largest its sides can be.
    pub const SIDES: std::ops::RangeInclusive<f32> = 0.005..=1.0;

    /// With everything within what it can be.
    pub fn within(self) -> Self {
        let side = |side: f32| if side.is_finite() { side.clamp(*Self::SIDES.start(), 1.0) } else { 0.3 };
        let round = |round: f32| if round.is_finite() { round.clamp(0.0, 1.0) } else { 0.0 };
        let within = |hide: Hide| {
            let size = if hide.size.is_finite() { hide.size } else { Hide::USUAL };
            Hide { size: size.clamp(*Hide::SIZES.start(), *Hide::SIZES.end()), ..hide }
        };
        Self { width: side(self.width), height: side(self.height), round: self.round.map(round), hides: self.hides.map(within) }
    }

    /// How far a point is from its edge, below nought inside it. The point is from its middle,
    /// y down, in the measure `width` and `height` are given in: pixels, say.
    pub fn distance(&self, [x, y]: [f32; 2], width: f32, height: f32) -> f32 {
        let (half_width, half_height) = (width / 2.0, height / 2.0);
        let corner = match (x < 0.0, y < 0.0) {
            (true, true) => 0,
            (false, true) => 1,
            (false, false) => 2,
            (true, false) => 3,
        };
        let radius = self.round[corner] * half_width.min(half_height);
        let (across, down) = (x.abs() - half_width + radius, y.abs() - half_height + radius);
        across.max(down).min(0.0) + across.max(0.0).hypot(down.max(0.0)) - radius
    }

    fn value(&self) -> Value {
        let mut value = json!({ "width": self.width, "height": self.height, "round": self.round });
        if let Some(hide) = self.hides {
            value["hides"] = json!({ "way": hide.way.key(), "size": hide.size });
        }
        value
    }

    fn from_value(value: &Value) -> Self {
        let number = |value: Option<&Value>, other: f32| {
            value.and_then(Value::as_f64).map_or(other, |value| value as f32)
        };
        let round = value.get("round");
        Self {
            width: number(value.get("width"), 0.3),
            height: number(value.get("height"), 0.3),
            hides: value.get("hides").and_then(|hide| {
                let way = hide.get("way").and_then(Value::as_str)?;
                let way = HideWay::ALL.into_iter().find(|known| known.key() == way)?;
                Some(Hide { way, size: number(hide.get("size"), Hide::USUAL) })
            }),
            round: std::array::from_fn(|corner| number(round.and_then(|round| round.get(corner)), 0.0)),
        }
        .within()
    }
}

impl Title {
    /// The size a title starts at.
    pub const DEFAULT_SIZE: f32 = 0.12;
    /// The smallest and largest sizes it takes.
    pub const SIZES: std::ops::RangeInclusive<f32> = 0.02..=0.5;
    /// The width a new title's lines are kept within.
    pub const DEFAULT_WRAP: f32 = 0.85;
    /// The narrowest and widest that can be.
    pub const WRAPS: std::ops::RangeInclusive<f32> = 0.1..=1.0;

    /// White words of the default size and face, wrapping by themselves.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            font: TitleFont::default(),
            size: Self::DEFAULT_SIZE,
            color: [255, 255, 255, 255],
            wrap: Some(Self::DEFAULT_WRAP),
            plate: None,
            highlight: None,
        }
    }

    /// A shape, white to begin with.
    pub fn shape(plate: Plate) -> Self {
        Self { plate: Some(plate.within()), ..Self::new("") }
    }

    /// A short name for the clip it is on: its first line.
    pub fn label(&self) -> String {
        if let Some(plate) = &self.plate {
            return match plate.hides.map(|hide| hide.way) {
                None => "Shape",
                Some(HideWay::Blur) => "Blur",
                Some(HideWay::Pixels) => "Pixels",
            }
            .to_string();
        }
        let first = self.text.lines().find(|line| !line.trim().is_empty());
        first.unwrap_or("Text").trim().to_string()
    }

    /// As a generator's parameters in a project file.
    pub fn value(&self) -> Value {
        let [red, green, blue, alpha] = self.color;
        let mut value = json!({
            "text": self.text,
            "font": self.font.key(),
            "size": self.size,
            "color": format!("#{red:02x}{green:02x}{blue:02x}{alpha:02x}"),
        });
        if let Some(wrap) = self.wrap {
            value["wrap"] = json!(wrap);
        }
        if let Some(plate) = &self.plate {
            value["shape"] = plate.value();
        }
        if let Some(highlight) = &self.highlight {
            value["highlight"] = highlight.value();
        }
        value
    }

    /// From a generator's parameters; whatever is missing or unusable takes its default.
    pub fn from_value(value: &Value) -> Self {
        let mut title = Self::new(value.get("text").and_then(Value::as_str).unwrap_or_default());
        if let Some(font) = value.get("font").and_then(Value::as_str).and_then(TitleFont::from_key)
        {
            title.font = font;
        }
        if let Some(size) = value.get("size").and_then(Value::as_f64) {
            let size = size as f32;
            if size.is_finite() {
                title.size = size.clamp(*Self::SIZES.start(), *Self::SIZES.end());
            }
        }
        if let Some(color) = value.get("color").and_then(Value::as_str).and_then(parse_color) {
            title.color = color;
        }
        title.plate = value.get("shape").filter(|shape| shape.is_object()).map(Plate::from_value);
        title.highlight = value.get("highlight").filter(|highlight| highlight.is_object()).map(Highlight::from_value);
        // Files from before titles wrapped keep their lines as they are written.
        title.wrap = value
            .get("wrap")
            .and_then(Value::as_f64)
            .map(|wrap| wrap as f32)
            .filter(|wrap| wrap.is_finite())
            .map(|wrap| wrap.clamp(*Self::WRAPS.start(), *Self::WRAPS.end()));
        title
    }
}

/// `#rrggbb` or `#rrggbbaa`.
pub(crate) fn parse_color(text: &str) -> Option<[u8; 4]> {
    let digits = text.strip_prefix('#')?;
    if !matches!(digits.len(), 6 | 8) || !digits.is_ascii() {
        return None;
    }
    let byte = |index: usize| u8::from_str_radix(&digits[index * 2..index * 2 + 2], 16).ok();
    let alpha = if digits.len() == 8 { byte(3)? } else { 255 };
    Some([byte(0)?, byte(1)?, byte(2)?, alpha])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_survives_a_project_file() {
        let title = Title {
            text: "Hello\nthere".to_string(),
            font: TitleFont::AntonSc,
            size: 0.2,
            color: [255, 128, 0, 200],
            wrap: Some(0.6),
            plate: None,
            highlight: None,
        };
        assert_eq!(Title::from_value(&title.value()), title);
        // One that does not wrap says nothing of it, as files did before titles could.
        let unwrapped = Title { wrap: None, ..title };
        assert!(unwrapped.value().get("wrap").is_none());
        assert_eq!(Title::from_value(&unwrapped.value()), unwrapped);
    }

    #[test]
    fn a_shape_survives_a_project_file_and_each_corner_is_its_own() {
        let plate = Plate { width: 0.5, height: 0.25, round: [0.0, 1.0, 0.5, 0.25], hides: Some(Hide { way: HideWay::Pixels, size: 0.125 }) };
        let shape = Title { color: [10, 20, 30, 255], ..Title::shape(plate) };
        assert_eq!(Title::from_value(&shape.value()), shape);
        assert_eq!(shape.label(), "Pixels");
        // 200 by 100: corners are as round as 50 at most.
        let at = |x: f32, y: f32| plate.distance([x, y], 200.0, 100.0);
        assert_eq!(at(0.0, 0.0), -50.0);
        assert_eq!(at(110.0, 0.0), 10.0);
        // The top left is square; the point of the others is cut off, more the rounder.
        assert_eq!(at(-100.0, -50.0), 0.0);
        let (top_right, bottom_right, bottom_left) = (at(100.0, -50.0), at(100.0, 50.0), at(-100.0, 50.0));
        assert!(top_right > bottom_right && bottom_right > bottom_left && bottom_left > 0.0);
        assert!((top_right - 50.0 * (2.0f32.sqrt() - 1.0)).abs() < 0.001);
        let wild = Plate { width: 9.0, height: f32::NAN, round: [-1.0, 2.0, 0.5, 0.0], hides: None }.within();
        assert_eq!((wild.width, wild.height, wild.round), (1.0, 0.3, [0.0, 1.0, 0.5, 0.0]));
    }

    #[test]
    fn what_a_file_gets_wrong_takes_the_default() {
        let read = Title::from_value(&json!({ "text": "x", "font": "", "size": 9.0,
            "color": "red" }));
        assert_eq!(read.font, TitleFont::Oswald);
        assert_eq!(read.size, 0.5);
        assert_eq!(read.color, [255, 255, 255, 255]);
        assert_eq!(parse_color("#00ff00"), Some([0, 255, 0, 255]));
    }

    #[test]
    fn an_installed_face_is_kept_by_its_name() {
        let mut title = Title::new("x");
        title.font = TitleFont::Installed("Segoe UI Bold".to_string());
        assert_eq!(Title::from_value(&title.value()), title);
        assert_eq!(TitleFont::from_key("anton_sc"), Some(TitleFont::AntonSc));
    }

    #[test]
    fn a_title_is_named_by_its_first_line() {
        assert_eq!(Title::new("\n  Big news \nmore").label(), "Big news");
        assert_eq!(Title::new("").label(), "Text");
    }
}
