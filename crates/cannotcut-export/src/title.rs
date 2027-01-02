//! Text clips drawn: a title's words as a frame-sized picture with a see-through plane, the same
//! for the viewer and the film.

use std::ops::Range;

use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont, point};
use cannotcut_timeline::{Backdrop, Plate, Pose, Title, Unit, UnitLook, is_joined, units_of};

use crate::emoji::{self, Ink};
use crate::fonts::{fallback, load, title_face, unseen};

/// A title drawn as 4:2:0 planes, BT.709 limited range: luma, a (Cb, Cr) pair per two by two
/// pixels, and how much of each pixel the words cover, 0 to 255. Rows are packed.
pub struct TitlePicture {
    pub width: u32,
    pub height: u32,
    pub luma: Vec<u8>,
    pub chroma: Vec<u8>,
    pub alpha: Vec<u8>,
    /// Whether it has emoji in colours of their own; all of it is in the title's otherwise.
    pub colored: bool,
}

/// Draws `title` on a see-through picture of `size`, the frame's shape, its lines centred
/// across and the block of them centred up and down. Sides are rounded down to even numbers.
pub fn draw_title(title: &Title, size: (u32, u32)) -> TitlePicture {
    draw_posed_title(title, size, None)
}

/// How far each pixel of a drawn title is from its edge, in pixels, as [`signed_distances`] gives it: a
/// shape's is known from what it is, words' is worked out from how they were drawn.
///
/// [`signed_distances`]: crate::signed_distances
pub fn title_distances(title: &Title, alpha: &[u8], width: usize, height: usize) -> Vec<f32> {
    let Some(plate) = &title.plate else {
        return crate::signed_distances(alpha, width, height);
    };
    let mut field = vec![0.0f32; width * height];
    let (wide, high) = (plate.width * width as f32, plate.height * height as f32);
    cannotcut_media::spread(&mut field, width, |first, rows| {
        for (row, out) in rows.chunks_mut(width).enumerate() {
            let y = (first + row) as f32 + 0.5 - height as f32 / 2.0;
            for (column, out) in out.iter_mut().enumerate() {
                let x = column as f32 + 0.5 - width as f32 / 2.0;
                *out = plate.distance([x, y], wide, high);
            }
        }
    });
    field
}

/// How much of a picture of `size` the words of `title` at rest take up, each way from its
/// middle, with a little room round them: what is taken hold of to move them. All of it is 1.
pub fn title_content(title: &Title, size: (u32, u32)) -> [f32; 2] {
    /// Tall enough to tell where the words are.
    const HEIGHT: u32 = 360;
    /// The room round them, as a share of half the picture's height.
    const ROOM: f32 = 0.03;
    /// What there is of a title with nothing to see, to take hold of.
    const NOTHING: [f32; 4] = [-0.1, -0.05, 0.1, 0.05];
    if let Some(plate) = &title.plate {
        return [plate.width, plate.height];
    }
    let aspect = size.0.max(1) as f32 / size.1.max(1) as f32;
    let opaque = Title { color: [255; 4], ..title.clone() };
    let drawn = draw_title(&opaque, ((HEIGHT as f32 * aspect).round() as u32, HEIGHT));
    let found = crate::shape::content_box(&drawn.alpha, drawn.width as usize, drawn.height as usize);
    let [left, bottom, right, top] = found.unwrap_or(NOTHING);
    [
        (right.max(-left) + ROOM / aspect).min(1.0),
        (top.max(-bottom) + ROOM).min(1.0),
    ]
}

/// The room a title's words are set in, by the lines they fill rather than the letters there
/// are, so that lines of the same size have backdrops as high. It is in the middle of the frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    /// Its size, as shares of the frame's width and height.
    pub width: f32,
    pub height: f32,
    /// How high one line is, as a share of the frame's height.
    pub line: f32,
    /// How much of the words is seen, by their animators.
    pub seen: f32,
}

impl Block {
    /// That of `title` on a picture of `size`, as `pose` has it; None when there are no words.
    pub fn of(title: &Title, size: (u32, u32), pose: Option<&Pose>) -> Option<Self> {
        if title.plate.is_some() || title.text.trim().is_empty() {
            return None;
        }
        let (width, height) = (size.0.max(1) as f32, size.1.max(1) as f32);
        let px = PxScale::from(title.size * height);
        let mut faces = vec![(None, title_face(&title.font))];
        let rows = set_rows(title, &mut faces, width, px);
        let widest = rows.iter().map(|row| row_length(row)).fold(0.0, f32::max);
        let primary = faces[0].1.as_scaled(px);
        let block = (primary.height() + primary.line_gap()) * rows.len() as f32 - primary.line_gap();
        Some(Self {
            width: widest / width,
            height: block / height,
            line: primary.height() / height,
            seen: pose.map_or(1.0, Pose::most_seen),
        })
    }

    /// The box `backdrop` puts behind it in a frame `aspect` times as wide as high, and how
    /// opaque that is; None when nothing of it is seen.
    pub fn backdrop(&self, backdrop: &Backdrop, aspect: f32) -> Option<(Plate, f32)> {
        let opacity = backdrop.opacity * self.seen;
        if !backdrop.on || opacity <= 0.0 {
            return None;
        }
        let (side, top) = (2.0 * backdrop.side * self.line, 2.0 * backdrop.top * self.line);
        let mut plate = Plate {
            width: self.width + side / aspect,
            height: self.height + top,
            round: [0.0; 4],
            hides: None,
        }
        .within();
        // As round as one line's would be, however many there are.
        let radius = backdrop.round * (self.line + top) / 2.0;
        let most = (plate.width * aspect).min(plate.height) / 2.0;
        plate.round = [(radius / most).min(1.0); 4];
        Some((plate, opacity))
    }
}

/// A shape's cover, from its distances: its edge is a pixel wide.
fn draw_plate(title: &Title, width: usize, height: usize) -> Vec<f32> {
    let mut cover = title_distances(title, &[], width, height);
    cannotcut_media::spread(&mut cover, width, |_, rows| {
        rows.iter_mut().for_each(|value| *value = (0.5 - *value).clamp(0.0, 1.0));
    });
    cover
}

/// A glyph laid out: which character of the text it is, which of the faces in use it is from,
/// and where it sits at rest.
struct Laid {
    character: usize,
    face: usize,
    id: GlyphId,
    x: f32,
    advance: f32,
    baseline: f32,
    /// Drawn in its own colours rather than the title's.
    colored: bool,
}

