//! Taking the singing out of a song, or leaving it alone. In most songs the voice is mixed
//! into the middle: the same in both channels, where instruments lean to one side or differ
//! between the two. Taken apart into its frequencies a short stretch at a time, what is alike in
//! both channels, at the heights voices have, is held to be the voice.
//!
//! It is a reckoning, not a recognition: other sounds in the middle at those heights (a snare, a
//! solo) go with the voice, an echo of the voice to the sides stays, and a recording in mono is
//! all middle.

use std::f32::consts::PI;

use cannotcut_timeline::Vocals;

use cannotcut_media::CHANNELS;

/// Samples taken apart at a time, 85 ms at 48 kHz: long enough to tell notes apart.
const SIZE: usize = 4096;
/// Each stretch starts this long after the one before; each sample is in four of them.
const HOP: usize = SIZE / 4;
/// Voices are between these heights, in hertz: under the first are the bass and the kick drum.
/// Each edge is eased over half its height.
const LOWEST: f32 = 130.0;
const HIGHEST: f32 = 12_000.0;

/// How far before the first sample wanted reading has to start.
pub const LEAD: usize = SIZE - HOP;
/// Steps passed over at first: until what comes out was read `LEAD` samples in.
const EARLY: usize = 2 * LEAD / HOP;

pub struct Splitter {
    keep_voice: bool,
    window: Vec<f32>,
    /// How much each frequency can be a voice's.
    band: Vec<f32>,
    turns: Vec<(f32, f32)>,
    /// The last stretch read, left and right.
    input: Vec<(f32, f32)>,
    /// Stretches put together so far; the first `HOP` samples are whole.
    output: Vec<(f32, f32)>,
    /// Whole samples not handed out yet.
    ready: Vec<f32>,
    taken: usize,
    early: usize,
}

impl Splitter {
    /// None for a clip heard as it is.
    pub fn new(vocals: Vocals, rate: u32) -> Option<Self> {
        let keep_voice = match vocals {
            Vocals::Keep => return None,
            Vocals::Remove => false,
            Vocals::Only => true,
        };
        let turn = |at: usize| 2.0 * PI * at as f32 / SIZE as f32;
        let band = |bin: usize| {
            let height = bin as f32 * rate as f32 / SIZE as f32;
            let ease = |along: f32| {
                let along = along.clamp(0.0, 1.0);
                along * along * (3.0 - 2.0 * along)
            };
            ease((height - LOWEST * 0.75) / (LOWEST * 0.5)) * ease((HIGHEST * 1.25 - height) / (HIGHEST * 0.5))
        };
        Some(Self {
            keep_voice,
            // Twice over, before and after, four of them together add up to 1.5.
            window: (0..SIZE).map(|at| (0.5 - 0.5 * turn(at).cos()) / 1.5_f32.sqrt()).collect(),
            band: (0..=SIZE / 2).map(band).collect(),
            turns: (0..SIZE / 2).map(|at| (turn(at).cos(), -turn(at).sin())).collect(),
            input: vec![(0.0, 0.0); SIZE],
            output: vec![(0.0, 0.0); SIZE],
            ready: Vec::new(),
            taken: 0,
            early: EARLY,
        })
    }

    /// Fills `out`, interleaved, with the next samples, reading as many as that takes from
    /// `read`. What comes out first is `LEAD` samples after what was read first.
    pub fn read<E>(
        &mut self,
        out: &mut [f32],
        mut read: impl FnMut(&mut [f32]) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut filled = 0;
        while filled < out.len() {
            if self.taken == self.ready.len() {
                self.step(&mut read)?;
                continue;
            }
            let count = (out.len() - filled).min(self.ready.len() - self.taken);
            out[filled..filled + count].copy_from_slice(&self.ready[self.taken..self.taken + count]);
            filled += count;
            self.taken += count;
        }
        Ok(())
    }

    /// Reads the next stretch and puts out the samples it completes.
    fn step<E>(&mut self, read: &mut impl FnMut(&mut [f32]) -> Result<(), E>) -> Result<(), E> {
        let mut fresh = vec![0.0; HOP * CHANNELS];
        read(&mut fresh)?;
        self.input.drain(..HOP);
        self.input.extend(fresh.chunks_exact(CHANNELS).map(|pair| (pair[0], pair[1])));
        // Two channels in one go: left as the real part, right as the imaginary.
        let mut both: Vec<(f32, f32)> = (self.input.iter().zip(&self.window))
            .map(|((left, right), window)| (left * window, right * window))
            .collect();
        transform(&mut both, &self.turns);
        for bin in 0..=SIZE / 2 {
            let mirror = (SIZE - bin) % SIZE;
            let (a, b) = (both[bin], both[mirror]);
            let left = ((a.0 + b.0) / 2.0, (a.1 - b.1) / 2.0);
            let right = ((a.1 + b.1) / 2.0, (b.0 - a.0) / 2.0);
            // What the channels share, against how they differ: what they share beyond that is in
            // the middle. A sound to one side has as much of both, and so none.
            let shared = (left.0 + right.0).hypot(left.1 + right.1);
            let differing = (left.0 - right.0).hypot(left.1 - right.1);
            let voice = (1.0 - differing / (shared + 1e-9)).max(0.0) * self.band[bin];
            let middle = ((left.0 + right.0) / 2.0 * voice, (left.1 + right.1) / 2.0 * voice);
            let (left, right) = if self.keep_voice {
                (middle, middle)
            } else {
                ((left.0 - middle.0, left.1 - middle.1), (right.0 - middle.0, right.1 - middle.1))
            };
            both[bin] = (left.0 - right.1, left.1 + right.0);
            both[mirror] = (left.0 + right.1, right.0 - left.1);
        }
        // Back again: the same transform with the parts changed over.
        both.iter_mut().for_each(|value| *value = (value.1, value.0));
        transform(&mut both, &self.turns);
        for ((sum, value), window) in self.output.iter_mut().zip(&both).zip(&self.window) {
            sum.0 += value.1 * window / SIZE as f32;
            sum.1 += value.0 * window / SIZE as f32;
        }
        self.ready.clear();
        self.taken = 0;
        self.ready.extend(self.output.drain(..HOP).flat_map(|(left, right)| [left, right]));
        self.output.resize(SIZE, (0.0, 0.0));
        if self.early > 0 {
            self.early -= 1;
            self.ready.clear();
        }
        Ok(())
    }
}

