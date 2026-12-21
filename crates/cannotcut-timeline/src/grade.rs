//! A clip's look: its colour and its filters. The basics (brightness, contrast, saturation,
//! warmth, tint) work on the picture's own Y'CbCr values: luma and chroma 0 to 1, chroma
//! centred on a half. The rest works on its gamma-encoded RGB, in this order: exposure, the
//! tones (shadows, midtones, highlights, whites, blacks), hue, vibrance and each colour band's
//! hue, saturation and lightness, the lift, gamma and gain wheels, and last the curves. Then
//! the filters: blur, sharpen, vignette. The viewer draws it on the GPU and an export on the
//! CPU, both from the sums here.

use std::f32::consts::TAU;

use serde_json::{Value, json};

/// The most points a curve has, its two ends among them.
pub const MOST_POINTS: usize = 8;

/// A tone curve: what each value (0 to 1) becomes, through points in order of what they take,
/// the first taking 0 and the last 1, joined smoothly without overshooting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Curve {
    points: [[f32; 2]; MOST_POINTS],
    count: u8,
}

impl Curve {
    /// Every value as it is.
    pub const STRAIGHT: Curve = Curve {
        points: [[0.0, 0.0], [1.0, 1.0], [0.0; 2], [0.0; 2], [0.0; 2], [0.0; 2], [0.0; 2], [0.0; 2]],
        count: 2,
    };

    pub fn points(&self) -> &[[f32; 2]] {
        &self.points[..self.count as usize]
    }

    pub fn is_straight(&self) -> bool {
        self.points().iter().all(|[x, y]| (x - y).abs() < 1e-6)
    }

    /// A curve through `points`: kept within 0 to 1, put in order, ends added at 0 and 1 where
    /// missing, points too close together merged; None for more than [`MOST_POINTS`].
    pub fn through(points: &[[f32; 2]]) -> Option<Curve> {
        let mut kept: Vec<[f32; 2]> = points
            .iter()
            .filter(|[x, y]| x.is_finite() && y.is_finite())
            .map(|[x, y]| [x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)])
            .collect();
        kept.sort_by(|a, b| a[0].total_cmp(&b[0]));
        kept.dedup_by(|later, earlier| (later[0] - earlier[0]).abs() < 0.01);
        if kept.first().is_none_or(|first| first[0] > 0.0) {
            kept.insert(0, [0.0, 0.0]);
        }
        if kept.last().is_none_or(|last| last[0] < 1.0) {
            kept.push([1.0, 1.0]);
        }
        kept[0][0] = 0.0;
        let last = kept.len() - 1;
        kept[last][0] = 1.0;
        if kept.len() > MOST_POINTS {
            return None;
        }
        let mut curve = Curve {
            points: [[0.0; 2]; MOST_POINTS],
            count: kept.len() as u8,
        };
        curve.points[..kept.len()].copy_from_slice(&kept);
        Some(curve)
    }

    /// The slope the curve leaves each point at: Fritsch and Carlson's, so that between two
    /// points it never goes past either.
    pub fn slopes(&self) -> [f32; MOST_POINTS] {
        let points = self.points();
        let count = points.len();
        let mut slopes = [0.0; MOST_POINTS];
        let secant = |at: usize| {
            let ([x0, y0], [x1, y1]) = (points[at], points[at + 1]);
            (y1 - y0) / (x1 - x0).max(1e-6)
        };
        for (at, slope) in slopes.iter_mut().enumerate().take(count) {
            *slope = match at {
                0 => secant(0),
                _ if at == count - 1 => secant(at - 1),
                _ => {
                    let (before, after) = (secant(at - 1), secant(at));
                    if before * after <= 0.0 {
                        0.0
                    } else {
                        (before + after) / 2.0
                    }
                }
            };
        }
        for at in 0..count - 1 {
            let along = secant(at);
            if along.abs() < 1e-6 {
                slopes[at] = 0.0;
                slopes[at + 1] = 0.0;
                continue;
            }
            let (a, b) = (slopes[at] / along, slopes[at + 1] / along);
            let length = (a * a + b * b).sqrt();
            if length > 3.0 {
                slopes[at] = 3.0 * a / length * along;
                slopes[at + 1] = 3.0 * b / length * along;
            }
        }
        slopes
    }

    /// What `value` (0 to 1) becomes.
    pub fn apply(&self, value: f32) -> f32 {
        self.apply_with(&self.slopes(), value)
    }

    /// [`Self::apply`], given the curve's own [`Self::slopes`]: for many values in a row.
    pub fn apply_with(&self, slopes: &[f32; MOST_POINTS], value: f32) -> f32 {
        let x = value.clamp(0.0, 1.0);
        let points = self.points();
        let at = points
            .windows(2)
            .position(|pair| x <= pair[1][0])
            .unwrap_or(points.len() - 2);
        let ([x0, y0], [x1, y1]) = (points[at], points[at + 1]);
        let width = (x1 - x0).max(1e-6);
        let t = (x - x0) / width;
        let (t2, t3) = (t * t, t * t * t);
        let made = (2.0 * t3 - 3.0 * t2 + 1.0) * y0
            + (t3 - 2.0 * t2 + t) * width * slopes[at]
            + (-2.0 * t3 + 3.0 * t2) * y1
            + (t3 - t2) * width * slopes[at + 1];
        made.clamp(0.0, 1.0)
    }
}

