//! A shaky picture held steady. How the camera moved is measured once, from each frame of the
//! media to the next (see `cannotcut_media::measure_shake`), and kept with the clip. From that a
//! smoother path is worked out, and each frame is moved from where the camera was to where that
//! path is, and enlarged as much as it takes to keep the picture's edges out of sight.
//!
//! Besides moving and turning as a whole, a picture can bend: near things move past far ones, and
//! a phone's camera reads a frame line by line while it shakes. What the whole picture's movement
//! leaves over is kept for a few places across it, and can be smoothed as well.
//!
//! The picture stays in the place its clip has it: it is what is seen inside it that moves.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::model::Rate;

/// How a frame's picture differs from the one before: whatever was at a point of that is now
/// scaled by `exp(grow)` and turned by `turn` about the picture's middle, then moved. In heights
/// of the picture, y up, radians anticlockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Move {
    pub x: f32,
    pub y: f32,
    pub turn: f32,
    pub grow: f32,
}

/// The places across a picture and down it that bending is kept for, corners included.
pub const BENDS: (usize, usize) = (6, 4);
const PLACES: usize = BENDS.0 * BENDS.1;
/// The places [`Read::bent`] gives it for.
pub const BENT: (usize, usize) = (17, 10);

/// How far each place moved more than the whole picture did, row by row from the top left: across
/// and up, in heights of the picture.
pub type Bend = [[f32; 2]; PLACES];

/// Where in a picture is read what is seen at a point of it, from -1 to 1 across it, y up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Read {
    /// Where the point is taken first, as an `Affine`.
    pub turned: [f32; 6],
    /// What is then taken off, for each place, where the picture is bent.
    bend: [[f32; 2]; PLACES],
}

impl Read {
    /// Everything where it was recorded.
    pub const AS_RECORDED: Read = Read { turned: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], bend: [[0.0; 2]; PLACES] };

    pub fn new(turned: [f32; 6], bend: [[f32; 2]; PLACES]) -> Self {
        Self { turned, bend }
    }

    /// What is taken off at more places, [`BENT`] of them, smoothly from one to the next: near
    /// enough to each other to go straight between them. None when nothing is bent.
    pub fn bent(&self) -> Option<Vec<[f32; 2]>> {
        if self.bend.iter().flatten().all(|side| *side == 0.0) {
            return None;
        }
        // Which four places in a row make up a point, and how much of each: a cubic spline.
        let mix = |at: usize, of: usize, places: usize| -> [(usize, f32); 4] {
            let place = at as f32 / (of - 1) as f32 * (places - 1) as f32;
            let before = place.floor().min((places - 2) as f32);
            let (t, rest) = (place - before, 1.0 - place + before);
            let shares = [
                rest * rest * rest,
                3.0 * t * t * t - 6.0 * t * t + 4.0,
                3.0 * rest * rest * rest - 6.0 * rest * rest + 4.0,
                t * t * t,
            ];
            std::array::from_fn(|which| {
                let from = (before as usize + which).saturating_sub(1).min(places - 1);
                (from, shares[which] / 6.0)
            })
        };
        let mut bent = Vec::with_capacity(BENT.0 * BENT.1);
        for row in 0..BENT.1 {
            let down = mix(row, BENT.1, BENDS.1);
            for column in 0..BENT.0 {
                let across = mix(column, BENT.0, BENDS.0);
                let mut sum = [0.0; 2];
                for (y, tall) in down {
                    for (x, wide) in across {
                        let bend = self.bend[y * BENDS.0 + x];
                        sum = [sum[0] + bend[0] * tall * wide, sum[1] + bend[1] * tall * wide];
                    }
                }
                bent.push(sum);
            }
        }
        Some(bent)
    }
}

/// Which of a camera's movements are smoothed; the others stay as they were.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parts {
    /// Moving across and up.
    pub position: bool,
    pub rotation: bool,
    /// Growing and bending.
    pub warp: bool,
}

impl Parts {
    pub const ALL: Self = Self { position: true, rotation: true, warp: true };

    pub fn is_none(self) -> bool {
        self == Self { position: false, rotation: false, warp: false }
    }
}

/// How shake is taken out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Smoothing {
    /// Over about how many seconds the camera's movement is smoothed.
    pub smooth: f32,
    /// How many times the picture is enlarged at most. Where that is not enough to keep its
    /// edges out of sight, some of the movement stays.
    pub most: f32,
    /// As if the camera stood still, rather than moving smoothly.
    pub still: bool,
    pub parts: Parts,
}

