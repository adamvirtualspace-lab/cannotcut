//! How a camera shook: what moved from each frame of a clip to the next, all of the picture
//! together. Corners all over a small copy of a frame are looked for in the next one, and the one
//! movement most of them agree on is the camera's; what moves by itself is outvoted.

use std::ops::RangeInclusive;
use std::path::Path;

use crate::{ClipReader, Error, FilmPicture};

/// The longest side of the copies looked at.
const SIDE: u32 = 480;
/// One corner is looked for in each of these.
const CELL: usize = 28;
/// How far round a corner is compared.
const AROUND: i32 = 5;
const LEVELS: usize = 4;
/// Corners that end up this near, in pixels of the copy, to where a movement takes them agree
/// with it.
const NEAR: f32 = 0.7;

/// What was measured of a clip.
pub struct Measured {
    /// The size of its pictures.
    pub size: (u32, u32),
    /// From each frame to the next: how far everything moved across and up, in heights of the
    /// picture, how far it turned anticlockwise, in radians, and the logarithm of how much it
    /// grew, both about the middle.
    pub moves: Vec<[f32; 4]>,
}

/// Measures the frames `frames` of the clip at `path`. `told` is told how far it is, 0 to 1, and
/// says whether to go on; None when it did not.
pub fn measure_shake(path: &Path, frames: RangeInclusive<i64>, told: &dyn Fn(f32) -> bool) -> Result<Option<Measured>, Error> {
    let mut reader = ClipReader::open(path, true)?;
    let size = reader.size();
    let (width, height) = crate::fit(size.0, size.1, SIDE, SIDE);
    let mut picture = FilmPicture::blank(width, height);
    let count = (frames.end() - frames.start() + 1).max(1) as f32;
    let mut before: Option<Vec<Level>> = None;
    let mut moves = Vec::new();
    for frame in frames.clone() {
        if !told((frame - frames.start()) as f32 / count) {
            return Ok(None);
        }
        if !reader.draw(frame.max(0) as u64, &mut picture)? {
            break;
        }
        let now = pyramid(picture.luma());
        if let Some(before) = &before {
            moves.push(movement(before, &now));
        }
        before = Some(now);
    }
    Ok(Some(Measured { size, moves }))
}

/// A picture's brightness, row by row.
struct Level {
    width: usize,
    height: usize,
    values: Vec<f32>,
}

impl Level {
    fn at(&self, x: i32, y: i32) -> f32 {
        let (x, y) = (x.clamp(0, self.width as i32 - 1), y.clamp(0, self.height as i32 - 1));
        self.values[y as usize * self.width + x as usize]
    }

    fn between(&self, x: f32, y: f32) -> f32 {
        let (left, top) = (x.floor(), y.floor());
        let (across, down) = (x - left, y - top);
        let (left, top) = (left as i32, top as i32);
        let upper = self.at(left, top) * (1.0 - across) + self.at(left + 1, top) * across;
        let lower = self.at(left, top + 1) * (1.0 - across) + self.at(left + 1, top + 1) * across;
        upper * (1.0 - down) + lower * down
    }

    fn halved(&self) -> Level {
        // Softened over four pixels each way: with two, a fine pattern would come out as a coarse
        // one that moves some other way.
        const SOFT: [f32; 4] = [0.125, 0.375, 0.375, 0.125];
        let (width, height) = (self.width / 2, self.height / 2);
        let mut lines = Vec::with_capacity(width * self.height);
        for y in 0..self.height as i32 {
            for x in 0..width as i32 {
                lines.push((0..4).map(|at| SOFT[at as usize] * self.at(2 * x + at - 1, y)).sum::<f32>());
            }
        }
        let mut values = Vec::with_capacity(width * height);
        for y in 0..height as i32 {
            for x in 0..width {
                let line = |at: i32| (2 * y + at - 1).clamp(0, self.height as i32 - 1) as usize * width + x;
                values.push((0..4).map(|at| SOFT[at as usize] * lines[line(at)]).sum::<f32>());
            }
        }
        Level { width, height, values }
    }
}

/// The picture, then halves of it, down to where a window is still small beside it.
fn pyramid((values, width, height): (Vec<f32>, usize, usize)) -> Vec<Level> {
    let mut levels = vec![Level { width, height, values }];
    while levels.len() < LEVELS && levels[levels.len() - 1].width.min(levels[levels.len() - 1].height) >= 48 {
        levels.push(levels[levels.len() - 1].halved());
    }
    levels
}

