//! Emoji in their own colours. A colour font keeps an emoji as layers, each an outline with a
//! colour or a gradient (its `COLR` table), and has one glyph for what is written with several
//! characters: a skin tone, a family, a flag. Here the characters become glyphs and the glyphs
//! pictures; `title` puts them among the letters.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use ab_glyph_rasterizer::{Point, Rasterizer, point};
use fontdb::ID;
use ttf_parser::colr::{ClipBox, CompositeMode, GradientExtend, GradientStopsIter, Paint, Painter};
use ttf_parser::{GlyphId, OutlineBuilder, RgbaColor, Transform};

use crate::fonts::color_face;

/// A glyph an emoji is made of, its numbers in the font's units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Part {
    pub id: u16,
    pub advance: f32,
    pub offset: [f32; 2],
    /// Whether it has colours of its own; drawn in the title's otherwise.
    pub colored: bool,
}

/// Whether `letters`, one character and what belongs to it, is to be seen as an emoji rather
/// than as a sign among the words: by itself, or by the mark after it that asks for that.
fn is_emoji(letters: &[char]) -> bool {
    /// Those of the older signs that are emoji by themselves.
    const SIGNS: [(u32, u32); 38] = [
        (0x231A, 0x231B), (0x23E9, 0x23EC), (0x23F0, 0x23F0), (0x23F3, 0x23F3), (0x25FD, 0x25FE),
        (0x2614, 0x2615), (0x2648, 0x2653), (0x267F, 0x267F), (0x2693, 0x2693), (0x26A1, 0x26A1),
        (0x26AA, 0x26AB), (0x26BD, 0x26BE), (0x26C4, 0x26C5), (0x26CE, 0x26CE), (0x26D4, 0x26D4),
        (0x26EA, 0x26EA), (0x26F2, 0x26F3), (0x26F5, 0x26F5), (0x26FA, 0x26FA), (0x26FD, 0x26FD),
        (0x2705, 0x2705), (0x270A, 0x270B), (0x2728, 0x2728), (0x274C, 0x274C), (0x274E, 0x274E),
        (0x2753, 0x2755), (0x2757, 0x2757), (0x2795, 0x2797), (0x27B0, 0x27B0), (0x27BF, 0x27BF),
        (0x2B1B, 0x2B1C), (0x2B50, 0x2B50), (0x2B55, 0x2B55),
        // The later ones are pictures, nearly all of them.
        (0x1F000, 0x1F0FF), (0x1F18E, 0x1F19A), (0x1F1E6, 0x1F1FF), (0x1F201, 0x1F251), (0x1F300, 0x1FAFF),
    ];
    let Some(first) = letters.first() else {
        return false;
    };
    let code = u32::from(*first);
    !letters.contains(&'\u{FE0E}')
        && (letters.contains(&'\u{FE0F}') || SIGNS.iter().any(|(from, to)| (*from..=*to).contains(&code)))
}

/// The glyphs `letters`, one character and what belongs to it, is drawn with in colour; None
/// when it is no emoji, or the computer has no colours for it.
pub(crate) fn shaped(letters: &[char]) -> Option<Arc<Vec<Part>>> {
    type Kept = HashMap<Vec<char>, Option<Arc<Vec<Part>>>>;
    static SHAPED: OnceLock<Mutex<Kept>> = OnceLock::new();
    if !is_emoji(letters) {
        return None;
    }
    let (_, face) = color_face()?;
    let mut shaped = SHAPED.get_or_init(Mutex::default).lock().ok()?;
    if let Some(kept) = shaped.get(letters) {
        return kept.clone();
    }
    let mut buffer = rustybuzz::UnicodeBuffer::new();
    buffer.push_str(&letters.iter().collect::<String>());
    buffer.guess_segment_properties();
    let glyphs = rustybuzz::shape(face, &[], buffer);
    let parts: Vec<Part> = glyphs
        .glyph_infos()
        .iter()
        .zip(glyphs.glyph_positions())
        .map(|(info, place)| Part {
            id: info.glyph_id as u16,
            advance: place.x_advance as f32,
            offset: [place.x_offset as f32, place.y_offset as f32],
            colored: face.is_color_glyph(GlyphId(info.glyph_id as u16)),
        })
        .collect();
    let whole = parts.iter().all(|part| part.id != 0) && parts.iter().any(|part| part.colored);
    let parts = whole.then(|| Arc::new(parts));
    shaped.insert(letters.to_vec(), parts.clone());
    parts
}