/// The frequencies of `values`, in place; as many as a power of two. `turns` are the turns of a
/// circle in as many steps, the first half.
fn transform(values: &mut [(f32, f32)], turns: &[(f32, f32)]) {
    let count = values.len();
    let shift = usize::BITS - count.trailing_zeros();
    for at in 0..count {
        let other = at.reverse_bits() >> shift;
        if at < other {
            values.swap(at, other);
        }
    }
    let mut half = 1;
    while half < count {
        let stride = count / (2 * half);
        for block in values.chunks_exact_mut(2 * half) {
            let (low, high) = block.split_at_mut(half);
            for ((a, b), turn) in low.iter_mut().zip(high).zip(turns.iter().step_by(stride)) {
                let turned = (b.0 * turn.0 - b.1 * turn.1, b.0 * turn.1 + b.1 * turn.0);
                *b = (a.0 - turned.0, a.1 - turned.1);
                *a = (a.0 + turned.0, a.1 + turned.1);
            }
        }
        half *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn tone(height: f32, at: usize) -> f32 {
        (2.0 * PI * height * at as f32 / RATE as f32).sin() * 0.3
    }

    /// A voice in the middle at 440 Hz, a guitar on the left at 1000, a bass in the middle at 55.
    fn song(at: usize) -> [f32; 2] {
        let middle = tone(440.0, at) + tone(55.0, at);
        [middle + tone(1000.0, at), middle]
    }

    /// How loud a tone is in one channel, against how it went in.
    fn heard(sound: &[f32], channel: usize, height: f32) -> f32 {
        let (mut real, mut imaginary) = (0.0_f64, 0.0_f64);
        let count = sound.len() / CHANNELS;
        for at in 0..count {
            let turn = 2.0 * std::f64::consts::PI * f64::from(height) * at as f64 / f64::from(RATE);
            real += f64::from(sound[at * CHANNELS + channel]) * turn.cos();
            imaginary += f64::from(sound[at * CHANNELS + channel]) * turn.sin();
        }
        (2.0 * real.hypot(imaginary) / count as f64 / 0.3) as f32
    }

    fn split(vocals: Vocals) -> Vec<f32> {
        let mut splitter = Splitter::new(vocals, RATE).unwrap();
        let mut at = 0;
        let mut out = vec![0.0; RATE as usize * CHANNELS];
        // In pieces of an odd size, as they are asked for.
        for piece in out.chunks_mut(997 * CHANNELS) {
            let read = splitter.read(piece, |fresh| {
                for pair in fresh.chunks_exact_mut(CHANNELS) {
                    pair.copy_from_slice(&song(at));
                    at += 1;
                }
                Ok::<(), ()>(())
            });
            read.unwrap();
        }
        out
    }

    #[test]
    fn the_middle_is_taken_out_or_left_alone() {
        let without = split(Vocals::Remove);
        assert!(heard(&without, 0, 440.0) < 0.05 && heard(&without, 1, 440.0) < 0.05);
        assert!((heard(&without, 0, 1000.0) - 1.0).abs() < 0.05);
        assert!((heard(&without, 1, 55.0) - 1.0).abs() < 0.05);
        let only = split(Vocals::Only);
        assert!((heard(&only, 0, 440.0) - 1.0).abs() < 0.05 && (heard(&only, 1, 440.0) - 1.0).abs() < 0.05);
        assert!(heard(&only, 0, 1000.0) < 0.05 && heard(&only, 0, 55.0) < 0.05);
        assert!(Splitter::new(Vocals::Keep, RATE).is_none());
    }

    #[test]
    fn the_two_parts_make_the_whole_and_stay_in_time() {
        let (without, only) = (split(Vocals::Remove), split(Vocals::Only));
        for at in 0..RATE as usize {
            let wanted = song(at + LEAD);
            for channel in 0..CHANNELS {
                let whole = without[at * CHANNELS + channel] + only[at * CHANNELS + channel];
                assert!((whole - wanted[channel]).abs() < 0.001, "{whole} not {} at {at}", wanted[channel]);
            }
        }
    }
}