/// The most distinct corner of each cell of the picture that has one.
fn corners(level: &Level) -> Vec<[f32; 2]> {
    /// How strong a corner has to be: less is noise.
    const LEAST: f32 = 2.0;
    let (width, height) = (level.width, level.height);
    let margin = AROUND as usize + 2;
    let mut found = Vec::new();
    for top in (margin..height.saturating_sub(margin)).step_by(CELL) {
        for left in (margin..width.saturating_sub(margin)).step_by(CELL) {
            let mut best = (LEAST, [0.0; 2]);
            for y in (top..(top + CELL).min(height - margin)).step_by(3) {
                for x in (left..(left + CELL).min(width - margin)).step_by(3) {
                    let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
                    for row in y - 2..=y + 2 {
                        let line = row * width;
                        for column in x - 2..=x + 2 {
                            let at = line + column;
                            let across = (level.values[at + 1] - level.values[at - 1]) / 2.0;
                            let down = (level.values[at + width] - level.values[at - width]) / 2.0;
                            xx += across * across;
                            xy += across * down;
                            yy += down * down;
                        }
                    }
                    // The lesser eigenvalue: how much it changes the way it changes least.
                    let strength = ((xx + yy) - ((xx - yy).powi(2) + 4.0 * xy * xy).sqrt()) / 2.0 / 25.0;
                    if strength > best.0 {
                        best = (strength, [x as f32, y as f32]);
                    }
                }
            }
            if best.0 > LEAST {
                found.push(best.1);
            }
        }
    }
    found
}

/// Where what is at `from` of one picture is in the next (Lucas and Kanade's way, from the
/// smallest copies up); None when it is not to be found.
fn followed(before: &[Level], now: &[Level], from: [f32; 2]) -> Option<[f32; 2]> {
    const SIDE: usize = (2 * AROUND + 1) as usize;
    let mut moved = [0.0f32; 2];
    for (depth, (before, now)) in before.iter().zip(now).enumerate().rev() {
        let share = 1.0 / (1u32 << depth) as f32;
        // The middle of a pixel of a halved copy is between two of the larger.
        let at = from.map(|side| (side + 0.5) * share - 0.5);
        let mut window = [[0.0f32; 3]; SIDE * SIDE];
        let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
        for (place, cell) in window.iter_mut().enumerate() {
            let x = at[0] + (place % SIDE) as f32 - AROUND as f32;
            let y = at[1] + (place / SIDE) as f32 - AROUND as f32;
            let across = (before.between(x + 1.0, y) - before.between(x - 1.0, y)) / 2.0;
            let down = (before.between(x, y + 1.0) - before.between(x, y - 1.0)) / 2.0;
            *cell = [before.between(x, y), across, down];
            xx += across * across;
            xy += across * down;
            yy += down * down;
        }
        moved = moved.map(|side| side * 2.0);
        let determinant = xx * yy - xy * xy;
        if determinant < 1.0 {
            if depth == 0 {
                return None;
            }
            continue;
        }
        let mut off = 0.0;
        let mut best = (moved, f32::MAX);
        for _ in 0..10 {
            let (mut x_off, mut y_off) = (0.0, 0.0);
            off = 0.0;
            for (place, [was, across, down]) in window.iter().enumerate() {
                let x = at[0] + moved[0] + (place % SIDE) as f32 - AROUND as f32;
                let y = at[1] + moved[1] + (place / SIDE) as f32 - AROUND as f32;
                let gone = was - now.between(x, y);
                x_off += gone * across;
                y_off += gone * down;
                off += gone.abs();
            }
            // Where it matched best so far; a step can lead away again.
            if off < best.1 {
                best = (moved, off);
            }
            let step = [(yy * x_off - xy * y_off) / determinant, (xx * y_off - xy * x_off) / determinant];
            moved = [moved[0] + step[0], moved[1] + step[1]];
            if step[0].abs().max(step[1].abs()) < 0.01 {
                break;
            }
        }
        if best.1 < off * 0.98 {
            (moved, off) = best;
        }
        if depth == 0 && off / (SIDE * SIDE) as f32 > 14.0 {
            return None;
        }
    }
    let to = [from[0] + moved[0], from[1] + moved[1]];
    let inside = to[0] >= 0.0 && to[1] >= 0.0 && to[0] < now[0].width as f32 && to[1] < now[0].height as f32;
    (inside && moved[0].is_finite() && moved[1].is_finite()).then_some(to)
}

/// A movement of the plane: scaled and turned by the first two, as a complex number is, then
/// moved by the others.
type Turned = [f32; 4];

fn taken([a, b, x, y]: Turned, at: [f32; 2]) -> [f32; 2] {
    [a * at[0] - b * at[1] + x, b * at[0] + a * at[1] + y]
}

/// The one that takes the first of each of `pairs` as near as can be to the second.
fn fitted<'a>(pairs: impl Iterator<Item = &'a [[f32; 2]; 2]> + Clone) -> Option<Turned> {
    let count = pairs.clone().count() as f32;
    let mut middle = [[0.0f32; 2]; 2];
    for pair in pairs.clone() {
        for (middle, at) in middle.iter_mut().zip(pair) {
            middle[0] += at[0] / count;
            middle[1] += at[1] / count;
        }
    }
    let (mut along, mut aside, mut size) = (0.0, 0.0, 0.0);
    for [from, to] in pairs {
        let (x, y) = (from[0] - middle[0][0], from[1] - middle[0][1]);
        let (to_x, to_y) = (to[0] - middle[1][0], to[1] - middle[1][1]);
        along += x * to_x + y * to_y;
        aside += x * to_y - y * to_x;
        size += x * x + y * y;
    }
    if size < 1.0 {
        return None;
    }
    let (a, b) = (along / size, aside / size);
    let [from, to] = middle;
    Some([a, b, to[0] - a * from[0] + b * from[1], to[1] - b * from[0] - a * from[1]])
}

