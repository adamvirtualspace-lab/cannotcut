//! Making a sound longer or shorter without changing its pitch: short overlapping pieces of it
//! are laid closer together or further apart, each taken from where it fits best onto the one
//! before (WSOLA). Read faster or slower afterwards, that changes the pitch and not the length.

use std::f32::consts::PI;

use cannotcut_media::CHANNELS;

/// How long a piece is, in seconds: some periods of a low voice.
const PIECE: f64 = 0.040;
/// How far from its place a piece may be taken, in seconds: a period of a low voice.
const SEARCH: f64 = 0.010;
/// Samples compared are this far apart at first, then every one around the best.
const COARSE: usize = 4;

pub struct Stretcher {
    /// Samples read for each put out.
    tempo: f64,
    /// Half a piece: each starts this long after the one before.
    hop: usize,
    search: usize,
    window: Vec<f32>,
    /// What was read and may still be needed, interleaved, and its first sample's number.
    input: Vec<f32>,
    /// The same with both channels as one, to compare by.
    alike: Vec<f32>,
    first: usize,
    /// Where the piece before was taken from.
    last: Option<usize>,
    pieces: usize,
    /// The second half of the piece before, still to be added to.
    tail: Vec<f32>,
    ready: Vec<f32>,
    taken: usize,
}

impl Stretcher {
    /// For a sound whose pitch is to be `semitones` higher once what comes out is read
    /// [`factor`] times as fast; None for one left as it is.
    pub fn new(semitones: f32, rate: u32) -> Option<Self> {
        if semitones == 0.0 {
            return None;
        }
        let hop = (PIECE * f64::from(rate) / 2.0) as usize;
        Some(Self {
            tempo: 1.0 / factor(semitones),
            hop,
            search: (SEARCH * f64::from(rate)) as usize,
            // Overlapping by half, two of them add up to one.
            window: (0..2 * hop).map(|at| 0.5 - 0.5 * (PI * at as f32 / hop as f32).cos()).collect(),
            input: Vec::new(),
            alike: Vec::new(),
            first: 0,
            last: None,
            pieces: 0,
            tail: vec![0.0; hop * CHANNELS],
            ready: Vec::new(),
            taken: 0,
        })
    }

    /// How far before the first sample wanted reading has to start.
    pub fn lead(&self) -> usize {
        self.hop + self.search
    }

    /// Fills `out`, interleaved, with the next samples, reading as many as that takes from
    /// `read`.
    pub fn read<E>(&mut self, out: &mut [f32], mut read: impl FnMut(&mut [f32]) -> Result<(), E>) -> Result<(), E> {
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

    /// Lays the next piece down, and puts out what it completes.
    fn step<E>(&mut self, read: &mut impl FnMut(&mut [f32]) -> Result<(), E>) -> Result<(), E> {
        let (hop, length) = (self.hop, 2 * self.hop);
        // Its middle is heard `pieces` hops in: the first half of the first is before the start.
        let middle = self.lead() as f64 + (self.pieces * hop) as f64 * self.tempo;
        let place = middle as usize - hop;
        let from = place.saturating_sub(self.search);
        let next = self.last.map(|last| last + hop);
        let until = (place + self.search).max(next.unwrap_or(0)) + length + 1;
        // Nothing before the place looked from, or the piece the last one goes on with.
        let drop = from.min(next.unwrap_or(from)).max(self.first);
        self.input.drain(..((drop - self.first) * CHANNELS).min(self.input.len()));
        self.alike.drain(..(drop - self.first).min(self.alike.len()));
        self.first = drop;
        let held = self.first + self.alike.len();
        if until > held {
            let start = self.input.len();
            self.input.resize(start + (until - held) * CHANNELS, 0.0);
            read(&mut self.input[start..])?;
            self.alike.extend(self.input[start..].chunks_exact(CHANNELS).map(|pair| pair[0] + pair[1]));
        }
        let taken = match next {
            Some(next) => self.best(next, from, place + self.search),
            None => place,
        };
        let piece = &self.input[(taken - self.first) * CHANNELS..][..length * CHANNELS];
        self.ready.clear();
        self.taken = 0;
        let (rising, falling) = piece.split_at(hop * CHANNELS);
        for (at, value) in rising.iter().enumerate() {
            self.ready.push(self.tail[at] + value * self.window[at / CHANNELS]);
        }
        for (at, value) in falling.iter().enumerate() {
            self.tail[at] = value * self.window[hop + at / CHANNELS];
        }
        // The first half of the first piece is heard before the start: passed over.
        if self.pieces == 0 {
            self.ready.clear();
        }
        self.last = Some(taken);
        self.pieces += 1;
        Ok(())
    }

    /// Where from `from` to `to` the sound is most like it is at `next`, where the piece before
    /// goes on.
    fn best(&self, next: usize, from: usize, to: usize) -> usize {
        let wanted = &self.alike[next - self.first..][..self.hop];
        let likeness = |at: usize, step: usize| {
            let there = &self.alike[at - self.first..][..self.hop];
            let (mut same, mut size) = (0.0_f32, 1e-9_f32);
            for (a, b) in wanted.iter().step_by(step).zip(there.iter().step_by(step)) {
                same += a * b;
                size += b * b;
            }
            same / size.sqrt()
        };
        let most = |places: &mut dyn Iterator<Item = usize>, step: usize| {
            places.map(|at| (at, likeness(at, step))).fold((from, f32::MIN), |best, one| if one.1 > best.1 { one } else { best }).0
        };
        let near = most(&mut (from..=to).step_by(COARSE), COARSE);
        most(&mut (near.saturating_sub(COARSE).max(from)..=(near + COARSE).min(to)), 1)
    }
}

/// How many times as fast a sound is read to be `semitones` higher.
pub fn factor(semitones: f32) -> f64 {
    (f64::from(semitones) / 12.0).exp2()
}