/// Red, green, blue and how much is seen, 0 to 1, the colours multiplied by that.
pub(crate) type Ink = [f32; 4];

/// An emoji drawn: its top left corner from where its glyph starts on the line, in pixels.
pub(crate) struct Drawn {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    pub height: usize,
    pub inks: Vec<Ink>,
}

/// The glyph `id` of the colour face, `scale` pixels to its unit. `color` is that of the words,
/// for the parts that take it. Kept for the next frame.
pub(crate) fn drawn(id: u16, scale: f32, color: [u8; 3]) -> Option<Arc<Drawn>> {
    /// How much is kept, in bytes, before it starts over.
    const MOST: usize = 64 << 20;
    type Key = (u16, u32, [u8; 3]);
    static KEPT: OnceLock<Mutex<(HashMap<Key, Arc<Drawn>>, usize)>> = OnceLock::new();
    let key = (id, scale.to_bits(), color);
    let kept = KEPT.get_or_init(Mutex::default);
    if let Some(drawn) = kept.lock().ok()?.0.get(&key) {
        return Some(drawn.clone());
    }
    let (_, face) = color_face()?;
    let drawn = Arc::new(draw(face, GlyphId(id), scale, color)?);
    let bytes = drawn.inks.len() * size_of::<Ink>();
    let mut kept = kept.lock().ok()?;
    if kept.1 + bytes > MOST {
        *kept = Default::default();
    }
    kept.1 += bytes;
    kept.0.insert(key, drawn.clone());
    Some(drawn)
}

fn draw(face: &ttf_parser::Face, id: GlyphId, scale: f32, [red, green, blue]: [u8; 3]) -> Option<Drawn> {
    // Room for what hangs over the glyph's own place; cut to what is drawn afterwards.
    let em = f32::from(face.units_per_em());
    let advance = face.glyph_hor_advance(id).map_or(em, f32::from);
    let room = 0.3 * em * scale;
    let (left, top) = (room.ceil(), (f32::from(face.ascender()) * scale + room).ceil());
    let width = (left + advance * scale + room).ceil() as usize;
    let height = (top - f32::from(face.descender()) * scale + room).ceil() as usize;
    let to_picture = Transform { a: scale, b: 0.0, c: 0.0, d: -scale, e: left, f: top };
    let mut canvas = Canvas::new(Some(face), (width, height), to_picture);
    let foreground = RgbaColor::new(red, green, blue, 255);
    face.paint_color_glyph(id, 0, foreground, &mut canvas)?;
    let inks = canvas.finish();
    let seen = |x: usize, y: usize| inks[y * width + x][3] > 0.0;
    let top_row = (0..height).find(|y| (0..width).any(|x| seen(x, *y)))?;
    let bottom = (0..height).rfind(|y| (0..width).any(|x| seen(x, *y)))? + 1;
    let first = (0..width).find(|x| (top_row..bottom).any(|y| seen(*x, y)))?;
    let last = (0..width).rfind(|x| (top_row..bottom).any(|y| seen(*x, y)))? + 1;
    Some(Drawn {
        left: first as i32 - left as i32,
        top: top_row as i32 - top as i32,
        width: last - first,
        height: bottom - top_row,
        inks: (top_row..bottom).flat_map(|y| inks[y * width + first..y * width + last].iter().copied()).collect(),
    })
}