/// A colour wheel: a colour the tones it works on lean towards (`x`, `y` within the unit
/// circle: how far is how much, the angle which hue), and how much lighter or darker they go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wheel {
    pub x: f32,
    pub y: f32,
    /// -1 to 1, 0 as recorded.
    pub level: f32,
}

impl Wheel {
    pub const NEUTRAL: Wheel = Wheel {
        x: 0.0,
        y: 0.0,
        level: 0.0,
    };

    /// How much each of red, green and blue moves by its colour: towards the hue at its angle,
    /// as far as it is from the middle, the three together leaving grey as grey in brightness.
    pub fn tint(&self) -> [f32; 3] {
        let amount = (self.x * self.x + self.y * self.y).sqrt().min(1.0);
        if amount <= 0.0 {
            return [0.0; 3];
        }
        let hue = self.y.atan2(self.x).rem_euclid(TAU) / TAU;
        let [red, green, blue] = hue_color(hue);
        let luma = luma_of([red, green, blue]);
        [red - luma, green - luma, blue - luma].map(|channel| channel * amount)
    }
}

/// The colour bands each have their own hue, saturation and lightness, centred on these hues
/// (in turns): reds, oranges, yellows, greens, aquas, blues, purples, magentas.
pub const BAND_HUES: [f32; 8] = [
    0.0,
    30.0 / 360.0,
    60.0 / 360.0,
    120.0 / 360.0,
    180.0 / 360.0,
    240.0 / 360.0,
    270.0 / 360.0,
    300.0 / 360.0,
];
pub const BAND_NAMES: [&str; 8] = [
    "Reds", "Oranges", "Yellows", "Greens", "Aquas", "Blues", "Purples", "Magentas",
];
/// How far a band's hue goes at full turn, in turns.
const BAND_HUE_REACH: f32 = 30.0 / 360.0;
/// How far a band's lightness and the tones move at full turn.
const BAND_LIGHTNESS_REACH: f32 = 0.3;
const TONE_REACH: f32 = 0.25;
/// How far a wheel's colour and level move what they work on, at full turn.
const WHEEL_COLOR_REACH: f32 = 0.3;
const WHEEL_LEVEL_REACH: f32 = 0.25;

/// How a clip's picture is changed before it is laid over the tracks below. Neutral leaves it
/// as it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grade {
    /// Lighter or darker: -1 to 1, 0 as recorded.
    pub brightness: f32,
    /// How far light and dark are apart: 0 (flat grey) to 2, 1 as recorded.
    pub contrast: f32,
    /// How strong the colours are: 0 (black and white) to 2, 1 as recorded.
    pub saturation: f32,
    /// Warmer (towards orange) or cooler (towards blue): -1 to 1, 0 as recorded.
    pub temperature: f32,
    /// Towards magenta or towards green: -1 to 1, 0 as recorded.
    pub tint: f32,
    /// How soft the picture is: 0 to 1, 0 sharp as recorded.
    pub blur: f32,
    /// How crisp its edges are made: 0 to 1, 0 as recorded.
    pub sharpen: f32,
    /// How dark its corners go: 0 to 1, 0 not at all.
    pub vignette: f32,
    /// Lighter or darker in stops, as by more or less light: -3 to 3, 0 as recorded.
    pub exposure: f32,
    /// Lighter or darker in each range of tones: -1 to 1, 0 as recorded.
    pub shadows: f32,
    pub midtones: f32,
    pub highlights: f32,
    pub whites: f32,
    pub blacks: f32,
    /// Every hue turned this many degrees: -180 to 180.
    pub hue: f32,
    /// The weaker colours made stronger, the strong ones left: -1 to 1.
    pub vibrance: f32,
    /// For each colour band (see [`BAND_NAMES`]): its hue turned, its saturation and its
    /// lightness, each -1 to 1, 0 as recorded.
    pub bands: [[f32; 3]; 8],
    /// Lift, gamma and gain: the dark tones, the middle ones and the light ones.
    pub wheels: [Wheel; 3],
    /// The master curve, then red's, green's and blue's.
    pub curves: [Curve; 4],
}

impl Default for Grade {
    fn default() -> Self {
        Self::NEUTRAL
    }
}

/// How far a full turn of brightness moves luma.
const BRIGHTNESS_REACH: f32 = 0.3;
/// How far a full turn of warmth or tint moves each chroma channel.
const TEMPERATURE_REACH: f32 = 0.08;
const TINT_REACH: f32 = 0.06;
/// The widest blur, as a share of the picture's height (a radius).
const BLUR_REACH: f32 = 0.02;
/// How strongly a full sharpen pushes luma away from its surroundings.
const SHARPEN_REACH: f32 = 1.5;
/// A vignette starts darkening this far out from the middle (1 is an edge's middle), and is
/// at its darkest this far out.
const VIGNETTE_FROM: f32 = 0.35;
const VIGNETTE_TO: f32 = 1.35;

/// Where a setting is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Basic,
    Tone,
    Color,
    Bands,
    Wheels,
    /// Has no sliders: the curves are bent by their points.
    Curves,
    Filters,
}

/// A setting with its name, file key and section, its range and neutral value, and where it is
/// kept.
macro_rules! setting {
    ($name:literal, $key:literal, $section:ident, $min:expr, $max:expr, $neutral:expr, $($field:tt)+) => {
        Setting {
            name: $name,
            key: $key,
            section: Section::$section,
            min: $min,
            max: $max,
            neutral: $neutral,
            field: |grade| &mut grade.$($field)+,
        }
    };
}