impl Smoothing {
    pub const USUAL: Self = Self { smooth: 1.0, most: 1.25, still: false, parts: Parts::ALL };
    /// Seconds of smoothing, and times enlarged at most.
    pub const SMOOTHS: std::ops::RangeInclusive<f32> = 0.1..=5.0;
    pub const MOSTS: std::ops::RangeInclusive<f32> = 1.02..=2.0;

    fn within(self) -> Self {
        let within = |value: f32, range: std::ops::RangeInclusive<f32>, usual: f32| {
            if value.is_finite() { value.clamp(*range.start(), *range.end()) } else { usual }
        };
        Self {
            smooth: within(self.smooth, Self::SMOOTHS, Self::USUAL.smooth),
            most: within(self.most, Self::MOSTS, Self::USUAL.most),
            ..self
        }
    }
}

/// What a kept move is counted in, for places and for turns and growth.
const PLACE_STEP: f32 = 1.0 / 20_000.0;
const TURN_STEP: f32 = 1.0 / 10_000.0;
const BEND_STEP: f32 = 1.0 / 10_000.0;

/// How the camera moved over a stretch of a media file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shake {
    /// The frame of the media the first move leads away from.
    first: i64,
    /// From each frame to the next.
    moves: Vec<[i16; 4]>,
    /// How the picture bent along with each, one place after another; none for shake measured
    /// before that was.
    bends: Vec<[i8; 2 * PLACES]>,
    /// The media's frame rate.
    rate: Rate,
    /// The size of its pictures, for their shape.
    size: (u32, u32),
}

impl Shake {
    pub fn new(first: i64, moves: &[Move], bends: &[Bend], rate: Rate, size: (u32, u32)) -> Self {
        let kept = |value: f32, step: f32| (value / step).round() as i16;
        let moves = moves
            .iter()
            .map(|by| [kept(by.x, PLACE_STEP), kept(by.y, PLACE_STEP), kept(by.turn, TURN_STEP), kept(by.grow, TURN_STEP)])
            .collect();
        let bends = bends
            .iter()
            .map(|bend| std::array::from_fn(|at| (bend[at / 2][at % 2] / BEND_STEP).round().clamp(-127.0, 127.0) as i8))
            .collect();
        Self { first, moves, bends, rate, size: (size.0.max(1), size.1.max(1)) }
    }

    /// Whether it tells of all frames of the media from `first` to `last`; a few at the very end
    /// may be missing, as files say they have more than they do.
    pub fn covers(&self, first: i64, last: i64) -> bool {
        let spare = (self.rate.as_f64() / 2.0) as i64;
        self.first <= first && self.first + self.moves.len() as i64 + spare >= last
    }

    /// Whether bending was measured too.
    pub fn has_bends(&self) -> bool {
        self.bends.len() == self.moves.len()
    }

    fn aspect(&self) -> f64 {
        f64::from(self.size.0) / f64::from(self.size.1)
    }

    /// Where the camera has got to at each frame: all moves so far, added up.
    fn path(&self) -> [Vec<f64>; 4] {
        let steps = [PLACE_STEP, PLACE_STEP, TURN_STEP, TURN_STEP].map(f64::from);
        std::array::from_fn(|which| {
            let mut at = 0i64;
            let mut path = vec![0.0];
            path.extend(self.moves.iter().map(|by| {
                at += i64::from(by[which]);
                at as f64 * steps[which]
            }));
            path
        })
    }
}

/// How a clip's shake is taken out. What it does to each frame is worked out when it is made.
#[derive(Clone, Debug)]
pub struct Steady {
    set: Smoothing,
    shake: Arc<Shake>,
    read: Arc<Vec<Read>>,
    zoom: f32,
}

impl PartialEq for Steady {
    fn eq(&self, other: &Self) -> bool {
        // The rest follows from these.
        self.set == other.set && self.shake == other.shake
    }
}

/// A movement of one frame that takes out its shake: x, y, turn and growth.
type Shift = [f64; 4];

impl Steady {
    pub fn new(shake: Arc<Shake>, set: Smoothing) -> Self {
        let set = set.within();
        let (read, zoom) = worked_out(&shake, set);
        Self { set, shake, read: Arc::new(read), zoom }
    }

    /// The same shake, taken out another way.
    pub fn with(&self, set: Smoothing) -> Self {
        Self::new(self.shake.clone(), set)
    }

    pub fn set(&self) -> Smoothing {
        self.set
    }