/// A glyph of a line of a title: which character of the text it is, which of the faces it is
/// from, where across it starts and ends, and how far from there it is drawn.
#[derive(Clone, Copy)]
struct Set {
    character: usize,
    face: usize,
    id: GlyphId,
    start: f32,
    end: f32,
    offset: [f32; 2],
    colored: bool,
}

type Row = Vec<Set>;

fn row_length(row: &Row) -> f32 {
    row.last().map_or(0.0, |glyph| glyph.end) - row.first().map_or(0.0, |glyph| glyph.start)
}

/// How large emoji are beside how large their font makes them: about as high as a line, so that
/// those of two lines do not touch.
const EMOJI_SIZE: f32 = 0.78;

/// How many pixels a unit of the emoji `font` is at `px`.
fn emoji_unit(font: &FontArc, px: PxScale) -> f32 {
    EMOJI_SIZE * px.y / font.height_unscaled()
}

/// The lines of `title` on a picture `width` pixels wide, wrapped, each from wherever it starts.
/// Faces for characters the title's own lacks are added to `faces`.
fn set_rows(title: &Title, faces: &mut Vec<(Option<fontdb::ID>, FontArc)>, width: f32, px: PxScale) -> Vec<Row> {
    let widest = title.wrap.map(|wrap| wrap * width);
    let mut rows: Vec<Row> = Vec::new();
    let mut character = 0;
    for line in title.text.split('\n') {
        let mut glyphs = Vec::new();
        let mut blank = Vec::new();
        let mut caret = 0.0;
        let mut previous: Option<(usize, GlyphId)> = None;
        let letters: Vec<char> = line.chars().collect();
        let mut at = 0;
        while at < letters.len() {
            let letter = letters[at];
            // An emoji is as many characters as belong to it, one picture or more.
            let after = (at + 1..letters.len()).find(|next| !is_joined(&letters, *next)).unwrap_or(letters.len());
            if let Some((face, parts)) = emoji_for(faces, &letters[at..after]) {
                let unit = emoji_unit(&faces[face].1, px);
                for part in parts.iter() {
                    let end = caret + part.advance * unit;
                    glyphs.push(Set {
                        character,
                        face,
                        id: GlyphId(part.id),
                        start: caret,
                        end,
                        offset: [part.offset[0] * unit, -part.offset[1] * unit],
                        colored: part.colored,
                    });
                    blank.push(false);
                    caret = end;
                }
                previous = None;
                character += after - at;
                at = after;
                continue;
            }
            at += 1;
            if letter != '\r' {
                let (face, id) = glyph_for(faces, letter);
                let font = faces[face].1.as_scaled(px);
                if let Some((before, previous)) = previous
                    && before == face
                {
                    caret += font.kern(previous, id);
                }
                let end = caret + font.h_advance(id);
                glyphs.push(Set { character, face, id, start: caret, end, offset: [0.0; 2], colored: false });
                blank.push(letter.is_whitespace());
                caret = end;
                previous = Some((face, id));
            }
            character += 1;
        }
        // The line's end.
        character += 1;
        match widest {
            None => rows.push(glyphs),
            Some(widest) => {
                let spans: Vec<(f32, f32)> = glyphs.iter().map(|glyph| (glyph.start, glyph.end)).collect();
                rows.extend(wrapped(&spans, &blank, widest).into_iter().map(|row| glyphs[row].to_vec()));
            }
        }
    }
    rows
}