impl Grade {
    /// As recorded.
    pub const NEUTRAL: Grade = Grade {
        brightness: 0.0,
        contrast: 1.0,
        saturation: 1.0,
        temperature: 0.0,
        tint: 0.0,
        blur: 0.0,
        sharpen: 0.0,
        vignette: 0.0,
        exposure: 0.0,
        shadows: 0.0,
        midtones: 0.0,
        highlights: 0.0,
        whites: 0.0,
        blacks: 0.0,
        hue: 0.0,
        vibrance: 0.0,
        bands: [[0.0; 3]; 8],
        wheels: [Wheel::NEUTRAL; 3],
        curves: [Curve::STRAIGHT; 4],
    };

    /// As kept in a file: the sliders moved from neutral, by their keys, and the wheels'
    /// colours and the curves' points when any are moved; what is missing reads back as
    /// neutral.
    pub fn value(&self) -> Value {
        let mut settings: serde_json::Map<String, Value> = Self::SETTINGS
            .iter()
            .filter(|setting| setting.get(self) != setting.neutral)
            .map(|setting| {
                let value = (f64::from(setting.get(self)) * 1000.0).round() / 1000.0;
                (setting.key.to_string(), json!(value))
            })
            .collect();
        if self.wheels.iter().any(|wheel| wheel.x != 0.0 || wheel.y != 0.0) {
            let wheels: Vec<Value> = self.wheels.iter().map(|wheel| json!([wheel.x, wheel.y])).collect();
            settings.insert("wheels".to_string(), Value::Array(wheels));
        }
        if self.curves.iter().any(|curve| !curve.is_straight()) {
            let curves: Vec<Value> = self.curves.iter().map(|curve| json!(curve.points())).collect();
            settings.insert("curves".to_string(), Value::Array(curves));
        }
        Value::Object(settings)
    }

    /// Colour as kept in a file (see [`value`](Self::value)); neutral when it does not make
    /// sense.
    pub fn from_value(value: &Value) -> Self {
        let mut grade = Self::NEUTRAL;
        for setting in Self::SETTINGS {
            if let Some(number) = value.get(setting.key).and_then(Value::as_f64) {
                grade = setting.set(&grade, number as f32);
            }
        }
        let pair = |value: &Value| -> Option<[f32; 2]> {
            Some([value.get(0)?.as_f64()? as f32, value.get(1)?.as_f64()? as f32])
        };
        if let Some(wheels) = value.get("wheels").and_then(Value::as_array) {
            for (wheel, kept) in grade.wheels.iter_mut().zip(wheels) {
                if let Some([x, y]) = pair(kept) {
                    let length = x.hypot(y);
                    let shrink = if length > 1.0 { 1.0 / length } else { 1.0 };
                    *wheel = Wheel { x: x * shrink, y: y * shrink, ..*wheel };
                }
            }
        }
        if let Some(curves) = value.get("curves").and_then(Value::as_array) {
            for (curve, kept) in grade.curves.iter_mut().zip(curves) {
                let points: Vec<[f32; 2]> = kept.as_array().into_iter().flatten().filter_map(pair).collect();
                if let Some(read) = Curve::through(&points) {
                    *curve = read;
                }
            }
        }
        if grade.is_valid() { grade } else { Self::NEUTRAL }
    }

    pub fn is_neutral(&self) -> bool {
        *self == Self::NEUTRAL
    }