/// How the whole picture moved from one frame to the next: see [`Measured`]. Not at all where
/// nothing tells, as from one shot to another.
fn movement(before: &[Level], now: &[Level]) -> [f32; 4] {
    const NONE: [f32; 4] = [0.0; 4];
    let (width, height) = (before[0].width as f32, before[0].height as f32);
    // From the middle, y up.
    let centred = |[x, y]: [f32; 2]| [x + 0.5 - width / 2.0, height / 2.0 - y - 0.5];
    let pairs: Vec<[[f32; 2]; 2]> = corners(&before[0])
        .into_iter()
        .filter_map(|from| Some([centred(from), centred(followed(before, now, from)?)]))
        .collect();
    if pairs.len() < 8 {
        return NONE;
    }
    let agrees = |by: Turned, [from, to]: &[[f32; 2]; 2]| {
        let [x, y] = taken(by, *from);
        (x - to[0]).hypot(y - to[1]) < NEAR
    };
    // Two at a time, taken by chance but the same way each time: the movement most agree with.
    let mut seed = 0x2545_f491u32;
    let mut random = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % below
    };
    let mut best = (0, None);
    for _ in 0..150 {
        let two = [pairs[random(pairs.len())], pairs[random(pairs.len())]];
        let Some(by) = fitted(two.iter()) else {
            continue;
        };
        let count = pairs.iter().filter(|pair| agrees(by, pair)).count();
        if count > best.0 {
            best = (count, Some(by));
        }
    }
    let (count, Some(mut by)) = best else {
        return NONE;
    };
    if count < (pairs.len() / 4).max(6) {
        return NONE;
    }
    for _ in 0..3 {
        if let Some(better) = fitted(pairs.iter().filter(|pair| agrees(by, pair))) {
            by = better;
        }
    }
    let [a, b, x, y] = by;
    let made = [x / height, y / height, b.atan2(a), a.hypot(b).ln()];
    // More than any camera does in a frame is a mistake.
    let sound = made[0].abs() < 0.5 && made[1].abs() < 0.5 && made[2].abs() < 0.5 && made[3].abs() < 0.3;
    if sound && made.iter().all(|value| value.is_finite()) { made } else { NONE }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of soft blobs, as seen by a camera moved so.
    fn seen(by: [f32; 4], walker: f32) -> Vec<Level> {
        let (width, height) = (480usize, 270usize);
        let [x, y, turn, grow] = by;
        let (sin, cos) = turn.sin_cos();
        let mut values = Vec::with_capacity(width * height);
        for row in 0..height {
            for column in 0..width {
                let (across, up) = (column as f32 + 0.5 - 240.0 - x * 270.0, 135.0 - row as f32 - 0.5 - y * 270.0);
                let size = (-grow).exp();
                let (mut u, v) = (size * (cos * across + sin * up), size * (cos * up - sin * across));
                // Somebody crossing the picture by themself.
                if (u - walker).abs() < 45.0 && v.abs() < 60.0 {
                    u -= walker;
                }
                // Large things and small ones, as pictures have.
                let large = 1.4 * (u * 0.019 + 1.0).sin() * (v * 0.024).cos() + 0.9 * (u * 0.031 - v * 0.027).sin();
                let blobs = large + 0.4 * (u * 0.21).sin() * (v * 0.17).cos() + (u * 0.083 + v * 0.11).sin() + (u * 0.05 - v * 0.19).cos();
                values.push(120.0 + 28.0 * blobs);
            }
        }
        pyramid((values, width, height))
    }

    #[test]
    fn a_camera_s_movement_is_found_and_a_passer_by_is_not_taken_for_it() {
        let still = seen([0.0; 4], 0.0);
        for by in [[0.0; 4], [0.021, -0.013, 0.0, 0.0], [-0.05, 0.03, 0.02, 0.01], [0.004, 0.002, -0.03, -0.02]] {
            for walker in [0.0, 9.0] {
                let found = movement(&still, &seen(by, walker));
                for (found, by) in found.iter().zip(by) {
                    assert!((found - by).abs() < 0.0008, "{found} for {by}, {walker}");
                }
            }
        }
    }

    #[test]
    fn nothing_moves_where_nothing_is_to_be_seen() {
        let blank = || pyramid((vec![40.0; 480 * 270], 480, 270));
        assert_eq!(movement(&blank(), &blank()), [0.0; 4]);
        assert_eq!(movement(&seen([0.0; 4], 0.0), &blank()), [0.0; 4]);
    }
}