/// Draws `title` as [`draw_title`] does, each of its characters placed as `pose` has its units
/// at the moment: moved, scaled and turned about the middle of its unit, faded and blurred.
pub fn draw_posed_title(title: &Title, size: (u32, u32), pose: Option<&Pose>) -> TitlePicture {
    let width = (size.0 & !1).max(2);
    let height = (size.1 & !1).max(2);
    if title.plate.is_some() {
        let cover = draw_plate(title, width as usize, height as usize);
        return colored(title, width, height, &cover);
    }
    let mut cover = vec![0.0f32; width as usize * height as usize];
    // The title's face first; then, as characters it lacks come up, faces that have them.
    let mut faces: Vec<(Option<fontdb::ID>, FontArc)> = vec![(None, title_face(&title.font))];
    let px = PxScale::from(title.size * height as f32);
    // The lines are spaced as the title's own face spaces them.
    let primary = faces[0].1.clone();
    let scaled = primary.as_scaled(px);
    let line_height = scaled.height() + scaled.line_gap();
    let rows = set_rows(title, &mut faces, width as f32, px);
    let block = line_height * rows.len() as f32 - scaled.line_gap();
    let mut baseline = (height as f32 - block) / 2.0 + scaled.ascent();
    let mut laid = Vec::new();
    for row in rows {
        let start = row.first().map_or(0.0, |glyph| glyph.start);
        let left = (width as f32 - row_length(&row)) / 2.0 - start;
        laid.extend(row.into_iter().map(|glyph| Laid {
            character: glyph.character,
            face: glyph.face,
            id: glyph.id,
            x: left + glyph.start + glyph.offset[0],
            advance: glyph.end - glyph.start,
            baseline: baseline + glyph.offset[1],
            colored: glyph.colored,
        }));
        baseline += line_height;
    }

    let still = pose.is_none_or(Pose::is_rest);
    // The middle of each unit of each of the pose's layers, where it turns and scales about.
    let middles: Vec<Vec<[f32; 2]>> = match pose {
        Some(pose) if !still => pose
            .0
            .iter()
            .map(|layer| {
                let mut boxes = vec![[f32::MAX, f32::MAX, f32::MIN, f32::MIN]; layer.looks.len()];
                for glyph in &laid {
                    let Some(Some(unit)) = layer.of_character.get(glyph.character) else {
                        continue;
                    };
                    let right = glyph.x + glyph.advance;
                    let [left, top, far, bottom] = &mut boxes[*unit];
                    *left = left.min(glyph.x);
                    *far = far.max(right);
                    *top = top.min(glyph.baseline - scaled.ascent());
                    *bottom = bottom.max(glyph.baseline - scaled.descent());
                }
                boxes
                    .iter()
                    .map(|[left, top, right, bottom]| [(left + right) / 2.0, (top + bottom) / 2.0])
                    .collect()
            })
            .collect(),
        _ => Vec::new(),
    };

    let picture = (width as usize, height as usize);
    // The word being spoken is in a colour of its own.
    let lit = title.highlight.as_ref().and_then(|highlight| {
        let (words, _) = units_of(&title.text, Unit::Word);
        Some((words, highlight.word?, highlight.color.map(|channel| f32::from(channel) / 255.0)))
    });
    // What is drawn in colours of its own, over the letters; none of it until there is some.
    let mut inks: Option<Inks> = None;
    for glyph in &laid {
        let placed = glyph.id.with_scale_and_position(px, point(glyph.x, glyph.baseline));
        // Where the glyph goes from where it rests, how much of it is seen, how blurred.
        let mut placing = Placing::REST;
        if let Some(pose) = pose.filter(|_| !still) {
            for (layer, middles) in pose.0.iter().zip(&middles) {
                let Some(Some(unit)) = layer.of_character.get(glyph.character) else {
                    continue;
                };
                let look = layer.looks[*unit];
                placing = placing.then(&look, middles[*unit], height as f32);
            }
        }
        if placing.opacity <= 0.0 {
            continue;
        }
        if glyph.colored {
            let [red, green, blue, _] = title.color;
            if let Some(drawn) = emoji::drawn(glyph.id.0, emoji_unit(&faces[glyph.face].1, px), [red, green, blue]) {
                // On whole pixels, where it is as sharp as it was drawn.
                let at = [glyph.x.round() + drawn.left as f32, glyph.baseline.round() + drawn.top as f32];
                inks.get_or_insert_with(|| Inks::new(picture)).put(&drawn, at, &placing);
            }
            continue;
        }
        let Some(outlined) = faces[glyph.face].1.outline_glyph(placed) else {
            continue;
        };
        let bounds = outlined.px_bounds();
        let lit = lit.as_ref().filter(|(words, word, _)| words.get(glyph.character) == Some(&Some(*word)));
        let lit = lit.map(|(.., color)| *color);
        if let Some(color) = lit {
            inks.get_or_insert_with(|| Inks::new(picture)).ink = color;
        }
        if placing.is_still() {
            let opacity = placing.opacity;
            outlined.draw(|x, y, coverage| {
                let x = bounds.min.x as i64 + i64::from(x);
                let y = bounds.min.y as i64 + i64::from(y);
                if (0..i64::from(width)).contains(&x) && (0..i64::from(height)).contains(&y) {
                    let at = y as usize * width as usize + x as usize;
                    match inks.as_mut().filter(|_| lit.is_some()) {
                        Some(inks) => inks.cover(at, coverage * opacity),
                        // Where glyphs overlap, the more covered wins: no seams.
                        None => cover[at] = cover[at].max(coverage * opacity),
                    }
                }
            });
            continue;
        }
        // Drawn on its own first, with room round it to blur into, then placed.
        let pad = (placing.blur * 2.0).ceil() as usize + 1;
        let (own_width, own_height) = (
            bounds.width().ceil() as usize + 2 * pad,
            bounds.height().ceil() as usize + 2 * pad,
        );
        let mut own = vec![0.0f32; own_width * own_height];
        outlined.draw(|x, y, coverage| {
            let at = (y as usize + pad) * own_width + x as usize + pad;
            if let Some(cell) = own.get_mut(at) {
                *cell = cell.max(coverage);
            }
        });
        if placing.blur >= 0.5 {
            blur(&mut own, own_width, own_height, placing.blur);
        }
        let origin = [bounds.min.x - pad as f32, bounds.min.y - pad as f32];
        lay(picture, (own_width, own_height), origin, &placing, |at| [own[at]], |at, [coverage]| {
            match inks.as_mut().filter(|_| lit.is_some()) {
                Some(inks) => inks.cover(at, coverage),
                None => cover[at] = cover[at].max(coverage),
            }
        });
    }

    let mut drawn = colored(title, width, height, &cover);
    if let Some(inks) = inks {
        inks.onto(&mut drawn, &cover, title.color);
    }
    drawn
}

/// What of a title is in colours of its own: for each pixel its colours and how much of it is
/// seen, and the part of the picture there is any in (left, top, right, bottom).
struct Inks {
    size: (usize, usize),
    cells: Vec<Ink>,
    part: [usize; 4],
    /// What letters put in are coloured.
    ink: [f32; 3],
}

impl Inks {
    fn new(size: (usize, usize)) -> Self {
        Self { size, cells: vec![[0.0; 4]; size.0 * size.1], part: [size.0, size.1, 0, 0], ink: [0.0; 3] }
    }

    /// Has a letter cover the pixel `at` this much, unless another does more.
    fn cover(&mut self, at: usize, coverage: f32) {
        if coverage <= self.cells[at][3] {
            return;
        }
        let (x, y) = (at % self.size.0, at / self.size.0);
        let part = &mut self.part;
        *part = [part[0].min(x), part[1].min(y), part[2].max(x + 1), part[3].max(y + 1)];
        let [red, green, blue] = self.ink.map(|channel| channel * coverage);
        self.cells[at] = [red, green, blue, coverage];
    }

    /// Lays `drawn` over what there is, its top left corner at `origin` at rest.
    fn put(&mut self, drawn: &emoji::Drawn, origin: [f32; 2], placing: &Placing) {
        let (width, height) = self.size;
        let (cells, part) = (&mut self.cells, &mut self.part);
        let mut over = |at: usize, ink: Ink| {
            let (x, y) = (at % width, at / width);
            *part = [part[0].min(x), part[1].min(y), part[2].max(x + 1), part[3].max(y + 1)];
            let under = cells[at];
            cells[at] = std::array::from_fn(|channel| ink[channel] + under[channel] * (1.0 - ink[3]));
        };
        if placing.is_still() {
            let (left, top) = (origin[0] as i64, origin[1] as i64);
            for (at, ink) in drawn.inks.iter().enumerate().filter(|(_, ink)| ink[3] > 0.0) {
                let (x, y) = (left + (at % drawn.width) as i64, top + (at / drawn.width) as i64);
                if (0..width as i64).contains(&x) && (0..height as i64).contains(&y) {
                    over(y as usize * width + x as usize, ink.map(|channel| channel * placing.opacity));
                }
            }
            return;
        }
        // With room round it to blur into.
        let pad = (placing.blur * 2.0).ceil() as usize + 1;
        let (own_width, own_height) = (drawn.width + 2 * pad, drawn.height + 2 * pad);
        let own: [Vec<f32>; 4] = std::array::from_fn(|channel| {
            let mut plane = vec![0.0; own_width * own_height];
            for (row, inks) in drawn.inks.chunks_exact(drawn.width).enumerate() {
                let start = (row + pad) * own_width + pad;
                for (cell, ink) in plane[start..].iter_mut().zip(inks) {
                    *cell = ink[channel];
                }
            }
            if placing.blur >= 0.5 {
                blur(&mut plane, own_width, own_height, placing.blur);
            }
            plane
        });
        let origin = [origin[0] - pad as f32, origin[1] - pad as f32];
        let read = |at: usize| std::array::from_fn(|channel| own[channel][at]);
        lay(self.size, (own_width, own_height), origin, placing, read, |at, ink| {
            if ink[3] > 0.0 {
                over(at, ink);
            }
        });
    }