    /// The settings that are numbers on a slider, each with its name, its range and its neutral
    /// value, to show, to change and to key. A wheel's colour and the curves are not among them.
    pub const SETTINGS: [Setting; 43] = [
        setting!("Brightness", "brightness", Basic, -1.0, 1.0, 0.0, brightness),
        setting!("Contrast", "contrast", Basic, 0.0, 2.0, 1.0, contrast),
        setting!("Saturation", "saturation", Basic, 0.0, 2.0, 1.0, saturation),
        setting!("Warmth", "warmth", Basic, -1.0, 1.0, 0.0, temperature),
        setting!("Tint", "tint", Basic, -1.0, 1.0, 0.0, tint),
        setting!("Blur", "blur", Filters, 0.0, 1.0, 0.0, blur),
        setting!("Sharpen", "sharpen", Filters, 0.0, 1.0, 0.0, sharpen),
        setting!("Vignette", "vignette", Filters, 0.0, 1.0, 0.0, vignette),
        setting!("Exposure", "exposure", Tone, -3.0, 3.0, 0.0, exposure),
        setting!("Shadows", "shadows", Tone, -1.0, 1.0, 0.0, shadows),
        setting!("Midtones", "midtones", Tone, -1.0, 1.0, 0.0, midtones),
        setting!("Highlights", "highlights", Tone, -1.0, 1.0, 0.0, highlights),
        setting!("Whites", "whites", Tone, -1.0, 1.0, 0.0, whites),
        setting!("Blacks", "blacks", Tone, -1.0, 1.0, 0.0, blacks),
        setting!("Hue", "hue", Color, -180.0, 180.0, 0.0, hue),
        setting!("Vibrance", "vibrance", Color, -1.0, 1.0, 0.0, vibrance),
        setting!("Reds hue", "reds_hue", Bands, -1.0, 1.0, 0.0, bands[0][0]),
        setting!("Reds saturation", "reds_saturation", Bands, -1.0, 1.0, 0.0, bands[0][1]),
        setting!("Reds lightness", "reds_lightness", Bands, -1.0, 1.0, 0.0, bands[0][2]),
        setting!("Oranges hue", "oranges_hue", Bands, -1.0, 1.0, 0.0, bands[1][0]),
        setting!("Oranges saturation", "oranges_saturation", Bands, -1.0, 1.0, 0.0, bands[1][1]),
        setting!("Oranges lightness", "oranges_lightness", Bands, -1.0, 1.0, 0.0, bands[1][2]),
        setting!("Yellows hue", "yellows_hue", Bands, -1.0, 1.0, 0.0, bands[2][0]),
        setting!("Yellows saturation", "yellows_saturation", Bands, -1.0, 1.0, 0.0, bands[2][1]),
        setting!("Yellows lightness", "yellows_lightness", Bands, -1.0, 1.0, 0.0, bands[2][2]),
        setting!("Greens hue", "greens_hue", Bands, -1.0, 1.0, 0.0, bands[3][0]),
        setting!("Greens saturation", "greens_saturation", Bands, -1.0, 1.0, 0.0, bands[3][1]),
        setting!("Greens lightness", "greens_lightness", Bands, -1.0, 1.0, 0.0, bands[3][2]),
        setting!("Aquas hue", "aquas_hue", Bands, -1.0, 1.0, 0.0, bands[4][0]),
        setting!("Aquas saturation", "aquas_saturation", Bands, -1.0, 1.0, 0.0, bands[4][1]),
        setting!("Aquas lightness", "aquas_lightness", Bands, -1.0, 1.0, 0.0, bands[4][2]),
        setting!("Blues hue", "blues_hue", Bands, -1.0, 1.0, 0.0, bands[5][0]),
        setting!("Blues saturation", "blues_saturation", Bands, -1.0, 1.0, 0.0, bands[5][1]),
        setting!("Blues lightness", "blues_lightness", Bands, -1.0, 1.0, 0.0, bands[5][2]),
        setting!("Purples hue", "purples_hue", Bands, -1.0, 1.0, 0.0, bands[6][0]),
        setting!("Purples saturation", "purples_saturation", Bands, -1.0, 1.0, 0.0, bands[6][1]),
        setting!("Purples lightness", "purples_lightness", Bands, -1.0, 1.0, 0.0, bands[6][2]),
        setting!("Magentas hue", "magentas_hue", Bands, -1.0, 1.0, 0.0, bands[7][0]),
        setting!("Magentas saturation", "magentas_saturation", Bands, -1.0, 1.0, 0.0, bands[7][1]),
        setting!("Magentas lightness", "magentas_lightness", Bands, -1.0, 1.0, 0.0, bands[7][2]),
        setting!("Lift", "lift", Wheels, -1.0, 1.0, 0.0, wheels[0].level),
        setting!("Gamma", "gamma", Wheels, -1.0, 1.0, 0.0, wheels[1].level),
        setting!("Gain", "gain", Wheels, -1.0, 1.0, 0.0, wheels[2].level),
    ];

    /// Whether every setting is within its range, the wheels' colours within their circles.
    pub fn is_valid(&self) -> bool {
        let mut grade = *self;
        Self::SETTINGS.iter().all(|setting| {
            let value = *(setting.field)(&mut grade);
            value.is_finite() && (setting.min..=setting.max).contains(&value)
        }) && self
            .wheels
            .iter()
            .all(|wheel| wheel.x.is_finite() && wheel.y.is_finite() && wheel.x.hypot(wheel.y) <= 1.0 + 1e-4)
    }

    /// Whether anything past the basics, which work on RGB, changes the picture.
    pub fn works_on_rgb(&self) -> bool {
        let rgb = Grade {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            temperature: 0.0,
            tint: 0.0,
            blur: 0.0,
            sharpen: 0.0,
            vignette: 0.0,
            ..*self
        };
        !rgb.is_neutral()
    }

    /// The basics, on a pixel's luma and chroma (`y`, `cb`, `cr`, 0 to 1).
    fn basics(&self, y: f32, cb: f32, cr: f32) -> (f32, f32, f32) {
        let y = (y - 0.5) * self.contrast + 0.5 + self.brightness * BRIGHTNESS_REACH;
        let (mut blue, mut red) = ((cb - 0.5) * self.saturation, (cr - 0.5) * self.saturation);
        // Warmer: less blue, more red. Towards magenta: more of both.
        blue += -self.temperature * TEMPERATURE_REACH + self.tint * TINT_REACH;
        red += self.temperature * TEMPERATURE_REACH + self.tint * TINT_REACH;
        (
            y.clamp(0.0, 1.0),
            (blue + 0.5).clamp(0.0, 1.0),
            (red + 0.5).clamp(0.0, 1.0),
        )
    }

    /// A pixel's luma and chroma (`y`, `cb`, `cr`, 0 to 1, BT.709 limited range as films keep
    /// them) with the colour settings applied: the basics, then the rest on its RGB.
    pub fn color(&self, y: f32, cb: f32, cr: f32) -> (f32, f32, f32) {
        self.coloring()(y, cb, cr)
    }