    /// Whether more zoom would take out more of the shake.
    pub fn wants_zoom(&self) -> bool {
        self.zoom >= self.set.most - 0.001
    }

    pub fn shake(&self) -> &Arc<Shake> {
        &self.shake
    }

    /// How many times the picture is enlarged.
    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Where in the picture is read what is seen at a point of it at `frame` of the media.
    pub fn at(&self, frame: i64) -> Read {
        let place = (frame - self.shake.first).clamp(0, self.read.len() as i64 - 1);
        self.read[place as usize]
    }

    pub(crate) fn value(&self) -> Value {
        let mut moves = String::with_capacity(self.shake.moves.len() * 16);
        for value in self.shake.moves.iter().flatten() {
            moves.push_str(&format!("{:04x}", *value as u16));
        }
        let mut bends = String::with_capacity(self.shake.bends.len() * 4 * PLACES);
        for value in self.shake.bends.iter().flatten() {
            bends.push_str(&format!("{:02x}", *value as u8));
        }
        let Smoothing { smooth, most, still, parts } = self.set;
        json!({
            "smooth": smooth, "most": most, "still": still,
            "position": parts.position, "rotation": parts.rotation, "warp": parts.warp,
            "first": self.shake.first,
            "rate": [self.shake.rate.num, self.shake.rate.den],
            "size": [self.shake.size.0, self.shake.size.1],
            "moves": moves,
            "bends": bends,
        })
    }

    pub(crate) fn from_value(value: &Value) -> Option<Self> {
        let pair = |name: &str| {
            let part = |at: usize| u32::try_from(value.get(name)?.get(at)?.as_u64()?).ok().filter(|part| *part > 0);
            Some((part(0)?, part(1)?))
        };
        let number = |name: &str, usual: f32| value.get(name).and_then(Value::as_f64).map_or(usual, |number| number as f32);
        let kept = value.get("moves")?.as_str().filter(|kept| kept.is_ascii() && kept.len() % 16 == 0)?;
        let numbers: Option<Vec<i16>> = (0..kept.len() / 4)
            .map(|at| u16::from_str_radix(&kept[at * 4..at * 4 + 4], 16).ok().map(|value| value as i16))
            .collect();
        let moves: Vec<[i16; 4]> = numbers?.chunks_exact(4).map(|by| [by[0], by[1], by[2], by[3]]).collect();
        let bends = value.get("bends").and_then(Value::as_str).filter(|kept| kept.is_ascii()).unwrap_or_default();
        let bends: Option<Vec<i8>> = (0..bends.len() / 2)
            .map(|at| u8::from_str_radix(&bends[at * 2..at * 2 + 2], 16).ok().map(|value| value as i8))
            .collect();
        let bends = bends.unwrap_or_default();
        let bends: Vec<[i8; 2 * PLACES]> = bends.chunks_exact(2 * PLACES).filter_map(|bend| bend.try_into().ok()).collect();
        // Not one for each move: of no use.
        let bends = if bends.len() == moves.len() { bends } else { Vec::new() };
        let (num, den) = pair("rate")?;
        let shake = Shake { first: value.get("first")?.as_i64()?, moves, bends, rate: Rate::new(num, den), size: pair("size")? };
        let flag = |name: &str, usual: bool| value.get(name).and_then(Value::as_bool).unwrap_or(usual);
        let usual = Smoothing::USUAL;
        let set = Smoothing {
            smooth: number("smooth", usual.smooth),
            most: number("most", usual.most),
            still: flag("still", false),
            parts: Parts { position: flag("position", true), rotation: flag("rotation", true), warp: flag("warp", true) },
        };
        Some(Self::new(Arc::new(shake), set))
    }
}

