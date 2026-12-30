//! A shaky picture held steady. How the camera moved is measured once, from each frame of the
//! media to the next (see `cannotcut_media::measure_shake`), and kept with the clip. From that a
//! smoother path is worked out, and each frame is moved from where the camera was to where that
//! path is, and enlarged as much as it takes to keep the picture's edges out of sight.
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

/// What a kept move is counted in, for places and for turns and growth.
const PLACE_STEP: f32 = 1.0 / 20_000.0;
const TURN_STEP: f32 = 1.0 / 10_000.0;

/// How the camera moved over a stretch of a media file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shake {
    /// The frame of the media the first move leads away from.
    first: i64,
    /// From each frame to the next.
    moves: Vec<[i16; 4]>,
    /// The media's frame rate.
    rate: Rate,
    /// The size of its pictures, for their shape.
    size: (u32, u32),
}

impl Shake {
    pub fn new(first: i64, moves: &[Move], rate: Rate, size: (u32, u32)) -> Self {
        let kept = |value: f32, step: f32| (value / step).round() as i16;
        let moves = moves
            .iter()
            .map(|by| [kept(by.x, PLACE_STEP), kept(by.y, PLACE_STEP), kept(by.turn, TURN_STEP), kept(by.grow, TURN_STEP)])
            .collect();
        Self { first, moves, rate, size: (size.0.max(1), size.1.max(1)) }
    }

    /// Whether it tells of all frames of the media from `first` to `last`; a few at the very end
    /// may be missing, as files say they have more than they do.
    pub fn covers(&self, first: i64, last: i64) -> bool {
        let spare = (self.rate.as_f64() / 2.0) as i64;
        self.first <= first && self.first + self.moves.len() as i64 + spare >= last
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
    /// Over about how many seconds the camera's movement is smoothed.
    smooth: f32,
    /// How many times the picture is enlarged at most. Where that is not enough to keep its
    /// edges out of sight, some of the movement stays.
    most: f32,
    /// As if the camera stood still, rather than moving smoothly.
    still: bool,
    shake: Arc<Shake>,
    /// For each frame, where in the picture is read what is seen at a point of it.
    read: Arc<Vec<[f32; 6]>>,
    zoom: f32,
}

impl PartialEq for Steady {
    fn eq(&self, other: &Self) -> bool {
        // The rest follows from these.
        (self.smooth, self.most, self.still) == (other.smooth, other.most, other.still) && self.shake == other.shake
    }
}

/// A movement of one frame that takes out its shake: x, y, turn and growth.
type Shift = [f64; 4];

impl Steady {
    /// Seconds of smoothing, and times enlarged at most.
    pub const SMOOTHS: std::ops::RangeInclusive<f32> = 0.1..=5.0;
    pub const MOSTS: std::ops::RangeInclusive<f32> = 1.02..=2.0;
    pub const USUAL_SMOOTH: f32 = 1.0;
    pub const USUAL_MOST: f32 = 1.25;

    pub fn new(shake: Arc<Shake>, smooth: f32, most: f32, still: bool) -> Self {
        let within = |value: f32, range: std::ops::RangeInclusive<f32>, usual: f32| {
            if value.is_finite() { value.clamp(*range.start(), *range.end()) } else { usual }
        };
        let smooth = within(smooth, Self::SMOOTHS, Self::USUAL_SMOOTH);
        let most = within(most, Self::MOSTS, Self::USUAL_MOST);
        let (read, zoom) = worked_out(&shake, smooth, most, still);
        Self { smooth, most, still, shake, read: Arc::new(read), zoom }
    }

    /// The same shake, taken out another way.
    pub fn with(&self, smooth: f32, most: f32, still: bool) -> Self {
        Self::new(self.shake.clone(), smooth, most, still)
    }

    pub fn smooth(&self) -> f32 {
        self.smooth
    }

    pub fn most(&self) -> f32 {
        self.most
    }

    pub fn still(&self) -> bool {
        self.still
    }

    pub fn shake(&self) -> &Arc<Shake> {
        &self.shake
    }

    /// How many times the picture is enlarged.
    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Where in the picture is read what is seen at a point of it at `frame` of the media: as
    /// an `Affine`, from -1 to 1 across the picture, y up.
    pub fn at(&self, frame: i64) -> [f32; 6] {
        let place = (frame - self.shake.first).clamp(0, self.read.len() as i64 - 1);
        self.read[place as usize]
    }

