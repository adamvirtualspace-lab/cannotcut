//! Turning a sound down only where it would go over the loudest there is, and back up after, so
//! that a quiet recording can be raised without its few loud moments breaking up.

use std::collections::VecDeque;

use cannotcut_media::CHANNELS;

/// The loudest that comes out: 1 dB under the most there is, for what turning it into a film's
/// sound adds.
pub const CEILING: f32 = 0.891;
/// How long before a peak it starts to turn down, in seconds.
const AHEAD: f32 = 0.005;
/// How long it takes to come most of the way back.
const BACK: f32 = 0.12;

pub struct Limiter {
    ahead: usize,
    back: f32,
    /// Samples that came in and have not gone out, interleaved.
    waiting: VecDeque<f32>,
    /// The number of the next sample in.
    count: u64,
    /// The least of what the samples ahead allow, with their numbers: each more than the one
    /// before it.
    least: VecDeque<(u64, f32)>,
    level: f32,
    /// The levels of the last `ahead` samples, and their sum: what goes out is turned down by
    /// their mean, which gets to a peak's level just as the peak does.
    levels: VecDeque<f32>,
    sum: f64,
}

impl Limiter {
    pub fn new(rate: u32) -> Self {
        let samples = |seconds: f32| (seconds * rate as f32).max(1.0);
        Self {
            ahead: samples(AHEAD) as usize,
            back: 1.0 - (-1.0 / samples(BACK)).exp(),
            waiting: VecDeque::new(),
            count: 0,
            least: VecDeque::new(),
            level: 1.0,
            levels: VecDeque::new(),
            sum: 0.0,
        }
    }

    /// How many samples more have to go in than come out.
    pub fn ahead(&self) -> usize {
        self.ahead
    }

    /// Takes the next samples, interleaved, and gives those it is done with to `out`.
    pub fn pass(&mut self, samples: &[f32], mut out: impl FnMut(f32)) {
        for pair in samples.chunks_exact(CHANNELS) {
            let peak = pair.iter().fold(0.0_f32, |peak, value| peak.max(value.abs()));
            let allows = if peak > CEILING { CEILING / peak } else { 1.0 };
            while self.least.back().is_some_and(|(_, least)| *least >= allows) {
                self.least.pop_back();
            }
            self.least.push_back((self.count, allows));
            self.waiting.extend(pair);
            self.count += 1;
            let Some(leaving) = self.count.checked_sub(self.ahead as u64 + 1) else {
                continue;
            };
            while self.least.front().is_some_and(|(at, _)| *at < leaving) {
                self.least.pop_front();
            }
            let least = self.least.front().map_or(1.0, |(_, least)| *least);
            if self.levels.is_empty() {
                // As if it had been this loud before.
                self.level = least;
                self.levels.extend(std::iter::repeat_n(least, self.ahead + 1));
                self.sum = f64::from(least) * (self.ahead + 1) as f64;
            }
            self.level = least.min(self.level + (1.0 - self.level) * self.back);
            self.sum += f64::from(self.level) - f64::from(self.levels.pop_front().unwrap_or(1.0));
            self.levels.push_back(self.level);
            let turned = (self.sum / (self.ahead + 1) as f64) as f32;
            for value in self.waiting.drain(..CHANNELS) {
                // The last bit is what adding up over hours is out by.
                out((value * turned).clamp(-CEILING, CEILING));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_are_kept_under_the_most_and_the_rest_is_left() {
        let quiet = |at: usize| 0.3 * (at as f32 * 0.05).sin();
        let mut sound: Vec<f32> = (0..48_000).flat_map(|at| [quiet(at), quiet(at)]).collect();
        for at in 24_000..24_050 {
            sound[at * 2] = 3.0;
        }
        let mut limiter = Limiter::new(48_000);
        let mut out = Vec::new();
        for piece in sound.chunks(2 * 777) {
            limiter.pass(piece, |value| out.push(value));
        }
        assert_eq!(out.len(), sound.len() - 2 * limiter.ahead());
        assert!(out.iter().all(|value| value.abs() <= CEILING));
        // Untouched until just before the peak, and again a while after it.
        assert!((0..2 * 23_700).all(|at| (out[at] - sound[at]).abs() < 1e-5));
        assert!((2 * 47_000..out.len()).all(|at| (out[at] - sound[at]).abs() < 1e-2));
        // Turned down over some samples, never at once.
        let turned = |at: usize| out[at * 2 + 1] / sound[at * 2 + 1];
        assert!(turned(23_900) < 0.95 && turned(23_800) > turned(23_950), "{} {}", turned(23_800), turned(23_950));
    }
}