    /// [`Self::color`] for many pixels: what is the same for all of them is worked out once.
    pub fn coloring(&self) -> impl Fn(f32, f32, f32) -> (f32, f32, f32) + Sync + '_ {
        let on_rgb = self.works_on_rgb();
        let slopes = self.curves.each_ref().map(Curve::slopes);
        move |y, cb, cr| {
            let (y, cb, cr) = self.basics(y, cb, cr);
            if !on_rgb {
                return (y, cb, cr);
            }
            let [y, cb, cr] = yuv_of(self.finish_with(&slopes, rgb_of([y, cb, cr])));
            (y, cb, cr)
        }
    }

    /// A gamma-encoded RGB colour (0 to 1) with the settings that work on RGB applied, in
    /// their order. The viewer's shader does the same.
    pub fn finish(&self, rgb: [f32; 3]) -> [f32; 3] {
        self.finish_with(&self.curves.each_ref().map(Curve::slopes), rgb)
    }

    fn finish_with(&self, slopes: &[[f32; MOST_POINTS]; 4], rgb: [f32; 3]) -> [f32; 3] {
        let mut color = rgb.map(|channel| channel.clamp(0.0, 1.0));
        if self.exposure != 0.0 {
            let gain = self.exposure.exp2();
            color = color.map(|channel| linear_to_srgb(srgb_to_linear(channel) * gain));
        }
        let tones = [self.shadows, self.midtones, self.highlights, self.whites, self.blacks];
        if tones.iter().any(|tone| *tone != 0.0) {
            let shift: f32 = tones
                .iter()
                .zip(tone_weights(luma_of(color)))
                .map(|(tone, weight)| tone * weight)
                .sum::<f32>()
                * TONE_REACH;
            color = color.map(|channel| (channel + shift).clamp(0.0, 1.0));
        }
        let banded = self.bands.iter().flatten().any(|value| *value != 0.0);
        if self.hue != 0.0 || self.vibrance != 0.0 || banded {
            let [mut hue, mut saturation, mut lightness] = to_hsl(color);
            let original = saturation;
            hue += self.hue / 360.0;
            saturation = (saturation + self.vibrance * saturation * (1.0 - saturation) * 2.0)
                .clamp(0.0, 1.0);
            if banded {
                let weights = band_weights(hue.rem_euclid(1.0));
                let mut turn = 0.0;
                let mut stronger = 0.0;
                let mut lighter = 0.0;
                for (band, weight) in self.bands.iter().zip(weights) {
                    turn += band[0] * weight;
                    stronger += band[1] * weight;
                    lighter += band[2] * weight;
                }
                hue += turn * BAND_HUE_REACH;
                saturation = (saturation * (1.0 + stronger)).clamp(0.0, 1.0);
                // Only colours have a band: grey stays as it is.
                lightness = (lightness + lighter * BAND_LIGHTNESS_REACH * original).clamp(0.0, 1.0);
            }
            color = from_hsl([hue.rem_euclid(1.0), saturation, lightness]);
        }
        if self.wheels != [Wheel::NEUTRAL; 3] {
            let [lift, gamma, gain] = self.wheel_shifts();
            for channel in 0..3 {
                let mut value = color[channel];
                value += lift[channel] * (1.0 - value);
                value *= 1.0 + gain[channel];
                value = value.clamp(0.0, 1.0).powf(1.0 / (1.0 + gamma[channel]));
                color[channel] = value;
            }
        }
        let [master, red, green, blue] = &self.curves;
        if self.curves != [Curve::STRAIGHT; 4] {
            for (channel, curve) in [red, green, blue].into_iter().enumerate() {
                let value = master.apply_with(&slopes[0], color[channel]);
                color[channel] = curve.apply_with(&slopes[channel + 1], value);
            }
        }
        color.map(|channel| channel.clamp(0.0, 1.0))
    }

    /// How far each wheel moves red, green and blue: by its level, and towards its colour.
    pub fn wheel_shifts(&self) -> [[f32; 3]; 3] {
        self.wheels.map(|wheel| {
            let tint = wheel.tint();
            [0, 1, 2].map(|channel| {
                wheel.level * WHEEL_LEVEL_REACH + tint[channel] * WHEEL_COLOR_REACH
            })
        })
    }

    /// How much of a pixel is left by the vignette, 0 to 1, at `x`, `y` across the picture (-1 to
    /// 1 each way, from its middle).
    pub fn vignette_at(&self, x: f32, y: f32) -> f32 {
        if self.vignette <= 0.0 {
            return 1.0;
        }
        let out = (x * x + y * y).sqrt();
        let t = ((out - VIGNETTE_FROM) / (VIGNETTE_TO - VIGNETTE_FROM)).clamp(0.0, 1.0);
        1.0 - self.vignette * t * t * (3.0 - 2.0 * t)
    }

    /// The blur's radius, in pixels of a picture `height` tall.
    pub fn blur_radius(&self, height: u32) -> f32 {
        self.blur * BLUR_REACH * height as f32
    }

    /// Luma `y` sharpened against `around`, the luma of its surroundings.
    pub fn sharpened(&self, y: f32, around: f32) -> f32 {
        (y + self.sharpen * SHARPEN_REACH * (y - around)).clamp(0.0, 1.0)
    }

    /// The numbers the GPU viewer takes for the basics and filters, in this order.
    pub fn uniforms(&self) -> [f32; 8] {
        [
            self.contrast,
            self.brightness * BRIGHTNESS_REACH,
            self.saturation,
            -self.temperature * TEMPERATURE_REACH + self.tint * TINT_REACH,
            self.temperature * TEMPERATURE_REACH + self.tint * TINT_REACH,
            self.sharpen * SHARPEN_REACH,
            self.vignette,
            self.blur * BLUR_REACH,
        ]
    }

    /// The numbers the GPU viewer takes for what works on RGB, four to a row: see `Uniforms` in
    /// `viewer.wgsl`.
    pub fn rgb_uniforms(&self) -> [f32; RGB_UNIFORMS] {
        let mut uniforms = [0.0; RGB_UNIFORMS];
        uniforms[0..4].copy_from_slice(&[self.exposure, self.shadows, self.midtones, self.highlights]);
        uniforms[4..8].copy_from_slice(&[self.whites, self.blacks, self.hue / 360.0, self.vibrance]);
        let banded = self.bands.iter().flatten().any(|value| *value != 0.0);
        let wheeled = self.wheels != [Wheel::NEUTRAL; 3];
        let curved = self.curves != [Curve::STRAIGHT; 4];
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        uniforms[8..12].copy_from_slice(&[flag(self.works_on_rgb()), flag(banded), flag(wheeled), flag(curved)]);
        for (band, values) in self.bands.iter().enumerate() {
            let at = 12 + band * 4;
            uniforms[at..at + 3].copy_from_slice(values);
        }
        for (wheel, shifts) in self.wheel_shifts().iter().enumerate() {
            let at = 44 + wheel * 4;
            uniforms[at..at + 3].copy_from_slice(shifts);
        }
        for (index, curve) in self.curves.iter().enumerate() {
            uniforms[56 + index] = f32::from(curve.count);
            let slopes = curve.slopes();
            for (point, [x, y]) in curve.points().iter().enumerate() {
                let at = 60 + (index * MOST_POINTS + point) * 4;
                uniforms[at..at + 3].copy_from_slice(&[*x, *y, slopes[point]]);
            }
        }
        uniforms
    }
}

