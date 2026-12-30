//! A picture's shape, for its shadows and lines (see `cannotcut_timeline::Style`): how far each
//! point of the frame is from its edge. Words have the shape of their letters, worked out once
//! as a distance field when they are drawn; every other picture is its rectangle as placed.
//!
//! Distances are shares of the frame's height, negative inside the shape. The viewer's shader
//! works them the same way.

use cannotcut_media::spread;
use cannotcut_timeline::Affine;

/// How far each pixel of a picture is from the edge of what it shows, in pixels: negative
/// inside (where `alpha` is at least half), positive outside. Exact Euclidean distances to the
/// nearest pixel across the edge, less half a pixel.
///
/// Only the part of the picture the shape covers is worked from, so a line of words on a
/// frame-sized picture costs little more than the words do.
pub fn signed_distances(alpha: &[u8], width: usize, height: usize) -> Vec<f32> {
    let inside = |x: usize, y: usize| alpha[y * width + x] >= 128;
    let (mut left, mut right, mut top, mut bottom) = (width, 0, height, 0);
    for (y, row) in alpha.chunks_exact(width.max(1)).enumerate().take(height) {
        if let Some(first) = row.iter().position(|value| *value >= 128) {
            let last = row.iter().rposition(|value| *value >= 128).unwrap_or(first);
            (left, right) = (left.min(first), right.max(last));
            (top, bottom) = (top.min(y), bottom.max(y));
        }
    }
    let mut field = vec![FAR.sqrt() - 0.5; width * height];
    if left > right {
        return field;
    }
    let mut envelope = Envelope::default();
    let mut out = vec![0.0; width.max(height)];

    // Outside: to the nearest pixel of the shape, all of which are in these columns and rows.
    // `columns` keeps each column's distances together.
    let across = right - left + 1;
    let mut columns = vec![FAR; across * height];
    spread(&mut columns, height, |first, part| {
        let mut envelope = Envelope::default();
        for (column, out) in part.chunks_exact_mut(height).enumerate() {
            let shape = (top..=bottom).filter(|y| inside(left + first + column, *y));
            envelope.measure(shape.map(|y| (y, 0.0)), out);
        }
    });
    spread(&mut field, width, |first, part| {
        let mut envelope = Envelope::default();
        for (y, row) in part.chunks_exact_mut(width).enumerate() {
            let distances = (0..across).map(|column| columns[column * height + first + y]);
            let reached = distances.enumerate().filter(|(_, distance)| *distance < FAR);
            envelope.measure(reached.map(|(column, distance)| (left + column, distance)), row);
            for distance in row {
                *distance = (distance.sqrt() - 0.5).max(0.0);
            }
        }
    });

    // Inside: to the nearest pixel not of the shape. However far in, none is nearer beyond the
    // pixels right round it than there.
    let (from_x, to_x) = (left.saturating_sub(1), (right + 1).min(width - 1));
    let (from_y, to_y) = (top.saturating_sub(1), (bottom + 1).min(height - 1));
    let (across, down) = (to_x - from_x + 1, to_y - from_y + 1);
    let mut columns = vec![FAR; across * down];
    for column in 0..across {
        let around = (0..down).filter(|row| !inside(from_x + column, from_y + row));
        envelope.measure(around.map(|row| (row, 0.0)), &mut out[..down]);
        for (row, distance) in out[..down].iter().enumerate() {
            columns[row * across + column] = *distance;
        }
    }
    for (row, distances) in columns.chunks_exact(across).enumerate() {
        let reached = distances.iter().enumerate().filter(|(_, distance)| **distance < FAR);
        envelope.measure(reached.map(|(column, distance)| (column, *distance)), &mut out[..across]);
        let y = from_y + row;
        for (column, distance) in out[..across].iter().enumerate() {
            if inside(from_x + column, y) {
                field[y * width + from_x + column] = -(distance.sqrt() - 0.5).max(0.0);
            }
        }
    }
    field
}

/// The squared distance given where there is nothing to measure to.
const FAR: f32 = 1e12;