/// Where a colour font's drawing goes.
struct Canvas<'f, 'a> {
    face: Option<&'f ttf_parser::Face<'a>>,
    width: usize,
    height: usize,
    /// From the units being drawn in to pixels, and those to go back to.
    transform: Transform,
    transforms: Vec<Transform>,
    /// How much of each pixel the glyph last outlined covers, until it is painted or clips.
    outline: Option<Vec<f32>>,
    /// How much of each pixel is let through, by each clip and those round it.
    clips: Vec<Vec<f32>>,
    layers: Vec<(Vec<Ink>, CompositeMode)>,
}

impl<'f, 'a> Canvas<'f, 'a> {
    fn new(face: Option<&'f ttf_parser::Face<'a>>, (width, height): (usize, usize), transform: Transform) -> Self {
        Self {
            face,
            width,
            height,
            transform,
            transforms: Vec::new(),
            outline: None,
            clips: Vec::new(),
            layers: vec![(vec![[0.0; 4]; width * height], CompositeMode::SourceOver)],
        }
    }

    fn finish(mut self) -> Vec<Ink> {
        while self.layers.len() > 1 {
            self.pop_layer();
        }
        self.layers.pop().map_or_else(Vec::new, |(inks, _)| inks)
    }

    /// How much of each pixel is inside what `build` draws.
    fn covered(&self, build: impl FnOnce(&mut Outline)) -> Vec<f32> {
        let mut outline = Outline {
            raster: Rasterizer::new(self.width, self.height),
            most: [self.width as f32, self.height as f32],
            transform: self.transform,
            start: point(0.0, 0.0),
            at: point(0.0, 0.0),
        };
        build(&mut outline);
        let mut cover = vec![0.0; self.width * self.height];
        outline.raster.for_each_pixel(|at, value| {
            if let Some(cell) = cover.get_mut(at) {
                *cell = value.min(1.0);
            }
        });
        cover
    }

    fn clip_to(&mut self, mut cover: Vec<f32>) {
        if let Some(clip) = self.clips.last() {
            cover.iter_mut().zip(clip).for_each(|(cover, clip)| *cover *= clip);
        }
        self.clips.push(cover);
    }

    /// Lays over what is there, as far as it is covered, the colour `color` gives each point in
    /// the units being drawn in.
    fn fill(&mut self, color: impl Fn([f32; 2]) -> Ink) {
        let Some(back) = inverse(self.transform) else {
            return;
        };
        let outline = self.outline.take();
        let clip = self.clips.last();
        let Some((inks, _)) = self.layers.last_mut() else {
            return;
        };
        for (at, ink) in inks.iter_mut().enumerate() {
            let cover = outline.as_ref().map_or(1.0, |cover| cover[at]) * clip.map_or(1.0, |cover| cover[at]);
            if cover <= 0.0 {
                continue;
            }
            let (x, y) = ((at % self.width) as f32 + 0.5, (at / self.width) as f32 + 0.5);
            let over = color(applied(back, [x, y])).map(|part| part * cover);
            *ink = std::array::from_fn(|part| over[part] + ink[part] * (1.0 - over[3]));
        }
    }
}

fn applied(by: Transform, [x, y]: [f32; 2]) -> [f32; 2] {
    [by.a * x + by.c * y + by.e, by.b * x + by.d * y + by.f]
}

fn inverse(of: Transform) -> Option<Transform> {
    let size = of.a * of.d - of.b * of.c;
    if size.abs() < 1e-12 {
        return None;
    }
    Some(Transform {
        a: of.d / size,
        b: -of.b / size,
        c: -of.c / size,
        d: of.a / size,
        e: (of.c * of.f - of.d * of.e) / size,
        f: (of.b * of.e - of.a * of.f) / size,
    })
}