/// How many numbers [`Grade::rgb_uniforms`] gives.
pub const RGB_UNIFORMS: usize = 60 + 4 * MOST_POINTS * 4;

/// How much each tone (shadows, midtones, highlights, whites, blacks) a pixel of `luma` is.
fn tone_weights(luma: f32) -> [f32; 5] {
    let l = luma.clamp(0.0, 1.0);
    let smooth = |low: f32, high: f32, x: f32| {
        let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    [
        1.0 - smooth(0.0, 0.5, l),
        1.0 - ((l - 0.5).abs() * 2.0).min(1.0),
        smooth(0.5, 1.0, l),
        smooth(0.75, 1.0, l),
        1.0 - smooth(0.0, 0.25, l),
    ]
}

/// How much a colour of `hue` (in turns) is of each band: between the two bands either side of
/// it, more of the nearer.
pub fn band_weights(hue: f32) -> [f32; 8] {
    let mut weights = [0.0; 8];
    let hue = hue.rem_euclid(1.0);
    for band in 0..8 {
        let next = (band + 1) % 8;
        let (from, mut to) = (BAND_HUES[band], BAND_HUES[next]);
        if to <= from {
            to += 1.0;
        }
        let mut at = hue;
        if at < from {
            at += 1.0;
        }
        if at >= from && at < to {
            let share = (at - from) / (to - from);
            weights[band] = 1.0 - share;
            weights[next] = share;
        }
    }
    weights
}

pub fn luma_of([red, green, blue]: [f32; 3]) -> f32 {
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

/// The pure colour of `hue` (in turns): red, yellow, green, cyan, blue, magenta round the turn.
pub fn hue_color(hue: f32) -> [f32; 3] {
    let at = hue.rem_euclid(1.0) * 6.0;
    let rise = |offset: f32| (((at + offset) % 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
    [rise(0.0), rise(4.0), rise(2.0)]
}

/// A colour's hue (in turns), saturation and lightness.
pub fn to_hsl([red, green, blue]: [f32; 3]) -> [f32; 3] {
    let high = red.max(green).max(blue);
    let low = red.min(green).min(blue);
    let lightness = (high + low) / 2.0;
    let spread = high - low;
    if spread <= 1e-6 {
        return [0.0, 0.0, lightness];
    }
    let saturation = spread / (1.0 - (2.0 * lightness - 1.0).abs()).max(1e-6);
    let hue = if high == red {
        ((green - blue) / spread).rem_euclid(6.0)
    } else if high == green {
        (blue - red) / spread + 2.0
    } else {
        (red - green) / spread + 4.0
    } / 6.0;
    [hue, saturation.min(1.0), lightness]
}

pub fn from_hsl([hue, saturation, lightness]: [f32; 3]) -> [f32; 3] {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let pure = hue_color(hue);
    pure.map(|channel| ((channel - 0.5) * chroma + lightness).clamp(0.0, 1.0))
}

pub fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

/// BT.709 limited-range luma and chroma (0 to 1) as gamma-encoded RGB.
pub fn rgb_of([y, cb, cr]: [f32; 3]) -> [f32; 3] {
    let luma = (y - 16.0 / 255.0) * 255.0 / 219.0;
    let blue = (cb - 128.0 / 255.0) * 255.0 / 224.0;
    let red = (cr - 128.0 / 255.0) * 255.0 / 224.0;
    [
        luma + 1.5748 * red,
        luma - 0.1873 * blue - 0.4681 * red,
        luma + 1.8556 * blue,
    ]
    .map(|channel| channel.clamp(0.0, 1.0))
}

/// Gamma-encoded RGB as BT.709 limited-range luma and chroma (0 to 1).
pub fn yuv_of(rgb: [f32; 3]) -> [f32; 3] {
    let [red, _, blue] = rgb;
    let luma = luma_of(rgb);
    let blue = (blue - luma) / 1.8556;
    let red = (red - luma) / 1.5748;
    [
        16.0 / 255.0 + luma * 219.0 / 255.0,
        128.0 / 255.0 + blue * 224.0 / 255.0,
        128.0 / 255.0 + red * 224.0 / 255.0,
    ]
    .map(|channel| channel.clamp(0.0, 1.0))
}

/// One setting of a [`Grade`]: its name, file key and section, range and neutral value, and
/// where it is kept.
#[derive(Clone, Copy)]
pub struct Setting {
    pub name: &'static str,
    pub key: &'static str,
    pub section: Section,
    pub min: f32,
    pub max: f32,
    pub neutral: f32,
    pub field: fn(&mut Grade) -> &mut f32,
}

impl Setting {
    /// Its value in `grade`.
    pub fn get(&self, grade: &Grade) -> f32 {
        let mut grade = *grade;
        *(self.field)(&mut grade)
    }

    /// `grade` with this setting at `value`, kept within its range.
    pub fn set(&self, grade: &Grade, value: f32) -> Grade {
        let mut grade = *grade;
        *(self.field)(&mut grade) = value.clamp(self.min, self.max);
        grade
    }
}

/// One of a grade's settings that is a number on a slider ([`Grade::SETTINGS`]), which has
/// keyframes of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GradeProperty(pub usize);

/// Every [`GradeProperty`], in the order of [`Grade::SETTINGS`].
pub const GRADE_PROPERTIES: [GradeProperty; 43] = {
    let mut all = [GradeProperty(0); 43];
    let mut place = 0;
    while place < 43 {
        all[place] = GradeProperty(place);
        place += 1;
    }
    all
};

impl GradeProperty {
    pub fn setting(self) -> Setting {
        Grade::SETTINGS[self.0]
    }
}

impl crate::transform::Keyed for GradeProperty {
    const EVERY: &'static [Self] = &GRADE_PROPERTIES;

    fn place(self) -> usize {
        self.0
    }

    fn key_name(self) -> &'static str {
        self.setting().key
    }

    fn takes(self, value: f32) -> bool {
        let setting = self.setting();
        value.is_finite() && (setting.min..=setting.max).contains(&value)
    }
}

/// Ready-made looks, by name, to start from.
pub const LOOKS: [(&str, Grade); 8] = [
    ("Original", Grade::NEUTRAL),
    (
        "Black & white",
        Grade {
            saturation: 0.0,
            contrast: 1.15,
            ..Grade::NEUTRAL
        },
    ),
    (
        "Warm",
        Grade {
            temperature: 0.5,
            saturation: 1.1,
            ..Grade::NEUTRAL
        },
    ),
    (
        "Cool",
        Grade {
            temperature: -0.5,
            tint: -0.1,
            ..Grade::NEUTRAL
        },
    ),
    (
        "Vivid",
        Grade {
            saturation: 1.5,
            contrast: 1.15,
            sharpen: 0.3,
            ..Grade::NEUTRAL
        },
    ),
    (
        "Faded",
        Grade {
            contrast: 0.75,
            brightness: 0.12,
            saturation: 0.7,
            ..Grade::NEUTRAL
        },
    ),
    (
        "Film",
        Grade {
            contrast: 1.1,
            saturation: 0.85,
            temperature: 0.2,
            vignette: 0.45,
            ..Grade::NEUTRAL
        },
    ),
    (
        "Dream",
        Grade {
            blur: 0.25,
            brightness: 0.1,
            saturation: 1.15,
            vignette: 0.3,
            ..Grade::NEUTRAL
        },
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_leaves_a_pixel_as_it_is() {
        for (y, cb, cr) in [(0.2, 0.5, 0.5), (0.7, 0.3, 0.8), (1.0, 0.0, 1.0)] {
            let (a, b, c) = Grade::NEUTRAL.color(y, cb, cr);
            assert!((a - y).abs() < 1e-6 && (b - cb).abs() < 1e-6 && (c - cr).abs() < 1e-6);
        }
        assert_eq!(Grade::NEUTRAL.vignette_at(1.0, 1.0), 1.0);
        assert_eq!(Grade::NEUTRAL.sharpened(0.4, 0.2), 0.4);
    }

    #[test]
    fn each_setting_does_what_it_says() {
        let grey = (0.5, 0.5, 0.5);
        let set = |name: &str, value: f32| {
            let setting = Grade::SETTINGS.iter().find(|s| s.name == name).unwrap();
            setting.set(&Grade::NEUTRAL, value)
        };
        assert!(set("Brightness", 0.5).color(grey.0, grey.1, grey.2).0 > 0.6);
        let (_, cb, cr) = set("Saturation", 0.0).color(0.5, 0.2, 0.9);
        assert_eq!((cb, cr), (0.5, 0.5), "black and white");
        let (_, cb, cr) = set("Warmth", 1.0).color(grey.0, grey.1, grey.2);
        assert!(cb < 0.5 && cr > 0.5, "warmer: less blue, more red");
        assert!(set("Contrast", 2.0).color(0.75, 0.5, 0.5).0 > 0.95);
        let vignette = set("Vignette", 1.0);
        assert_eq!(vignette.vignette_at(0.0, 0.0), 1.0, "the middle untouched");
        assert!(vignette.vignette_at(1.0, 1.0) < 0.2, "corners dark");
        assert!(set("Sharpen", 1.0).sharpened(0.6, 0.5) > 0.6);
        assert!(set("Blur", 1.0).blur_radius(1080) > 20.0);
        // Out of range is kept in it.
        assert_eq!(set("Contrast", 9.0).contrast, 2.0);
    }

    #[test]
    fn every_look_is_valid() {
        for (name, look) in LOOKS {
            assert!(look.is_valid(), "{name}");
        }
        assert!(!Grade { contrast: -1.0, ..Grade::NEUTRAL }.is_valid());
    }

    #[test]
    fn curves_pass_through_their_points_without_overshooting() {
        assert!(Curve::STRAIGHT.is_straight());
        assert!((Curve::STRAIGHT.apply(0.3) - 0.3).abs() < 1e-5);
        let s = Curve::through(&[[0.25, 0.1], [0.75, 0.9]]).unwrap();
        assert_eq!(s.points().len(), 4);
        assert!((s.apply(0.25) - 0.1).abs() < 1e-5 && (s.apply(0.75) - 0.9).abs() < 1e-5);
        // Rising all the way, never past its ends.
        let mut last = 0.0;
        for step in 0..=100 {
            let value = s.apply(step as f32 / 100.0);
            assert!(value >= last - 1e-6 && (0.0..=1.0).contains(&value));
            last = value;
        }
        let flipped = Curve::through(&[[0.0, 1.0], [1.0, 0.0]]).unwrap();
        assert!((flipped.apply(0.2) - 0.8).abs() < 1e-5);
        assert!(Curve::through(&[[0.1, 0.1]]).is_some());
        let many: Vec<[f32; 2]> = (1..=9).map(|at| [at as f32 / 10.0, 0.5]).collect();
        assert!(Curve::through(&many).is_none());
    }

    #[test]
    fn what_works_on_rgb_does_what_it_says() {
        let grey = [0.5, 0.5, 0.5];
        assert_eq!(Grade::NEUTRAL.finish(grey), grey);
        let with = |change: fn(&mut Grade)| {
            let mut grade = Grade::NEUTRAL;
            change(&mut grade);
            grade
        };
        assert!(with(|grade| grade.exposure = 1.0).finish(grey)[0] > 0.6);
        assert!(with(|grade| grade.shadows = 1.0).finish([0.1; 3])[0] > 0.15);
        assert!(with(|grade| grade.highlights = -1.0).finish([0.9; 3])[0] < 0.85);
        // Red turned a third of the way round becomes green.
        let turned = with(|grade| grade.hue = 120.0).finish([1.0, 0.0, 0.0]);
        assert!(turned[1] > 0.9 && turned[0] < 0.1);
        // The reds' saturation all the way down: red goes grey, blue stays.
        let greyed = with(|grade| grade.bands[0][1] = -1.0);
        let red = greyed.finish([0.8, 0.2, 0.2]);
        assert!((red[0] - red[1]).abs() < 0.02);
        let blue = greyed.finish([0.2, 0.2, 0.8]);
        assert!(blue.iter().zip([0.2, 0.2, 0.8]).all(|(a, b)| (a - b).abs() < 1e-4));
        // Lift up lightens the blacks; towards red makes them redder.
        let lifted = with(|grade| grade.wheels[0] = Wheel { x: 1.0, y: 0.0, level: 0.5 });
        let black = lifted.finish([0.0; 3]);
        assert!(black[0] > black[1] && black[1] > 0.0);
        // A curve upside down turns black white.
        let negative = with(|grade| grade.curves[0] = Curve::through(&[[0.0, 1.0], [1.0, 0.0]]).unwrap());
        assert!(negative.finish([0.0; 3])[0] > 0.99);
        assert!(negative.works_on_rgb() && !LOOKS[1].1.works_on_rgb());
        // And through luma and chroma, as a film keeps them.
        let (y, cb, cr) = with(|grade| grade.exposure = 1.0).color(0.5, 0.5, 0.5);
        assert!(y > 0.55 && (cb - 0.5).abs() < 0.01 && (cr - 0.5).abs() < 0.01);
    }

    #[test]
    fn colours_go_to_luma_and_chroma_and_back() {
        for rgb in [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.8, 0.3, 0.1], [0.2, 0.5, 0.9]] {
            let back = rgb_of(yuv_of(rgb));
            for (a, b) in rgb.iter().zip(back) {
                assert!((a - b).abs() < 1e-4, "{rgb:?} {back:?}");
            }
            let back = from_hsl(to_hsl(rgb));
            for (a, b) in rgb.iter().zip(back) {
                assert!((a - b).abs() < 1e-4, "{rgb:?} {back:?}");
            }
        }
        let weights = band_weights(15.0 / 360.0);
        assert!((weights[0] - 0.5).abs() < 1e-5 && (weights[1] - 0.5).abs() < 1e-5);
        assert!((band_weights(0.99).iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }
}