    /// Puts it over the letters of `drawn`, which cover each pixel as much as `cover` says in
    /// `color`.
    fn onto(&self, drawn: &mut TitlePicture, cover: &[f32], color: [u8; 4]) {
        /// How far colours go on past the edge of what is seen, in pixels: the picture is read
        /// between its pixels, and its colours at half its size.
        const PAST: usize = 2;
        let (width, height) = self.size;
        let [left, top, right, bottom] = self.part;
        if left >= right {
            return;
        }
        // Whole pairs of pixels each way, as colours are kept for.
        let (left, top) = (left.saturating_sub(PAST) & !1, top.saturating_sub(PAST) & !1);
        let (right, bottom) = ((right + PAST + 1).min(width) & !1, (bottom + PAST + 1).min(height) & !1);
        let [red, green, blue, opacity] = color;
        let words = [red, green, blue].map(|channel| f32::from(channel) / 255.0);
        // The colours as multiplied by how much is seen, letters and all.
        let both = |x: usize, y: usize| -> Ink {
            let (ink, cover) = (self.cells[y * width + x], cover[y * width + x].clamp(0.0, 1.0) * (1.0 - self.cells[y * width + x][3]));
            [ink[0] + words[0] * cover, ink[1] + words[1] * cover, ink[2] + words[2] * cover, ink[3] + cover]
        };
        let sum = |a: Ink, b: Ink| -> Ink { std::array::from_fn(|channel| a[channel] + b[channel]) };
        let plain = |ink: Ink| [0, 1, 2].map(|channel| (ink[channel] / ink[3]).clamp(0.0, 1.0));
        const SEEN: f32 = 1.0 / 512.0;
        // Each pixel's colour: where nothing is seen, that of what is seen near by.
        let wide = right - left;
        let mut inks: Vec<([f32; 3], f32)> = Vec::with_capacity(wide * (bottom - top));
        for y in top..bottom {
            for x in left..right {
                let own = both(x, y);
                if own[3] > SEEN {
                    inks.push((plain(own), own[3]));
                    continue;
                }
                let near = (y.saturating_sub(PAST)..(y + PAST + 1).min(height))
                    .flat_map(|y| (x.saturating_sub(PAST)..(x + PAST + 1).min(width)).map(move |x| (x, y)))
                    .fold([0.0; 4], |near, (x, y)| sum(near, both(x, y)));
                inks.push((if near[3] > SEEN { plain(near) } else { words }, own[3]));
            }
        }
        let bytes = |color: [f32; 3]| color.map(|channel| (channel * 255.0).round() as u8);
        for (at, (color, seen)) in inks.iter().enumerate() {
            let place = (top + at / wide) * width + left + at % wide;
            drawn.luma[place] = to_yuv(bytes(*color)).0;
            drawn.alpha[place] = (seen.clamp(0.0, 1.0) * f32::from(opacity)).round() as u8;
        }
        for y in (0..bottom - top).step_by(2) {
            for x in (0..wide).step_by(2) {
                let four = [y * wide + x, y * wide + x + 1, (y + 1) * wide + x, (y + 1) * wide + x + 1];
                let whole = four.into_iter().fold([0.0; 4], |whole, at| {
                    let (color, seen) = inks[at];
                    // One not seen counts next to nothing beside one that is.
                    let share = seen + 1e-3;
                    sum(whole, [color[0] * share, color[1] * share, color[2] * share, share])
                });
                let (_, blue, red) = to_yuv(bytes(plain(whole)));
                let place = (top + y) / 2 * width + left + x;
                drawn.chroma[place..place + 2].copy_from_slice(&[blue, red]);
            }
        }
        drawn.colored = true;
    }
}

/// The picture of a title that covers each pixel as much as `cover` says, 0 to 1.
fn colored(title: &Title, width: u32, height: u32, cover: &[f32]) -> TitlePicture {
    let [red, green, blue, opacity] = title.color;
    let (y, cb, cr) = to_yuv([red, green, blue]);
    let mut alpha = vec![0u8; cover.len()];
    cannotcut_media::spread(&mut alpha, width as usize, |first, rows| {
        for (out, coverage) in rows.iter_mut().zip(&cover[first * width as usize..]) {
            *out = (coverage.clamp(0.0, 1.0) * f32::from(opacity)).round() as u8;
        }
    });
    let pixels = width as usize * height as usize;
    TitlePicture {
        width,
        height,
        luma: vec![y; pixels],
        chroma: [cb, cr].repeat(pixels / 4),
        alpha,
        colored: false,
    }
}

/// The rows a line is broken into to stay within `widest`: which of its letters are in each, the
/// spaces between rows in none. `spans` is where each letter starts and ends, `blank` which are
/// spaces. The rows are made about as long as each other, so no last word is left on its own.
fn wrapped(spans: &[(f32, f32)], blank: &[bool], widest: f32) -> Vec<Range<usize>> {
    let rows = broken(spans, blank, widest);
    if rows.len() < 2 {
        return rows;
    }
    // The narrowest that takes no more rows; not so narrow that a word would be cut.
    let words = spans.iter().zip(blank).collect::<Vec<_>>();
    let longest = words
        .split(|(_, blank)| **blank)
        .filter_map(|word| Some(word.last()?.0.1 - word.first()?.0.0))
        .fold(0.0f32, f32::max);
    let (mut low, mut high) = (longest.min(widest), widest);
    for _ in 0..12 {
        let middle = (low + high) / 2.0;
        if broken(spans, blank, middle).len() <= rows.len() {
            high = middle;
        } else {
            low = middle;
        }
    }
    broken(spans, blank, high)
}

/// The rows of [`wrapped`], each as long as `widest` lets it be. A word wider than that is cut.
fn broken(spans: &[(f32, f32)], blank: &[bool], widest: f32) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut start = 0;
    let mut at = 0;
    // Where the row can end: before the last space met, once there is a word before it.
    let mut end = None;
    while at < spans.len() {
        if blank[at] {
            if at == start {
                // A row does not start with the space it was broken at.
                start += if rows.is_empty() { 0 } else { 1 };
            } else if !blank[at - 1] {
                end = Some(at);
            }
        } else if spans[at].1 - spans[start].0 > widest && at > start {
            let row_end = end.take().unwrap_or(at);
            rows.push(start..row_end);
            start = row_end;
            while start < spans.len() && blank[start] {
                start += 1;
            }
            at = start;
            continue;
        }
        at += 1;
    }
    if start < spans.len() || rows.is_empty() {
        rows.push(start..spans.len());
    }
    rows
}