/// An outline on its way to the pixels it covers.
struct Outline {
    raster: Rasterizer,
    most: [f32; 2],
    transform: Transform,
    start: Point,
    at: Point,
}

impl Outline {
    fn to(&self, x: f32, y: f32) -> Point {
        let [x, y] = applied(self.transform, [x, y]);
        point(x.clamp(0.0, self.most[0]), y.clamp(0.0, self.most[1]))
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = self.to(x, y);
        self.start = self.at;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let to = self.to(x, y);
        self.raster.draw_line(self.at, to);
        self.at = to;
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (by, to) = (self.to(x1, y1), self.to(x, y));
        self.raster.draw_quad(self.at, by, to);
        self.at = to;
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (first, second, to) = (self.to(x1, y1), self.to(x2, y2), self.to(x, y));
        self.raster.draw_cubic(self.at, first, second, to);
        self.at = to;
    }

    fn close(&mut self) {
        self.raster.draw_line(self.at, self.start);
        self.at = self.start;
    }
}

fn ink(color: RgbaColor) -> Ink {
    let seen = f32::from(color.alpha) / 255.0;
    let part = |value: u8| f32::from(value) / 255.0 * seen;
    [part(color.red), part(color.green), part(color.blue), seen]
}

/// The colours along a gradient, in order.
struct Stops(Vec<(f32, Ink)>, GradientExtend);

impl Stops {
    fn new(stops: GradientStopsIter, extend: GradientExtend) -> Self {
        let mut stops: Vec<(f32, Ink)> = stops.map(|stop| (stop.stop_offset, ink(stop.color))).collect();
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self(stops, extend)
    }

    /// The colour `along` the gradient; past its first and last colour it goes on with that one,
    /// starts over, or goes back.
    fn at(&self, along: f32) -> Ink {
        let (Some(first), Some(last)) = (self.0.first(), self.0.last()) else {
            return [0.0; 4];
        };
        let length = last.0 - first.0;
        let along = match self.1 {
            _ if length <= 0.0 => along,
            GradientExtend::Pad => along,
            GradientExtend::Repeat => first.0 + (along - first.0).rem_euclid(length),
            GradientExtend::Reflect => {
                let back = (along - first.0).rem_euclid(2.0 * length);
                first.0 + if back > length { 2.0 * length - back } else { back }
            }
        };
        if along <= first.0 {
            return first.1;
        }
        let Some(next) = self.0.iter().position(|stop| stop.0 > along) else {
            return last.1;
        };
        let (from, to) = (&self.0[next - 1], &self.0[next]);
        let share = (along - from.0) / (to.0 - from.0);
        std::array::from_fn(|part| from.1[part] + (to.1[part] - from.1[part]) * share)
    }
}

/// How far along the circles growing from `from` (a middle and a radius) to `to` the last one
/// through `at` is; None where none goes.
fn along_circles(from: [f32; 3], to: [f32; 3], at: [f32; 2]) -> Option<f32> {
    let [dx, dy, dr] = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let (x, y) = (at[0] - from[0], at[1] - from[1]);
    // |at - middle(t)| = radius(t), solved for t.
    let a = dx * dx + dy * dy - dr * dr;
    let b = x * dx + y * dy + from[2] * dr;
    let c = x * x + y * y - from[2] * from[2];
    let fits = |t: &f32| from[2] + t * dr >= 0.0;
    if a.abs() < 1e-6 {
        return (b.abs() > 1e-6).then(|| c / (2.0 * b)).filter(fits);
    }
    let root = (b * b - a * c).max(-1.0);
    if root < 0.0 {
        return None;
    }
    let (one, other) = ((b + root.sqrt()) / a, (b - root.sqrt()) / a);
    [one.max(other), one.min(other)].into_iter().find(fits)
}

impl<'a> Painter<'a> for Canvas<'_, 'a> {
    fn outline_glyph(&mut self, id: GlyphId) {
        let face = self.face;
        self.outline = Some(self.covered(|outline| {
            if let Some(face) = face {
                let _ = face.outline_glyph(id, outline);
            }
        }));
    }