/// The one-dimensional step of Felzenszwalb and Huttenlocher's distance transform, with the
/// room it works in, kept from one line to the next.
#[derive(Default)]
struct Envelope {
    /// The places whose parabolas are lowest somewhere, left to right, with their heights.
    hulls: Vec<(usize, f32)>,
    /// Where each of those starts being the lowest.
    starts: Vec<f32>,
}

impl Envelope {
    /// For each place of `out`, the least of its squared distance to a place in `from` plus the
    /// height there. `from` goes from left to right; without any, everything is [`FAR`].
    fn measure(&mut self, from: impl Iterator<Item = (usize, f32)>, out: &mut [f32]) {
        self.hulls.clear();
        self.starts.clear();
        for (q, height) in from {
            let mut start = f32::NEG_INFINITY;
            while let (Some((p, lower)), Some(since)) = (self.hulls.last(), self.starts.last()) {
                let cross = ((height + (q * q) as f32) - (lower + (p * p) as f32))
                    / (2.0 * q as f32 - 2.0 * *p as f32);
                if cross > *since {
                    start = cross;
                    break;
                }
                self.hulls.pop();
                self.starts.pop();
            }
            self.hulls.push((q, height));
            self.starts.push(start);
        }
        if self.hulls.is_empty() {
            out.fill(FAR);
            return;
        }
        let mut at = 0;
        for (place, out) in out.iter_mut().enumerate() {
            while self.starts.get(at + 1).is_some_and(|start| *start < place as f32) {
                at += 1;
            }
            let (from, height) = self.hulls[at];
            let step = place as f32 - from as f32;
            *out = step * step + height;
        }
    }
}

/// Where in a picture what it shows lies, in the picture's units (-1 to 1 across it, y up):
/// left, bottom, right, top. None when nothing of it is seen.
pub fn content_box(alpha: &[u8], width: usize, height: usize) -> Option<[f32; 4]> {
    let (mut left, mut right, mut top, mut bottom) = (usize::MAX, 0, usize::MAX, 0);
    for y in 0..height {
        for x in 0..width {
            if alpha[y * width + x] > 0 {
                left = left.min(x);
                right = right.max(x);
                top = top.min(y);
                bottom = bottom.max(y);
            }
        }
    }
    (left <= right).then(|| {
        let across = |x: usize| x as f32 / width as f32 * 2.0 - 1.0;
        let down = |y: usize| 1.0 - y as f32 / height as f32 * 2.0;
        [across(left), down(bottom + 1), across(right + 1), down(top)]
    })
}

/// A picture's shape where it is placed in the frame.
#[derive(Clone, Copy)]
pub struct Shape<'a> {
    /// Where the picture goes: from -1 to 1 across it to -1 to 1 across the frame, y up.
    pub placement: Affine,
    /// The frame's width over its height.
    pub aspect: f32,
    /// The picture's distance field (see [`signed_distances`]), with its width and height,
    /// when it has a shape of its own; its rectangle otherwise.
    pub field: Option<(&'a [f32], usize, usize)>,
    /// Where in the picture what it shows lies (see [`content_box`]), when known: nothing of
    /// its shadows and lines lies far from it.
    pub content: Option<[f32; 4]>,
}