/// The face among `faces` that has `letter`, and its glyph: the title's own face when it has
/// it, or when nothing else does (its "missing" box then); else an installed face that has it,
/// added to `faces` when it is not there yet.
fn glyph_for(faces: &mut Vec<(Option<fontdb::ID>, FontArc)>, letter: char) -> (usize, GlyphId) {
    let own = faces[0].1.glyph_id(letter);
    if own.0 != 0 || unseen(letter) {
        return (0, own);
    }
    let Some((id, font)) = fallback(letter) else {
        return (0, own);
    };
    let face = place_of(faces, id, font);
    (face, faces[face].1.glyph_id(letter))
}

/// Which of `faces` the installed face `id` is, `font`: added when it is not there yet.
fn place_of(faces: &mut Vec<(Option<fontdb::ID>, FontArc)>, id: fontdb::ID, font: FontArc) -> usize {
    faces.iter().position(|(known, _)| *known == Some(id)).unwrap_or_else(|| {
        faces.push((Some(id), font));
        faces.len() - 1
    })
}

/// The glyphs `letters` is drawn with as an emoji in colour, and which of `faces` they are from.
fn emoji_for(
    faces: &mut Vec<(Option<fontdb::ID>, FontArc)>,
    letters: &[char],
) -> Option<(usize, std::sync::Arc<Vec<emoji::Part>>)> {
    let parts = emoji::shaped(letters)?;
    let id = emoji::face_id()?;
    Some((place_of(faces, id, load(id)?), parts))
}

/// Where a glyph goes from where it rests: a 2x2 matrix row by row and an offset, in pixels
/// of the picture; how much of it is seen, and how blurred it is, in pixels.
#[derive(Clone, Copy)]
struct Placing {
    matrix: [f32; 4],
    offset: [f32; 2],
    opacity: f32,
    blur: f32,
}

impl Placing {
    const REST: Placing = Placing {
        matrix: [1.0, 0.0, 0.0, 1.0],
        offset: [0.0, 0.0],
        opacity: 1.0,
        blur: 0.0,
    };

    fn is_still(&self) -> bool {
        self.matrix == Self::REST.matrix && self.offset == [0.0, 0.0] && self.blur < 0.5
    }

    /// This, then a unit's `look`: scaled and turned about `middle`, then moved; sizes are
    /// shares of a picture `height` pixels high.
    fn then(&self, look: &UnitLook, middle: [f32; 2], height: f32) -> Placing {
        let (sin, cos) = look.rotation.to_radians().sin_cos();
        // Screen y goes down, so this turns clockwise.
        let [t, u, v, w] = [cos * look.scale, -sin * look.scale, sin * look.scale, cos * look.scale];
        let [a, b, c, d] = self.matrix;
        let matrix = [t * a + u * c, t * b + u * d, v * a + w * c, v * b + w * d];
        // A point goes to turn * (where it was - middle) + middle + the move.
        let [x, y] = self.offset;
        let (x, y) = (x - middle[0], y - middle[1]);
        let offset = [
            t * x + u * y + middle[0] + look.dx * height,
            v * x + w * y + middle[1] + look.dy * height,
        ];
        Placing {
            matrix,
            offset,
            opacity: self.opacity * look.opacity,
            blur: self.blur + look.blur * height,
        }
    }
}

/// Spreads `cells` (`width` by `height`) by about `radius`: three passes of a box blur each
/// way, close to a Gaussian.
fn blur(cells: &mut [f32], width: usize, height: usize, radius: f32) {
    let reach = ((radius / 3.0f32.sqrt()).round() as usize).max(1);
    let mut line = Vec::new();
    let mut out = Vec::new();
    for _ in 0..3 {
        for y in 0..height {
            line.clear();
            line.extend_from_slice(&cells[y * width..(y + 1) * width]);
            box_pass(&line, &mut cells[y * width..(y + 1) * width], reach);
        }
        for x in 0..width {
            line.clear();
            line.extend((0..height).map(|y| cells[y * width + x]));
            out.clear();
            out.resize(height, 0.0);
            box_pass(&line, &mut out, reach);
            for (y, value) in out.iter().enumerate() {
                cells[y * width + x] = *value;
            }
        }
    }
}

/// The mean of `values` within `reach` of each place, into `out`.
fn box_pass(values: &[f32], out: &mut [f32], reach: usize) {
    let count = values.len();
    let span = (2 * reach + 1) as f32;
    let mut sum: f32 = values.iter().take(reach + 1).sum();
    for (at, cell) in out.iter_mut().enumerate() {
        *cell = sum / span;
        if at + reach + 1 < count {
            sum += values[at + reach + 1];
        }
        if at >= reach {
            sum -= values[at - reach];
        }
    }
}

/// Lays a glyph drawn on its own, its top left corner at `origin` where it rests in the picture,
/// placed by `placing`: `own` gives each of its cells, and `put` takes what comes to each pixel.
fn lay<const N: usize>(
    (width, height): (usize, usize),
    (own_width, own_height): (usize, usize),
    origin: [f32; 2],
    placing: &Placing,
    own: impl Fn(usize) -> [f32; N],
    mut put: impl FnMut(usize, [f32; N]),
) {
    let [a, b, c, d] = placing.matrix;
    let determinant = a * d - b * c;
    if determinant.abs() < 1e-6 {
        return;
    }
    let inverse = [d / determinant, -b / determinant, -c / determinant, a / determinant];
    let place = |[x, y]: [f32; 2]| {
        [a * x + b * y + placing.offset[0], c * x + d * y + placing.offset[1]]
    };
    let corners = [
        origin,
        [origin[0] + own_width as f32, origin[1]],
        [origin[0], origin[1] + own_height as f32],
        [origin[0] + own_width as f32, origin[1] + own_height as f32],
    ]
    .map(place);
    let low = |axis: usize| corners.iter().map(|corner| corner[axis]).fold(f32::MAX, f32::min);
    let high = |axis: usize| corners.iter().map(|corner| corner[axis]).fold(f32::MIN, f32::max);
    let left = low(0).floor().max(0.0) as usize;
    let right = (high(0).ceil().max(0.0) as usize).min(width);
    let top = low(1).floor().max(0.0) as usize;
    let bottom = (high(1).ceil().max(0.0) as usize).min(height);
    let read = |x: i64, y: i64| {
        if x < 0 || y < 0 || x >= own_width as i64 || y >= own_height as i64 {
            [0.0; N]
        } else {
            own(y as usize * own_width + x as usize)
        }
    };
    let between = |a: [f32; N], b: [f32; N], share: f32| -> [f32; N] {
        std::array::from_fn(|channel| a[channel] + (b[channel] - a[channel]) * share)
    };
    for y in top..bottom {
        for x in left..right {
            // Back to the glyph's own drawing, between four of its cells.
            let px = x as f32 + 0.5 - placing.offset[0];
            let py = y as f32 + 0.5 - placing.offset[1];
            let rest_x = inverse[0] * px + inverse[1] * py - origin[0] - 0.5;
            let rest_y = inverse[2] * px + inverse[3] * py - origin[1] - 0.5;
            let (column, row) = (rest_x.floor(), rest_y.floor());
            let (across, down) = (rest_x - column, rest_y - row);
            let (column, row) = (column as i64, row as i64);
            let upper = between(read(column, row), read(column + 1, row), across);
            let lower = between(read(column, row + 1), read(column + 1, row + 1), across);
            put(y * width + x, between(upper, lower, down).map(|value| value * placing.opacity));
        }
    }
}