    fn paint(&mut self, paint: Paint<'a>) {
        let coordinates = self.face.map_or(&[][..], |face| face.variation_coordinates());
        match paint {
            Paint::Solid(color) => self.fill(|_| ink(color)),
            Paint::LinearGradient(line) => {
                let stops = Stops::new(line.stops(0, coordinates), line.extend);
                // Its colours run square to the line from the first point to the third.
                let (along, side) = ([line.x1 - line.x0, line.y1 - line.y0], [line.x2 - line.x0, line.y2 - line.y0]);
                let mut way = [side[1], -side[0]];
                let mut whole = way[0] * along[0] + way[1] * along[1];
                if whole.abs() < 1e-6 {
                    (way, whole) = (along, along[0] * along[0] + along[1] * along[1]);
                }
                self.fill(|[x, y]| {
                    let share = if whole == 0.0 { 0.0 } else { (way[0] * (x - line.x0) + way[1] * (y - line.y0)) / whole };
                    stops.at(share)
                });
            }
            Paint::RadialGradient(round) => {
                let stops = Stops::new(round.stops(0, coordinates), round.extend);
                let (from, to) = ([round.x0, round.y0, round.r0], [round.x1, round.y1, round.r1]);
                self.fill(|at| along_circles(from, to, at).map_or([0.0; 4], |along| stops.at(along)));
            }
            Paint::SweepGradient(sweep) => {
                let stops = Stops::new(sweep.stops(0, coordinates), sweep.extend);
                // In half turns, from the right and against the clock.
                let (from, whole) = (sweep.start_angle, sweep.end_angle - sweep.start_angle);
                self.fill(|[x, y]| {
                    let turn = (y - sweep.center_y).atan2(x - sweep.center_x) / std::f32::consts::PI;
                    stops.at(if whole == 0.0 { 0.0 } else { (turn.rem_euclid(2.0) - from) / whole })
                });
            }
        }
    }

    fn push_clip(&mut self) {
        let cover = self.outline.take().unwrap_or_else(|| vec![1.0; self.width * self.height]);
        self.clip_to(cover);
    }

    fn push_clip_box(&mut self, area: ClipBox) {
        let cover = self.covered(|outline| {
            outline.move_to(area.x_min, area.y_min);
            outline.line_to(area.x_max, area.y_min);
            outline.line_to(area.x_max, area.y_max);
            outline.line_to(area.x_min, area.y_max);
            outline.close();
        });
        self.clip_to(cover);
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        self.layers.push((vec![[0.0; 4]; self.width * self.height], mode));
    }

    fn pop_layer(&mut self) {
        let Some((over, mode)) = self.layers.pop() else {
            return;
        };
        if let Some((under, _)) = self.layers.last_mut() {
            under.iter_mut().zip(over).for_each(|(under, over)| *under = composed(over, *under, mode));
        }
    }

    fn push_transform(&mut self, transform: Transform) {
        self.transforms.push(self.transform);
        self.transform = Transform::combine(self.transform, transform);
    }

    fn pop_transform(&mut self) {
        if let Some(before) = self.transforms.pop() {
            self.transform = before;
        }
    }
}