/// What is done to each frame, and how much they are all enlarged.
fn worked_out(shake: &Shake, set: Smoothing) -> (Vec<Read>, f32) {
    let Smoothing { smooth, most, still, parts } = set;
    let aspect = shake.aspect();
    let frames = shake.rate.as_f64();
    let most = f64::from(most);
    let path = shake.path();
    // How far from where it is to where it is wanted, at each frame.
    let shift_of = |path: &[f64]| -> Vec<f64> {
        let wanted = if still {
            // In the middle of all places it was in, where it takes the least to get to.
            let low = path.iter().copied().fold(f64::MAX, f64::min);
            let high = path.iter().copied().fold(f64::MIN, f64::max);
            vec![(low + high) / 2.0; path.len()]
        } else {
            smoothed(path, f64::from(smooth) * frames)
        };
        wanted.iter().zip(path).map(|(wanted, is)| wanted - is).collect()
    };
    let count = path[0].len();
    let used = [parts.position, parts.position, parts.rotation, parts.warp];
    let moved: [Vec<f64>; 4] =
        std::array::from_fn(|which| if used[which] { shift_of(&path[which]) } else { vec![0.0; count] });
    let shifts: Vec<Shift> = (0..count).map(|frame| std::array::from_fn(|which| moved[which][frame])).collect();
    // The same for each place, as shares of the picture's half width and half height.
    let mut bends = vec![[[0.0f64; 2]; PLACES]; count];
    if parts.warp && shake.has_bends() {
        for side in 0..2 * PLACES {
            let unit = f64::from(BEND_STEP) * if side % 2 == 0 { 2.0 / aspect } else { 2.0 };
            let mut at = 0i64;
            let mut path = vec![0.0];
            path.extend(shake.bends.iter().map(|bend| {
                at += i64::from(bend[side]);
                at as f64 * unit
            }));
            for (bend, shift) in bends.iter_mut().zip(shift_of(&path)) {
                bend[side / 2][side % 2] = shift;
            }
        }
    }
    // The most any place moves across and up: no point between them moves more.
    let furthest: Vec<[f64; 2]> = bends
        .iter()
        .map(|bend| std::array::from_fn(|side| bend.iter().map(|by| by[side].abs()).fold(0.0, f64::max)))
        .collect();
    // How much of each shift there is room for, and less round a frame with little room, so
    // that it comes and goes gently: no frame gets more than it has room for.
    let part = |shift: &Shift, share: f64| shift.map(|by| by * share);
    let needs = |shift: &Shift, bend: &[f64; 2], share: f64| zoom_for(&part(shift, share), bend.map(|by| by * share), aspect);
    let room: Vec<f64> = shifts
        .iter()
        .zip(&furthest)
        .map(|(shift, bend)| {
            if needs(shift, bend, 1.0) <= most {
                return 1.0;
            }
            let (mut low, mut high) = (0.0, 1.0);
            for _ in 0..16 {
                let middle = (low + high) / 2.0;
                if needs(shift, bend, middle) <= most { low = middle } else { high = middle }
            }
            low
        })
        .collect();
    let around = ((frames * 0.5) as usize).max(1);
    let last = room.len() - 1;
    let near = |values: &[f64], at: usize| at.saturating_sub(around)..(at + around).min(last).min(values.len() - 1) + 1;
    let shares = if room.iter().all(|share| *share >= 1.0) {
        room
    } else {
        let least: Vec<f64> = (0..=last).map(|at| room[near(&room, at)].iter().copied().fold(1.0, f64::min)).collect();
        (0..=last)
            .map(|at| {
                let near = &least[near(&least, at)];
                near.iter().sum::<f64>() / near.len() as f64
            })
            .collect()
    };
    let each = || shifts.iter().zip(&furthest).zip(&shares);
    let zoom = each().map(|((shift, bend), share)| needs(shift, bend, *share)).fold(1.0, f64::max).min(most);
    let read = each().zip(&bends).map(|(((shift, _), share), bend)| Read {
        turned: reading(&part(shift, *share), aspect, zoom).map(|value| value as f32),
        bend: bend.map(|by| by.map(|side| (side * share) as f32)),
    });
    (read.collect(), zoom as f32)
}

/// Where in the picture is read what is seen at a point of it, once what the picture shows is
/// moved by `shift` and enlarged `zoom` times.
fn reading([x, y, turn, grow]: &Shift, aspect: f64, zoom: f64) -> [f64; 6] {
    let (sin, cos) = turn.sin_cos();
    let size = (-grow).exp();
    let scale = size / zoom;
    [
        scale * cos,
        -scale * sin * aspect,
        scale * sin / aspect,
        scale * cos,
        -size * (cos * x + sin * y) * 2.0 / aspect,
        -size * (cos * y - sin * x) * 2.0,
    ]
}

/// How much a frame moved by `shift` has to be enlarged for its edges not to be seen, when it
/// is bent by `bend` across and up at most.
fn zoom_for(shift: &Shift, bend: [f64; 2], aspect: f64) -> f64 {
    let [a, b, c, d, e, f] = reading(shift, aspect, 1.0);
    let side = |reach: f64, off: f64| if off < 1.0 { reach / (1.0 - off) } else { f64::INFINITY };
    side(a.abs() + c.abs(), e.abs() + bend[0]).max(side(b.abs() + d.abs(), f.abs() + bend[1])).max(1.0)
}