    pub(crate) fn value(&self) -> Value {
        let mut moves = String::with_capacity(self.shake.moves.len() * 16);
        for value in self.shake.moves.iter().flatten() {
            moves.push_str(&format!("{:04x}", *value as u16));
        }
        json!({
            "smooth": self.smooth, "most": self.most, "still": self.still,
            "first": self.shake.first,
            "rate": [self.shake.rate.num, self.shake.rate.den],
            "size": [self.shake.size.0, self.shake.size.1],
            "moves": moves,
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
        let moves = numbers?.chunks_exact(4).map(|by| [by[0], by[1], by[2], by[3]]).collect();
        let (num, den) = pair("rate")?;
        let shake = Shake { first: value.get("first")?.as_i64()?, moves, rate: Rate::new(num, den), size: pair("size")? };
        let still = value.get("still").and_then(Value::as_bool).unwrap_or(false);
        Some(Self::new(Arc::new(shake), number("smooth", Self::USUAL_SMOOTH), number("most", Self::USUAL_MOST), still))
    }
}

/// What is done to each frame, and how much they are all enlarged.
fn worked_out(shake: &Shake, smooth: f32, most: f32, still: bool) -> (Vec<[f32; 6]>, f32) {
    let aspect = shake.aspect();
    let frames = shake.rate.as_f64();
    let most = f64::from(most);
    let path = shake.path();
    let wanted = path.each_ref().map(|path| {
        if still {
            // In the middle of all places it was in, where it takes the least to get to.
            let low = path.iter().copied().fold(f64::MAX, f64::min);
            let high = path.iter().copied().fold(f64::MIN, f64::max);
            vec![(low + high) / 2.0; path.len()]
        } else {
            smoothed(path, f64::from(smooth) * frames)
        }
    });
    let shifts: Vec<Shift> =
        (0..path[0].len()).map(|frame| std::array::from_fn(|which| wanted[which][frame] - path[which][frame])).collect();
    // How much of each shift there is room for, and less round a frame with little room, so
    // that it comes and goes gently: no frame gets more than it has room for.
    let part = |shift: &Shift, share: f64| shift.map(|by| by * share);
    let room: Vec<f64> = shifts
        .iter()
        .map(|shift| {
            if zoom_for(shift, aspect) <= most {
                return 1.0;
            }
            let (mut low, mut high) = (0.0, 1.0);
            for _ in 0..16 {
                let middle = (low + high) / 2.0;
                if zoom_for(&part(shift, middle), aspect) <= most { low = middle } else { high = middle }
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
    let shifts: Vec<Shift> = shifts.iter().zip(&shares).map(|(shift, share)| part(shift, *share)).collect();
    let zoom = shifts.iter().map(|shift| zoom_for(shift, aspect)).fold(1.0, f64::max).min(most);
    (shifts.iter().map(|shift| reading(shift, aspect, zoom).map(|value| value as f32)).collect(), zoom as f32)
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

/// How much a frame moved by `shift` has to be enlarged for its edges not to be seen.
fn zoom_for(shift: &Shift, aspect: f64) -> f64 {
    let [a, b, c, d, e, f] = reading(shift, aspect, 1.0);
    let side = |reach: f64, off: f64| if off.abs() < 1.0 { reach / (1.0 - off.abs()) } else { f64::INFINITY };
    side(a.abs() + c.abs(), e).max(side(b.abs() + d.abs(), f)).max(1.0)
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
        Arc::new(Shake::new(100, &moves, RATE, (1920, 1080)))
    }

    /// Where the camera is seen to be at each frame once steadied.
    fn seen(steady: &Steady) -> Vec<f64> {
        let path = steady.shake.path();
        let aspect = steady.shake.aspect();
        // What is seen in the middle was read at (e, f): the picture moved by the opposite.
        (0..path[0].len())
            .map(|at| path[0][at] - f64::from(steady.read[at][4]) * aspect / 2.0)
            .collect()
    }

    fn roughness(path: &[f64]) -> f64 {
        path.windows(3).map(|at| (at[2] - 2.0 * at[1] + at[0]).abs()).sum::<f64>() / path.len() as f64
    }

    #[test]
    fn a_trembling_pan_becomes_a_smooth_one() {
        let shake = trembling(300, 0.01);
        let steady = Steady::new(shake.clone(), 1.0, 1.25, false);
        let (before, after) = (shake.path()[0].clone(), seen(&steady));
        assert!(roughness(&after) < roughness(&before) / 20.0, "{} {}", roughness(&after), roughness(&before));
        // It still pans as far.
        assert!((after[300] - after[0] - 0.6).abs() < 0.03);
        assert!(steady.zoom() > 1.0 && steady.zoom() < 1.1, "{}", steady.zoom());
        // A shake smaller than is asked for is left as it is with no shake to take out.
        let calm = Steady::new(Arc::new(Shake::new(0, &[Move::default(); 20], RATE, (16, 9))), 1.0, 1.25, false);
        assert_eq!((calm.zoom(), calm.at(5)), (1.0, [1.0, -0.0, 0.0, 1.0, -0.0, -0.0]));
    }

    #[test]
    fn no_edge_is_seen_and_no_more_is_enlarged_than_allowed() {
        for (much, most, still) in [(0.01, 1.25, false), (0.2, 1.1, false), (0.05, 1.3, true)] {
            let steady = Steady::new(trembling(300, much), 2.0, most, still);
            assert!(steady.zoom() <= most);
            for frame in 100..=400 {
                let [a, b, c, d, e, f] = steady.at(frame);
                for (x, y) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
                    let (x, y) = (a * x + c * y + e, b * x + d * y + f);
                    assert!(x.abs() < 1.0001 && y.abs() < 1.0001, "{much} at {frame}: {x} {y}");
                }
            }
        }
    }

    #[test]
    fn a_camera_held_still_stays_in_one_place() {
        let moves: Vec<Move> = (0..200).map(|at| Move { x: 0.004 * (at as f32 * 0.9).sin(), ..Move::default() }).collect();
        let shake = Arc::new(Shake::new(0, &moves, RATE, (1920, 1080)));
        let after = seen(&Steady::new(shake, 1.0, 1.25, true));
        let spread = after.iter().fold(f64::MIN, |a, b| a.max(*b)) - after.iter().fold(f64::MAX, |a, b| a.min(*b));
        assert!(spread < 1e-4, "{spread}");
    }

    #[test]
    fn it_comes_back_from_a_file() {
        let steady = Steady::new(trembling(40, 0.02), 0.7, 1.5, true);
        let back = Steady::from_value(&steady.value()).unwrap();
        assert_eq!(back, steady);
        assert_eq!(back.at(120), steady.at(120));
        assert!(back.shake().covers(100, 140) && !back.shake().covers(90, 140) && !back.shake().covers(100, 200));
        let mut broken = steady.value();
        broken["moves"] = json!("zz");
        assert!(Steady::from_value(&broken).is_none());
    }
}