impl Shape<'_> {
    /// A point of the frame (-1 to 1 across it, y up) as shares of the frame's height from its
    /// middle, where steps across and up are as long.
    fn metric(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        [x * self.aspect / 2.0, y / 2.0]
    }

    /// How far `point` of the frame is from the picture's rectangle, negative inside.
    fn to_rectangle(&self, point: [f32; 2]) -> f32 {
        let corners = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]]
            .map(|corner| self.metric(self.placement.apply(corner)));
        let at = self.metric(point);
        let mut nearest = f32::MAX;
        for side in 0..4 {
            let (from, to) = (corners[side], corners[(side + 1) % 4]);
            let along = [to[0] - from[0], to[1] - from[1]];
            let to_point = [at[0] - from[0], at[1] - from[1]];
            let length = along[0] * along[0] + along[1] * along[1];
            let share = if length > 0.0 {
                ((to_point[0] * along[0] + to_point[1] * along[1]) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let gap = [to_point[0] - along[0] * share, to_point[1] - along[1] * share];
            nearest = nearest.min((gap[0] * gap[0] + gap[1] * gap[1]).sqrt());
        }
        if self.picture_point(point).is_some_and(|[x, y]| x.abs() <= 1.0 && y.abs() <= 1.0) {
            -nearest
        } else {
            nearest
        }
    }

    /// The point of the picture (-1 to 1 across it, y up) placed at `point` of the frame.
    pub fn picture_point(&self, [x, y]: [f32; 2]) -> Option<[f32; 2]> {
        let [a, b, c, d, e, f] = self.placement.0;
        let determinant = a * d - b * c;
        if determinant.abs() < 1e-12 {
            return None;
        }
        let (x, y) = (x - e, y - f);
        Some([(d * x - c * y) / determinant, (a * y - b * x) / determinant])
    }

    /// How long a pixel of the picture is in the frame, in shares of its height: the mean of
    /// its width and height there.
    pub fn pixel_share(&self, width: usize, height: usize) -> f32 {
        let [a, b, c, d, _, _] = self.placement.0;
        let across = self.metric([a, b]);
        let up = self.metric([c, d]);
        let length = |[x, y]: [f32; 2]| (x * x + y * y).sqrt();
        // A column is half the picture's side.
        let per_pixel_across = 2.0 * length(across) / width.max(1) as f32;
        let per_pixel_up = 2.0 * length(up) / height.max(1) as f32;
        (per_pixel_across * per_pixel_up).sqrt()
    }

    /// How far `point` of the frame is from the edge of the picture's shape, in shares of the
    /// frame's height, negative inside.
    pub fn distance(&self, point: [f32; 2]) -> f32 {
        let Some((field, width, height)) = self.field else {
            return self.to_rectangle(point);
        };
        let Some([x, y]) = self.picture_point(point) else {
            return self.to_rectangle(point);
        };
        // The field's pixel under the point, between four of them.
        let column = ((x + 1.0) / 2.0 * width as f32 - 0.5).clamp(0.0, (width - 1) as f32);
        let row = ((1.0 - y) / 2.0 * height as f32 - 0.5).clamp(0.0, (height - 1) as f32);
        let (left, top) = (column.floor() as usize, row.floor() as usize);
        let (right, bottom) = ((left + 1).min(width - 1), (top + 1).min(height - 1));
        let (across, down) = (column - left as f32, row - top as f32);
        let at = |x: usize, y: usize| field[y * width + x];
        let upper = at(left, top) + (at(right, top) - at(left, top)) * across;
        let lower = at(left, bottom) + (at(right, bottom) - at(left, bottom)) * across;
        let pixels = upper + (lower - upper) * down;
        let from_field = pixels * self.pixel_share(width, height);
        // Outside the picture, nothing of it is nearer than its rectangle.
        if x.abs() <= 1.0 && y.abs() <= 1.0 {
            from_field
        } else {
            from_field.max(self.to_rectangle(point))
        }
    }

    /// How far from the middle of the frame, in the frame's units, the shape and everything
    /// `reach` (a share of the frame's height) round it can be: left, bottom, right, top.
    pub fn bounds(&self, reach: f32) -> [f32; 4] {
        let [left, bottom, right, top] = self.content.unwrap_or([-1.0, -1.0, 1.0, 1.0]);
        let corners = [[left, bottom], [right, bottom], [right, top], [left, top]]
            .map(|corner| self.placement.apply(corner));
        let (grow_x, grow_y) = (2.0 * reach / self.aspect, 2.0 * reach);
        let xs = corners.map(|corner| corner[0]);
        let ys = corners.map(|corner| corner[1]);
        let low = |values: [f32; 4]| values.into_iter().fold(f32::MAX, f32::min);
        let high = |values: [f32; 4]| values.into_iter().fold(f32::MIN, f32::max);
        [low(xs) - grow_x, low(ys) - grow_y, high(xs) + grow_x, high(ys) + grow_y]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_are_measured_from_the_edge() {
        // A 3 by 3 square in the middle of 9 by 9.
        let (width, height) = (9, 9);
        let mut alpha = vec![0u8; width * height];
        for y in 3..6 {
            for x in 3..6 {
                alpha[y * width + x] = 255;
            }
        }
        let field = signed_distances(&alpha, width, height);
        let at = |x: usize, y: usize| field[y * width + x];
        assert_eq!(at(4, 4), -1.5);
        assert_eq!(at(3, 3), -0.5);
        assert_eq!(at(2, 4), 0.5);
        assert_eq!(at(0, 4), 2.5);
        assert!((at(0, 0) - (18.0f32.sqrt() - 0.5)).abs() < 1e-4);
    }

    /// The distances found the slow, plain way: every pixel against every other.
    fn plainly(alpha: &[u8], width: usize, height: usize) -> Vec<f32> {
        let inside = |at: usize| alpha[at] >= 128;
        (0..width * height)
            .map(|at| {
                let nearest = (0..width * height)
                    .filter(|other| inside(*other) != inside(at))
                    .map(|other| {
                        let (dx, dy) = ((at % width).abs_diff(other % width), (at / width).abs_diff(other / width));
                        (dx * dx + dy * dy) as f32
                    })
                    .fold(FAR, f32::min);
                let distance = (nearest.sqrt() - 0.5).max(0.0);
                if inside(at) { -distance } else { distance }
            })
            .collect()
    }

    #[test]
    fn distances_are_exact_for_any_shape() {
        let mut seed = 12345u32;
        let mut random = move |below: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % below
        };
        for round in 0..400 {
            let (width, height) = (1 + random(24) as usize, 1 + random(17) as usize);
            let mut alpha = vec![0u8; width * height];
            match round % 4 {
                // Nothing, or everything, or specks with gaps between them.
                0 => alpha.fill(if random(2) == 0 { 0 } else { 255 }),
                1 => alpha.iter_mut().for_each(|value| *value = if random(12) == 0 { 255 } else { 0 }),
                2 => alpha.iter_mut().for_each(|value| *value = random(256) as u8),
                // Blocks, which may touch the picture's edges.
                _ => {
                    for _ in 0..3 {
                        let (x, y) = (random(width as u32) as usize, random(height as u32) as usize);
                        let (wide, tall) = (1 + random(9) as usize, 1 + random(7) as usize);
                        for row in y..(y + tall).min(height) {
                            alpha[row * width + x..row * width + (x + wide).min(width)].fill(200);
                        }
                    }
                }
            }
            let (field, wanted) = (signed_distances(&alpha, width, height), plainly(&alpha, width, height));
            assert_eq!(field, wanted, "round {round}, {width} by {height}");
        }
    }

    #[test]
    fn a_rectangle_is_measured_where_it_is_placed() {
        // Half the frame's size in the middle of a square frame: its edge a quarter of the
        // frame's height from the middle.
        let shape = Shape {
            placement: Affine([0.5, 0.0, 0.0, 0.5, 0.0, 0.0]),
            aspect: 1.0,
            field: None,
            content: None,
        };
        assert!((shape.distance([0.0, 0.0]) + 0.25).abs() < 1e-6);
        assert!((shape.distance([1.0, 0.0]) - 0.25).abs() < 1e-6);
        // Off a corner, straight out at 45 degrees.
        let corner = shape.distance([1.0, 1.0]);
        assert!((corner - (2.0f32).sqrt() * 0.25).abs() < 1e-5);
        let [left, _, right, _] = shape.bounds(0.1);
        assert!((left + 0.7).abs() < 1e-6 && (right - 0.7).abs() < 1e-6);
    }

    #[test]
    fn letters_are_measured_by_their_field() {
        let (width, height) = (8, 8);
        let mut alpha = vec![0u8; width * height];
        for y in 2..6 {
            for x in 2..6 {
                alpha[y * width + x] = 255;
            }
        }
        let field = signed_distances(&alpha, width, height);
        let shape = Shape {
            placement: Affine::IDENTITY,
            aspect: 1.0,
            field: Some((&field, width, height)),
            content: content_box(&alpha, width, height),
        };
        assert_eq!(shape.content, Some([-0.5, -0.5, 0.5, 0.5]));
        // The middle is two pixels in from the edge: a pixel is an eighth of the height.
        assert!(shape.distance([0.0, 0.0]) < 0.0);
        // A pixel's middle just left of the letters: half a pixel out.
        let near = shape.distance([-1.0 + 2.0 * 1.5 / 8.0, 0.0 - 0.125]);
        assert!(near > 0.0 && near < 0.13, "{near}");
    }
}