/// `values` smoothed over about `spread` of them: close to a Gaussian, by three passes of a
/// moving mean. At its ends it is taken to go on as it came, so a steady pan stays one.
fn smoothed(values: &[f64], spread: f64) -> Vec<f64> {
    // Three passes of a mean over 2r + 1 spread as much as a Gaussian of sqrt(r (r + 1)).
    let reach = (((1.0 + 4.0 * spread * spread).sqrt() - 1.0) / 2.0).round() as i64;
    let mut values = values.to_vec();
    let last = values.len() as i64 - 1;
    if reach < 1 || last < 1 {
        return values;
    }
    for _ in 0..3 {
        let at = |place: i64| {
            if place < 0 {
                2.0 * values[0] - values[(-place).min(last) as usize]
            } else if place > last {
                2.0 * values[last as usize] - values[(2 * last - place).max(0) as usize]
            } else {
                values[place as usize]
            }
        };
        let mut sum: f64 = (-reach..=reach).map(at).sum();
        let mut out = Vec::with_capacity(values.len());
        for place in 0..=last {
            out.push(sum / (2 * reach + 1) as f64);
            sum += at(place + reach + 1) - at(place - reach);
        }
        values = out;
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: Rate = Rate::new(30, 1);

    /// A camera that pans to the right and trembles, turning a little too.
    fn trembling(count: usize, much: f32) -> Arc<Shake> {
        let place = |frame: usize| {
            let at = frame as f32;
            [at * 0.002 + much * (at * 2.1).sin(), much * (at * 1.7).cos(), 0.3 * much * (at * 1.3).sin(), 0.0]
        };
        let moves: Vec<Move> = (0..count)
            .map(|frame| {
                let ([x, y, turn, _], [to_x, to_y, to_turn, _]) = (place(frame), place(frame + 1));
                Move { x: to_x - x, y: to_y - y, turn: to_turn - turn, grow: 0.0 }
            })
            .collect();
        // The top trembles more than the bottom.
        let bend = |frame: usize| -> Bend {
            let by = |at: usize| 0.2 * much * (at as f32 * 2.7).sin();
            std::array::from_fn(|place| [if place < BENDS.0 { by(frame + 1) - by(frame) } else { 0.0 }, 0.0])
        };
        let bends: Vec<Bend> = (0..count).map(bend).collect();
        Arc::new(Shake::new(100, &moves, &bends, RATE, (1920, 1080)))
    }

    /// Where the camera is seen to be at each frame once steadied.
    fn seen(steady: &Steady) -> Vec<f64> {
        let path = steady.shake.path();
        let aspect = steady.shake.aspect();
        // What is seen in the middle was read at (e, f): the picture moved by the opposite.
        (0..path[0].len())
            .map(|at| path[0][at] - f64::from(steady.read[at].turned[4]) * aspect / 2.0)
            .collect()
    }

    fn roughness(path: &[f64]) -> f64 {
        path.windows(3).map(|at| (at[2] - 2.0 * at[1] + at[0]).abs()).sum::<f64>() / path.len() as f64
    }

    #[test]
    fn a_trembling_pan_becomes_a_smooth_one() {
        let shake = trembling(300, 0.01);
        let steady = Steady::new(shake.clone(), Smoothing::USUAL);
        let (before, after) = (shake.path()[0].clone(), seen(&steady));
        assert!(roughness(&after) < roughness(&before) / 20.0, "{} {}", roughness(&after), roughness(&before));
        // It still pans as far.
        assert!((after[300] - after[0] - 0.6).abs() < 0.03);
        assert!(steady.zoom() > 1.0 && steady.zoom() < 1.1, "{}", steady.zoom());
        // A shake smaller than is asked for is left as it is with no shake to take out.
        let calm = Steady::new(Arc::new(Shake::new(0, &[Move::default(); 20], &[], RATE, (16, 9))), Smoothing::USUAL);
        assert_eq!((calm.zoom(), calm.at(5)), (1.0, Read::AS_RECORDED));
    }

    #[test]
    fn no_edge_is_seen_and_no_more_is_enlarged_than_allowed() {
        for (much, most, still) in [(0.01, 1.25, false), (0.2, 1.1, false), (0.05, 1.3, true)] {
            let steady = Steady::new(trembling(300, much), Smoothing { smooth: 2.0, most, still, parts: Parts::ALL });
            assert!(steady.zoom() <= most);
            for frame in 100..=400 {
                let read = steady.at(frame);
                let [a, b, c, d, e, f] = read.turned;
                let bent = read.bent().unwrap_or_default();
                let most = |side: usize| bent.iter().map(|by| by[side].abs()).fold(0.0, f32::max);
                for (x, y) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
                    let (x, y) = (a * x + c * y + e, b * x + d * y + f);
                    assert!(x.abs() + most(0) < 1.0001 && y.abs() + most(1) < 1.0001, "{much} at {frame}: {x} {y}");
                }
            }
        }
    }

    #[test]
    fn only_the_parts_asked_for_are_taken_out() {
        const NONE: Parts = Parts { position: false, rotation: false, warp: false };
        let shake = trembling(200, 0.01);
        for parts in [
            Parts { position: true, ..NONE },
            Parts { rotation: true, ..NONE },
            Parts { warp: true, ..NONE },
            Parts { warp: false, ..Parts::ALL },
            Parts::ALL,
        ] {
            let steady = Steady::new(shake.clone(), Smoothing { parts, ..Smoothing::USUAL });
            let all: Vec<Read> = (100..=300).map(|frame| steady.at(frame)).collect();
            let some = |of: &dyn Fn(&Read) -> bool| all.iter().any(of);
            assert_eq!(some(&|read| read.turned[4].abs() > 1e-6), parts.position, "{parts:?}");
            assert_eq!(some(&|read| read.turned[1].abs() > 1e-6), parts.rotation, "{parts:?}");
            assert_eq!(some(&|read| read.bent().is_some()), parts.warp, "{parts:?}");
        }
        let none = Steady::new(shake, Smoothing { parts: NONE, ..Smoothing::USUAL });
        assert_eq!((none.zoom(), none.at(150)), (1.0, Read::AS_RECORDED));
    }

    #[test]
    fn a_bend_is_smooth_and_no_more_than_its_places() {
        let mut bend = [[0.0; 2]; PLACES];
        bend[BENDS.0 + 2] = [0.1, -0.2];
        let bent = Read { bend, ..Read::AS_RECORDED }.bent().unwrap();
        assert_eq!(bent.len(), BENT.0 * BENT.1);
        let most = bent.iter().map(|by| by[0]).fold(0.0, f32::max);
        assert!(most > 0.03 && most <= 0.1);
        // The same everywhere is the same everywhere.
        let even = Read { bend: [[0.05, 0.0]; PLACES], ..Read::AS_RECORDED }.bent().unwrap();
        assert!(even.iter().all(|by| (by[0] - 0.05).abs() < 1e-6 && by[1] == 0.0));
    }

    #[test]
    fn a_camera_held_still_stays_in_one_place() {
        let moves: Vec<Move> = (0..200).map(|at| Move { x: 0.004 * (at as f32 * 0.9).sin(), ..Move::default() }).collect();
        let shake = Arc::new(Shake::new(0, &moves, &[], RATE, (1920, 1080)));
        let after = seen(&Steady::new(shake, Smoothing { still: true, ..Smoothing::USUAL }));
        let spread = after.iter().fold(f64::MIN, |a, b| a.max(*b)) - after.iter().fold(f64::MAX, |a, b| a.min(*b));
        assert!(spread < 1e-4, "{spread}");
    }

    #[test]
    fn it_comes_back_from_a_file() {
        let parts = Parts { position: false, ..Parts::ALL };
        let steady = Steady::new(trembling(40, 0.02), Smoothing { smooth: 0.7, most: 1.5, still: true, parts });
        let back = Steady::from_value(&steady.value()).unwrap();
        assert!(back.shake().has_bends() && back.at(120).bent().is_some());
        assert_eq!(back, steady);
        assert_eq!(back.at(120), steady.at(120));
        assert!(back.shake().covers(100, 140) && !back.shake().covers(90, 140) && !back.shake().covers(100, 200));
        // One from before parts and bending: all of what there is.
        let mut older = steady.value();
        for new in ["position", "rotation", "warp", "bends"] {
            older.as_object_mut().unwrap().remove(new);
        }
        let older = Steady::from_value(&older).unwrap();
        assert!(older.set().parts == Parts::ALL && !older.shake().has_bends() && older.at(120).bent().is_none());
        let mut broken = steady.value();
        broken["moves"] = json!("zz");
        assert!(Steady::from_value(&broken).is_none());
    }
}