/// `over` put together with `under`, as the W3C's "Compositing and Blending" has each way.
fn composed(over: Ink, under: Ink, mode: CompositeMode) -> Ink {
    let (o, u) = (over[3], under[3]);
    // How much of each stays.
    let kept = |of_over: f32, of_under: f32| -> Ink {
        std::array::from_fn(|part| (over[part] * of_over + under[part] * of_under).min(1.0))
    };
    let blended = |blend: fn(f32, f32) -> f32| -> Ink {
        std::array::from_fn(|part| {
            if part == 3 {
                return o + u * (1.0 - o);
            }
            let plain = |ink: Ink| if ink[3] > 0.0 { (ink[part] / ink[3]).min(1.0) } else { 0.0 };
            over[part] * (1.0 - u) + under[part] * (1.0 - o) + o * u * blend(plain(under), plain(over))
        })
    };
    fn hard(under: f32, over: f32) -> f32 {
        if over <= 0.5 { 2.0 * under * over } else { 1.0 - 2.0 * (1.0 - under) * (1.0 - over) }
    }
    match mode {
        CompositeMode::Clear => [0.0; 4],
        CompositeMode::Source => over,
        CompositeMode::Destination => under,
        CompositeMode::DestinationOver => kept(1.0 - u, 1.0),
        CompositeMode::SourceIn => kept(u, 0.0),
        CompositeMode::DestinationIn => kept(0.0, o),
        CompositeMode::SourceOut => kept(1.0 - u, 0.0),
        CompositeMode::DestinationOut => kept(0.0, 1.0 - o),
        CompositeMode::SourceAtop => kept(u, 1.0 - o),
        CompositeMode::DestinationAtop => kept(1.0 - u, o),
        CompositeMode::Xor => kept(1.0 - u, 1.0 - o),
        CompositeMode::Plus => kept(1.0, 1.0),
        CompositeMode::Screen => blended(|under, over| under + over - under * over),
        CompositeMode::Overlay => blended(|under, over| hard(over, under)),
        CompositeMode::Darken => blended(f32::min),
        CompositeMode::Lighten => blended(f32::max),
        CompositeMode::ColorDodge => blended(|under, over| {
            if under == 0.0 { 0.0 } else if over >= 1.0 { 1.0 } else { (under / (1.0 - over)).min(1.0) }
        }),
        CompositeMode::ColorBurn => blended(|under, over| {
            if under >= 1.0 { 1.0 } else if over <= 0.0 { 0.0 } else { 1.0 - ((1.0 - under) / over).min(1.0) }
        }),
        CompositeMode::HardLight => blended(hard),
        CompositeMode::SoftLight => blended(|under, over| {
            if over <= 0.5 {
                under - (1.0 - 2.0 * over) * under * (1.0 - under)
            } else {
                let lit = if under <= 0.25 { ((16.0 * under - 12.0) * under + 4.0) * under } else { under.sqrt() };
                under + (2.0 * over - 1.0) * (lit - under)
            }
        }),
        CompositeMode::Difference => blended(|under, over| (under - over).abs()),
        CompositeMode::Exclusion => blended(|under, over| under + over - 2.0 * under * over),
        CompositeMode::Multiply => blended(|under, over| under * over),
        // Over, as is; and those by hue, which emoji have no use for.
        _ => kept(1.0, 1.0 - o),
    }
}