/// A gamma-encoded colour as BT.709 limited-range samples.
pub fn to_yuv([red, green, blue]: [u8; 3]) -> (u8, u8, u8) {
    let [red, green, blue] = [red, green, blue].map(|value| f32::from(value) / 255.0);
    let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    let blue_difference = (blue - luma) / 1.8556;
    let red_difference = (red - luma) / 1.5748;
    let code = |value: f32| value.round().clamp(0.0, 255.0) as u8;
    (
        code(16.0 + 219.0 * luma),
        code(128.0 + 224.0 * blue_difference),
        code(128.0 + 224.0 * red_difference),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backdrop_fits_the_words_and_is_as_high_for_each_line() {
        let size = (1920, 1080);
        let aspect = 1920.0 / 1080.0;
        let set = Backdrop { on: true, side: 0.5, top: 0.25, round: 1.0, ..Backdrop::NONE };
        let block = |text: &str| Block::of(&Title { size: 0.1, ..Title::new(text) }, size, None).unwrap();
        let plate = |text: &str| block(text).backdrop(&set, aspect).unwrap().0;
        // As high with letters that hang down as without, and longer for longer words.
        let (short, long) = (plate("nun"), plate("Klik Export, gypsy"));
        assert_eq!(short.height, long.height);
        assert!((short.height - 0.15).abs() < 1e-4, "{}", short.height);
        assert!(long.width > short.width);
        assert_eq!(short.round, [1.0; 4]);
        // The letters are inside it, with the room asked for beside them.
        let title = Title { size: 0.1, ..Title::new("Klik Export, gypsy") };
        let [wide, high] = title_content(&title, size);
        assert!(long.width > wide && long.height > high - 0.03);
        assert!((long.width - block("Klik Export, gypsy").width - 0.1 / aspect).abs() < 1e-4);
        // Two lines: higher, its corners no rounder.
        let two = plate("Klik\nExport");
        assert!(two.height > short.height + 0.09);
        assert!((two.round[0] * two.height - short.round[0] * short.height).abs() < 1e-3);
        // Off, for a shape, or with nothing written, there is none.
        assert!(block("a").backdrop(&Backdrop { on: false, ..set }, aspect).is_none());
        assert!(Block::of(&Title::new("  "), size, None).is_none());
        let plate = Plate { width: 0.2, height: 0.2, round: [0.0; 4], hides: None };
        assert!(Block::of(&Title::shape(plate), size, None).is_none());
    }

    #[test]
    fn a_backdrop_comes_with_the_first_letter() {
        use cannotcut_timeline::{Animator, Slot, TextAnimation, pose};
        let mut animation = TextAnimation::NONE;
        animation.set(Slot::In, Some(Animator { opacity: 0.0, ..Animator::STILL }));
        let seen = |at: f32| pose("abcd", &animation, at, 10.0).most_seen();
        assert_eq!(seen(0.0), 0.0);
        assert_eq!(seen(9.0), 1.0);
        let (early, later) = (seen(0.05), seen(0.2));
        assert!(early > 0.0 && early <= later, "{early} {later}");
    }

    #[test]
    fn words_are_drawn_in_the_middle_of_the_frame() {
        let picture = draw_title(&Title::new("HI"), (320, 180));
        assert_eq!((picture.width, picture.height), (320, 180));
        assert_eq!(picture.alpha.len(), 320 * 180);
        assert_eq!(picture.chroma.len(), 320 * 180 / 2);
        let covered = |x: usize, y: usize| picture.alpha[y * 320 + x];
        // Nothing at the corners, something across the middle.
        assert_eq!(covered(0, 0), 0);
        assert_eq!(covered(319, 179), 0);
        assert!((140..180).any(|x| covered(x, 90) == 255));
        // White, in limited range.
        assert_eq!((picture.luma[0], picture.chroma[0], picture.chroma[1]), (235, 128, 128));
    }

    /// `text` as letters a tenth wide each, broken into rows no wider than `widest`.
    fn rows_of(text: &str, widest: f32) -> Vec<&str> {
        let spans: Vec<(f32, f32)> = (0..text.len()).map(|at| (at as f32 / 10.0, (at + 1) as f32 / 10.0)).collect();
        let blank: Vec<bool> = text.chars().map(char::is_whitespace).collect();
        wrapped(&spans, &blank, widest).into_iter().map(|row| &text[row]).collect()
    }

    #[test]
    fn long_lines_go_on_in_the_next_about_as_long_as_each_other() {
        assert_eq!(rows_of("short enough", 2.0), ["short enough"]);
        // Filled up, the second row would be "road" alone.
        assert_eq!(rows_of("so dinner was just across the road", 3.05), ["so dinner was just", "across the road"]);
        assert_eq!(rows_of("one two  three", 0.65), ["one", "two", "three"]);
        // A word too long for a row is cut; the rest is not.
        assert_eq!(rows_of("a aaaaaaaa b", 0.45), ["a", "aaaa", "aaaa", "b"]);
        assert_eq!(rows_of("", 1.0), [""]);
        assert_eq!(rows_of("trailing ", 0.85), ["trailing "]);
    }

    #[test]
    fn words_stay_within_the_width_they_wrap_to() {
        let mut title = Title::new("she was already waiting right at the exit");
        let (width, height) = (270, 480);
        let across = |title: &Title| {
            let alpha = draw_title(title, (width, height)).alpha;
            let inked = |x: usize| (0..height as usize).any(|y| alpha[y * width as usize + x] > 0);
            let columns: Vec<usize> = (0..width as usize).filter(|x| inked(*x)).collect();
            (columns[0], *columns.last().unwrap())
        };
        title.size = 0.05;
        title.wrap = Some(0.6);
        let (left, right) = across(&title);
        assert!(right - left <= 162 + 2, "{left} to {right}");
        // In the middle, as a line on its own is.
        assert!((left as i64 - (269 - right as i64)).abs() <= 3, "{left} to {right}");
        // Lines as they are written when it does not wrap: this one runs off the frame.
        title.wrap = None;
        title.size = 0.08;
        assert_eq!(across(&title), (0, 269));
        // A line that fits is drawn as it is without wrapping.
        let short = Title { text: "hello".to_string(), wrap: Some(0.9), ..title.clone() };
        let plain = Title { wrap: None, ..short.clone() };
        assert_eq!(draw_title(&short, (width, height)).alpha, draw_title(&plain, (width, height)).alpha);
    }

    #[test]
    fn posed_words_move_fade_and_hide_as_their_units_do() {
        use cannotcut_timeline::{Animator, Curve, Slot, TextAnimation, pose};
        let title = Title::new("HI");
        let still = draw_title(&title, (320, 180));
        let mut animation = TextAnimation::NONE;
        // The letters appear one after the other, as typed.
        animation.set(
            Slot::In,
            Some(Animator {
                opacity: 0.0,
                overlap: 0.0,
                duration: 2.0,
                curve: Curve::Step,
                ..Animator::STILL
            }),
        );
        let at_rest = pose("HI", &animation, 5.0, 10.0);
        assert_eq!(draw_posed_title(&title, (320, 180), Some(&at_rest)).alpha, still.alpha);
        let covered = |picture: &TitlePicture| picture.alpha.iter().filter(|a| **a > 0).count();
        let halfway = draw_posed_title(&title, (320, 180), Some(&pose("HI", &animation, 1.0, 10.0)));
        assert!(covered(&halfway) > 0 && covered(&halfway) < covered(&still) * 3 / 4);
        let rows = |picture: &TitlePicture, from: usize, to: usize| {
            (from..to).any(|row| picture.alpha[row * 320..(row + 1) * 320].iter().any(|a| *a > 0))
        };
        // All of it moved a quarter of the frame down: drawn lower.
        let mut moving = TextAnimation::NONE;
        moving.set(
            Slot::In,
            Some(Animator {
                move_y: 0.25,
                overlap: 1.0,
                curve: Curve::Linear,
                ..Animator::STILL
            }),
        );
        let lower = draw_posed_title(&title, (320, 180), Some(&pose("HI", &moving, 0.0, 10.0)));
        assert!(rows(&still, 85, 95) && !rows(&still, 150, 160));
        assert!(rows(&lower, 130, 140) && !rows(&lower, 75, 85));
    }

    #[test]
    fn a_shape_is_measured_in_pixels_as_words_are() {
        let plate = cannotcut_timeline::Plate { width: 0.5, height: 0.5, round: [0.0; 4], hides: None };
        let title = Title::shape(plate);
        let alpha = draw_title(&title, (320, 180)).alpha;
        let known = title_distances(&title, &alpha, 320, 180);
        let worked = crate::signed_distances(&alpha, 320, 180);
        // Straight out from a side, where both are exact.
        for x in [10, 60, 79, 80, 100] {
            let at = 90 * 320 + x;
            assert!((known[at] - worked[at]).abs() < 0.51, "{x}: {} {}", known[at], worked[at]);
        }
    }

    #[test]
    fn words_are_taken_hold_of_where_they_are() {
        let content = |text: &str| title_content(&Title::new(text), (1920, 1080));
        let [wide, high] = content("and the last");
        assert!((0.1..0.6).contains(&wide) && (0.05..0.25).contains(&high), "{wide} {high}");
        // More words, more room; more lines, taller.
        assert!(content("and the last time")[0] > wide);
        assert!(content("and\nthe last")[1] > high && content("and\nthe last")[0] < wide);
        // Words nobody sees can still be taken hold of.
        let faint = Title { color: [255, 255, 255, 0], ..Title::new("and the last") };
        assert_eq!(title_content(&faint, (1920, 1080)), [wide, high]);
        assert!(content("")[0] > 0.05);
        // All the letters are in it.
        let title = Title::new("gypsy Quay");
        let [wide, high] = title_content(&title, (640, 360));
        let alpha = draw_title(&title, (640, 360)).alpha;
        let [left, bottom, right, top] = crate::shape::content_box(&alpha, 640, 360).unwrap();
        assert!(left >= -wide && right <= wide && bottom >= -high && top <= high);
    }

    #[test]
    fn several_lines_stack_up() {
        let one = draw_title(&Title::new("A"), (200, 400));
        let two = draw_title(&Title::new("A\nA"), (200, 400));
        let rows = |picture: &TitlePicture| {
            (0..400)
                .filter(|row| picture.alpha[row * 200..(row + 1) * 200].iter().any(|a| *a > 0))
                .count()
        };
        assert!(rows(&two) > rows(&one) * 2 - 4, "{} {}", rows(&one), rows(&two));
    }

    #[test]
    fn characters_the_face_lacks_come_from_an_installed_one() {
        // Oswald has no arrows or ticks: drawn from another face, they differ from the empty
        // box it draws for what nothing has.
        let drawn = |text: &str| draw_title(&Title::new(text), (640, 360)).alpha;
        let boxed = drawn("\u{10FFFD}");
        assert!(boxed.iter().any(|a| *a > 128));
        for letter in ["→", "✓", "★"] {
            assert_ne!(drawn(letter), boxed, "{letter} was drawn as the missing box");
        }
    }

    /// How red, green and blue the picture is at a pixel, and how much of it is seen.
    fn color_at(picture: &TitlePicture, x: usize, y: usize) -> ([f32; 3], u8) {
        let wide = picture.width as usize;
        let luma = (f32::from(picture.luma[y * wide + x]) - 16.0) / 219.0;
        let pair = y / 2 * wide + (x & !1);
        let [blue, red] = [0, 1].map(|channel| (f32::from(picture.chroma[pair + channel]) - 128.0) / 224.0);
        let (red, blue) = (luma + 1.5748 * red, luma + 1.8556 * blue);
        ([red, (luma - 0.2126 * red - 0.0722 * blue) / 0.7152, blue], picture.alpha[y * wide + x])
    }

    #[test]
    fn an_emoji_has_its_own_colours_and_the_words_theirs() {
        const SIZE: (u32, u32) = (640, 360);
        let title = Title { size: 0.3, ..Title::new("HI \u{2764}\u{FE0F}") };
        let drawn = draw_title(&title, SIZE);
        if !drawn.colored {
            // No face on this computer has them.
            return;
        }
        let seen: Vec<(usize, [f32; 3])> = (0..SIZE.0 as usize * SIZE.1 as usize)
            .filter_map(|at| {
                let (color, alpha) = color_at(&drawn, at % SIZE.0 as usize, at / SIZE.0 as usize);
                (alpha > 250).then_some((at % SIZE.0 as usize, color))
            })
            .collect();
        let red = |[red, green, blue]: [f32; 3]| red > 0.7 && green < 0.4 && blue < 0.4;
        let white = |color: [f32; 3]| color.iter().all(|channel| *channel > 0.97);
        let edge = seen.iter().filter(|(_, color)| red(*color)).map(|(x, _)| *x).min().unwrap();
        assert!(seen.iter().filter(|(_, color)| red(*color)).count() > 1000);
        // Left of the heart, past the gap before it, are the words, white all through. The heart
        // may have a dark rim.
        let empty = |x: &usize| (0..SIZE.1 as usize).all(|y| color_at(&drawn, *x, y).1 == 0);
        let gap = (0..edge).rev().find(empty).unwrap();
        let words: Vec<_> = seen.iter().filter(|(x, _)| *x < gap).collect();
        assert!(words.len() > 1000 && words.iter().all(|(_, color)| white(*color)));
        // Just past its edge nothing is seen, but what is there is red, not the words' white.
        let (across, down) = (edge + 20, SIZE.1 as usize / 2);
        let out = (edge.saturating_sub(40)..across).rev().find(|x| color_at(&drawn, *x, down).1 == 0).unwrap();
        assert!(!white(color_at(&drawn, out, down).0), "{:?}", color_at(&drawn, out, down));
        // Words alone are in one colour, whatever mark for emoji is in them.
        assert!(!draw_title(&Title::new("HI \u{2764}"), SIZE).colored);
        // As see-through as the title is.
        let faint = draw_title(&Title { color: [255, 255, 255, 128], ..title.clone() }, SIZE);
        assert_eq!(faint.alpha.iter().max(), Some(&128));
    }

    #[test]
    fn the_word_being_spoken_has_a_colour_of_its_own() {
        use cannotcut_timeline::{Animator, Highlight, Slot, TextAnimation, pose};
        let size = (1280, 720);
        let words = Title { size: 0.2, ..Title::new("HHH HHH HHH") };
        let spoken = |word| Title {
            highlight: Some(Highlight { color: [255, 120, 0], word: Some(word), ..Highlight::new() }),
            ..words.clone()
        };
        let plain = draw_title(&words, size);
        // How many pixels of each third of the words are orange, and how many white.
        let counted = |drawn: &TitlePicture| {
            let columns = (0..1280).filter(|x| (0..720).any(|y| drawn.alpha[y * 1280 + x] > 200));
            let (left, right) = (columns.clone().min().unwrap(), columns.max().unwrap() + 1);
            [0, 1, 2].map(|third| {
                let wide = (right - left) / 3;
                let (mut orange, mut white) = (0, 0);
                for (x, y) in (0..720).flat_map(|y| (left + third * wide..left + (third + 1) * wide).map(move |x| (x, y))) {
                    let ([red, green, blue], seen) = color_at(drawn, x, y);
                    if seen == 255 {
                        orange += i32::from((red - 1.0).abs() < 0.06 && (green - 0.47).abs() < 0.08 && blue < 0.1);
                        white += i32::from(red.min(green).min(blue) > 0.93);
                    }
                }
                (orange, white)
            })
        };
        for word in 0..3 {
            let drawn = draw_title(&spoken(word), size);
            // The same letters as without, all of the one word in its colour and the others not.
            assert!(drawn.alpha.iter().zip(&plain.alpha).all(|(lit, was)| lit.abs_diff(*was) <= 1));
            for (third, (orange, white)) in counted(&drawn).into_iter().enumerate() {
                let (most, none) = if third == word { (orange, white) } else { (white, orange) };
                assert!(most > 2000 && none == 0, "word {word}, {third}: {orange} orange, {white} white");
            }
        }
        // Moved by an animator it is still the one.
        let mut animation = TextAnimation::NONE;
        animation.set(Slot::In, Some(Animator { rotation: 20.0, blur: 0.002, ..Animator::STILL }));
        let title = spoken(1);
        let turned = draw_posed_title(&title, size, Some(&pose(&title.text, &animation, 0.3, 3.0)));
        let [first, middle, last] = counted(&turned);
        assert!(middle.0 > 1000 && first.0 == 0 && last.0 == 0 && first.1 > 1000);
    }

    #[test]
    fn emoji_move_turn_and_blur_as_letters_do() {
        use cannotcut_timeline::{Animator, Curve, Slot, TextAnimation, pose};
        const SIZE: (u32, u32) = (320, 180);
        // A family is one letter to an animator, though it is written with five characters.
        let text = "\u{1F469}\u{200D}\u{1F469}\u{200D}\u{1F466}";
        let title = Title { size: 0.3, ..Title::new(text) };
        let still = draw_title(&title, SIZE);
        if !still.colored {
            return;
        }
        let mut animation = TextAnimation::NONE;
        let start = Animator { move_y: 0.25, rotation: 40.0, blur: 0.01, curve: Curve::Linear, ..Animator::STILL };
        animation.set(Slot::In, Some(start));
        let at = |seconds: f32| pose(text, &animation, seconds, 10.0);
        assert_eq!(at(0.0).0[0].looks.len(), 1);
        let moved = draw_posed_title(&title, SIZE, Some(&at(0.0)));
        let middle = |picture: &TitlePicture| {
            let (mut sum, mut whole) = (0.0, 0.0);
            for (place, alpha) in picture.alpha.iter().enumerate() {
                sum += f64::from(*alpha) * (place / SIZE.0 as usize) as f64;
                whole += f64::from(*alpha);
            }
            (sum / whole, whole)
        };
        let ((rest, whole), (lower, as_much)) = (middle(&still), middle(&moved));
        assert!((lower - rest - 45.0).abs() < 3.0, "{rest} {lower}");
        assert!((as_much / whole - 1.0).abs() < 0.05, "{whole} {as_much}");
        assert!(moved.colored && draw_posed_title(&title, SIZE, Some(&at(5.0))).alpha == still.alpha);
    }

    #[test]
    fn colours_become_limited_range_samples() {
        assert_eq!(to_yuv([0, 0, 0]), (16, 128, 128));
        assert_eq!(to_yuv([255, 0, 0]), (63, 102, 240));
    }
}