/// The face emoji are drawn from, for where it sits among the title's.
pub(crate) fn face_id() -> Option<ID> {
    color_face().map(|(id, _)| *id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letters(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    #[test]
    fn signs_are_emoji_only_when_asked_for() {
        for text in ["🤣", "⭐", "✅", "\u{2764}\u{FE0F}", "1\u{FE0F}\u{20E3}", "👍🏽"] {
            assert!(is_emoji(&letters(text)), "{text}");
        }
        for text in ["a", "1", "→", "✓", "★", "\u{2764}", "🤣\u{FE0E}", ""] {
            assert!(!is_emoji(&letters(text)), "{text}");
        }
    }

    /// A canvas whose units are its pixels.
    fn canvas() -> Canvas<'static, 'static> {
        let unit = Transform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
        Canvas::new(None, (10, 10), unit)
    }

    #[test]
    fn paint_stays_within_its_clips_and_moves_with_its_transforms() {
        let mut canvas = canvas();
        let red = RgbaColor::new(255, 0, 0, 255);
        canvas.push_transform(Transform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 2.0, f: 0.0 });
        canvas.push_clip_box(ClipBox { x_min: 0.0, y_min: 0.0, x_max: 6.0, y_max: 5.0 });
        canvas.push_clip_box(ClipBox { x_min: 3.0, y_min: 2.0, x_max: 9.0, y_max: 9.0 });
        canvas.paint(Paint::Solid(red));
        canvas.pop_clip();
        canvas.pop_clip();
        canvas.pop_transform();
        let inks = canvas.finish();
        for (at, ink) in inks.iter().enumerate() {
            let inside = (5..8).contains(&(at % 10)) && (2..5).contains(&(at / 10));
            let wanted = if inside { [1.0, 0.0, 0.0, 1.0] } else { [0.0; 4] };
            assert!(ink.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-3), "{at} {ink:?}");
        }
    }

    #[test]
    fn layers_are_put_together_their_own_way() {
        let (red, half) = ([1.0, 0.0, 0.0, 1.0], [0.0, 0.25, 0.0, 0.5]);
        assert_eq!(composed(half, red, CompositeMode::SourceOver), [0.5, 0.25, 0.0, 1.0]);
        assert_eq!(composed(red, half, CompositeMode::SourceIn), [0.5, 0.0, 0.0, 0.5]);
        assert_eq!(composed(half, red, CompositeMode::DestinationOut), [0.5, 0.0, 0.0, 0.5]);
        assert_eq!(composed(red, red, CompositeMode::Multiply), red);
        // Nothing under it: as it is, whichever way it is blended.
        for mode in [CompositeMode::Multiply, CompositeMode::Screen, CompositeMode::SoftLight] {
            assert_eq!(composed(half, [0.0; 4], mode), half);
        }
    }

    #[test]
    fn gradients_run_between_their_colours() {
        let (black, white) = ([0.0, 0.0, 0.0, 1.0], [1.0; 4]);
        let stops = |extend| Stops(vec![(0.0, black), (1.0, white)], extend);
        let shade = |extend, along| stops(extend).at(along)[0];
        assert_eq!(shade(GradientExtend::Pad, 0.25), 0.25);
        assert_eq!(shade(GradientExtend::Pad, 3.0), 1.0);
        assert_eq!(shade(GradientExtend::Repeat, 1.25), 0.25);
        assert_eq!(shade(GradientExtend::Reflect, 1.25), 0.75);
        // Circles round one middle, from nothing to ten wide; and from two wide.
        let along = |r0, x| along_circles([0.0, 0.0, r0], [0.0, 0.0, 10.0], [x, 0.0]).unwrap();
        assert!((along(0.0, 5.0) - 0.5).abs() < 1e-5);
        assert!((along(2.0, 6.0) - 0.5).abs() < 1e-5);
        // Towards a side: further along on the side it goes to is reached sooner.
        let leaning = |x| along_circles([-4.0, 0.0, 0.0], [0.0, 0.0, 10.0], [x, 0.0]).unwrap();
        assert!((leaning(10.0) - 1.0).abs() < 1e-5 && (leaning(-10.0) - 1.0).abs() < 1e-5);
        assert!(leaning(0.0) < 0.5);
    }

    #[test]
    fn several_characters_make_one_glyph() {
        // Without a colour face on the computer there is nothing to try.
        let Some(one) = shaped(&letters("👍")) else {
            return;
        };
        assert!(one.len() == 1 && one[0].colored);
        let count = |text: &str| shaped(&letters(text)).unwrap().iter().filter(|part| part.colored).count();
        assert_eq!(count("👍🏽"), 1);
        assert_ne!(shaped(&letters("👍🏽")).unwrap()[0].id, one[0].id);
        assert_eq!(count("👩\u{200D}💻"), 1);
        let drawn = drawn(one[0].id, 0.05, [255; 3]).unwrap();
        assert!(drawn.width > 50 && drawn.inks.iter().any(|ink| ink[3] > 0.99));
    }
}
