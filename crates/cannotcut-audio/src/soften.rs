//! Turning down a voice's harsh S sounds and the thump of its P sounds, only in the moments they
//! stick out. What is taken down is a part of the sound (its highs, or its lowest lows) picked
//! out without shifting it in time, so that everywhere else the sound is as it was.
//!
//! What sticks out goes by the voice itself: an S by how loud the voice is around it, a P by how
//! much there usually is down there, as a low voice lives near it too.

use std::collections::VecDeque;
use std::f32::consts::PI;

use cannotcut_media::CHANNELS;
use cannotcut_timeline::Soften;

/// The highs an S is in are above this, in hertz.
const HIGHS: f32 = 5_000.0;
/// The lows a P thumps in are under about this.
const LOWS: f32 = 130.0;
/// Seconds heard before what is wanted, to know how loud the voice is.
const WARM: f32 = 1.0;
/// Seconds looked ahead: a thump is known for one only once it is under way.
const AHEAD: f32 = 0.012;
/// How much of that is for an S, which shows sooner.
const AHEAD_OF_S: f32 = 0.004;
/// Samples read at a time, and how many share a reckoning of how far to turn down.
const STEP: usize = 512;
const SHARED: usize = 8;
/// Quieter than this (as a power) there is no voice to go by.
const SILENCE: f32 = 1e-7;

type Pair = [f32; CHANNELS];

/// How loud something has been, over a while.
struct Level {
    now: f32,
    part: f32,
}

impl Level {
    fn new(seconds: f32, rate: u32) -> Self {
        Self { now: 0.0, part: part(seconds, rate) }
    }

    fn hear(&mut self, power: f32) {
        self.now += (power - self.now) * self.part;
    }
}

/// How much of the way a level goes each sample to be most of the way after `seconds`.
fn part(seconds: f32, rate: u32) -> f32 {
    1.0 - (-1.0 / (seconds * rate as f32).max(1.0)).exp()
}

fn decibels(power: f32) -> f32 {
    10.0 * (power + 1e-12).log10()
}

/// The mean of the last samples, as many as there is room for.
struct Mean {
    last: VecDeque<Pair>,
    sum: [f64; CHANNELS],
}

impl Mean {
    fn new(count: usize) -> Self {
        Self { last: std::iter::repeat_n([0.0; CHANNELS], count).collect(), sum: [0.0; CHANNELS] }
    }

    fn pass(&mut self, value: Pair) -> Pair {
        let gone = self.last.pop_front().unwrap_or_default();
        self.last.push_back(value);
        let count = self.last.len() as f64;
        std::array::from_fn(|channel| {
            self.sum[channel] += f64::from(value[channel]) - f64::from(gone[channel]);
            (self.sum[channel] / count) as f32
        })
    }
}

/// How far a part of the sound is turned down: where it is, and where it is to be.
struct Turned {
    now: f32,
    wanted: f32,
    down: f32,
    back: f32,
}

impl Turned {
    fn new(down: f32, back: f32, rate: u32) -> Self {
        Self { now: 1.0, wanted: 1.0, down: part(down, rate), back: part(back, rate) }
    }

    fn step(&mut self) -> f32 {
        self.now += (self.wanted - self.now) * if self.wanted < self.now { self.down } else { self.back };
        self.now
    }
}

pub struct Softener {
    set: Soften,
    rate: u32,
    /// What picks out the highs: how much of each sample round one, that one in the middle.
    picks: Vec<f32>,
    /// What picks out the lows: a mean of means of means.
    means: [Mean; 3],
    /// How many samples the lows are behind by it.
    behind: usize,
    /// The samples read last: enough for the highs of the next.
    input: Vec<Pair>,
    /// Samples with their highs and lows, waiting for what comes after them to be looked at.
    waiting: VecDeque<(Pair, Pair, Pair)>,
    highs: Level,
    lows: Level,
    body: Level,
    /// The body without what a thump spills into it.
    clear: Level,
    /// What of it is under that, one after another.
    under: [f32; CHANNELS],
    /// How loud the voice is, over a while, and how much of it is in the lows.
    voice: f32,
    usual: f32,
    turned: [Turned; 2],
    /// How far the highs are to be turned down, not yet begun.
    coming: VecDeque<f32>,
    count: usize,
    ready: Vec<f32>,
    taken: usize,
    early: usize,
}

impl Softener {
    /// None for a clip heard as it is.
    pub fn new(set: Soften, rate: u32) -> Option<Self> {
        if set.s <= 0.0 && set.p <= 0.0 && !set.taken {
            return None;
        }
        let samples = |seconds: f32| (seconds * rate as f32) as usize;
        // So that three means of this many samples are down to half at `LOWS`.
        let long = (0.37 * rate as f32 / LOWS) as usize | 1;
        let behind = 3 * (long - 1) / 2;
        let ahead = samples(AHEAD);
        Some(Self {
            set,
            rate,
            picks: picks(rate),
            means: std::array::from_fn(|_| Mean::new(long)),
            behind,
            input: vec![[0.0; CHANNELS]; 2 * behind],
            waiting: std::iter::repeat_n(Default::default(), ahead).collect(),
            highs: Level::new(0.002, rate),
            lows: Level::new(0.006, rate),
            body: Level::new(0.01, rate),
            clear: Level::new(0.01, rate),
            under: [0.0; CHANNELS],
            voice: 0.0,
            usual: 0.0,
            turned: [Turned::new(0.0012, 0.025, rate), Turned::new(0.003, 0.05, rate)],
            coming: std::iter::repeat_n(1.0, (ahead - samples(AHEAD_OF_S)) / SHARED).collect(),
            count: 0,
            ready: Vec::new(),
            taken: 0,
            early: lead(rate) + behind + ahead,
        })
    }

    /// How far before the first sample wanted reading has to start.
    pub fn lead(&self) -> usize {
        lead(self.rate)
    }

    /// Fills `out`, interleaved, with the next samples, reading as many as that takes from
    /// `read`. What comes out first is `lead` samples after what was read first.
    pub fn read<E>(&mut self, out: &mut [f32], mut read: impl FnMut(&mut [f32]) -> Result<(), E>) -> Result<(), E> {
        let mut filled = 0;
        while filled < out.len() {
            if self.taken == self.ready.len() {
                let mut fresh = [0.0; STEP * CHANNELS];
                read(&mut fresh)?;
                self.step(&fresh);
                continue;
            }
            let count = (out.len() - filled).min(self.ready.len() - self.taken);
            out[filled..filled + count].copy_from_slice(&self.ready[self.taken..self.taken + count]);
            filled += count;
            self.taken += count;
        }
        Ok(())
    }

    fn step(&mut self, fresh: &[f32]) {
        self.ready.clear();
        self.taken = 0;
        let before = self.input.len();
        self.input.extend(fresh.chunks_exact(CHANNELS).map(|pair| [pair[0], pair[1]]));
        for at in before..self.input.len() {
            let mut low = self.input[at];
            for mean in &mut self.means {
                low = mean.pass(low);
            }
            // The sample in the middle of what was just picked from.
            let middle = at - self.behind;
            let sound = self.input[middle];
            let half = self.picks.len() / 2;
            let mut high = [0.0; CHANNELS];
            for (pair, pick) in self.input[middle - half..=middle + half].iter().zip(&self.picks) {
                high[0] += pair[0] * pick;
                high[1] += pair[1] * pick;
            }
            self.listen(sound, high, low);
            self.waiting.push_back((sound, high, low));
            let (sound, high, low) = self.waiting.pop_front().unwrap_or_default();
            let (s, p) = (1.0 - self.turned[0].step(), 1.0 - self.turned[1].step());
            if self.early > 0 {
                self.early -= 1;
                continue;
            }
            for channel in 0..CHANNELS {
                let taken = high[channel] * s + low[channel] * p;
                self.ready.push(if self.set.taken { taken } else { sound[channel] - taken });
            }
        }
        self.input.drain(..self.input.len() - 2 * self.behind);
    }

    /// Takes in how loud each part is, and works out how far to turn them down.
    fn listen(&mut self, sound: Pair, high: Pair, low: Pair) {
        let power = |pair: Pair| (pair[0] * pair[0] + pair[1] * pair[1]) / 2.0;
        let body: Pair = std::array::from_fn(|channel| sound[channel] - high[channel] - low[channel]);
        let under = part(1.0 / (2.0 * PI * 400.0), self.rate);
        let clear: Pair = std::array::from_fn(|channel| {
            self.under[channel] += (body[channel] - self.under[channel]) * under;
            body[channel] - self.under[channel]
        });
        self.highs.hear(power(high));
        self.lows.hear(power(low));
        self.body.hear(power(body));
        self.clear.hear(power(clear));
        self.count += 1;
        if self.count % SHARED != 0 {
            return;
        }
        let over = |seconds: f32| part(seconds / SHARED as f32, self.rate);
        let body = self.body.now;
        // Quick to find out how loud the voice is, slow to forget it in its pauses.
        let pace = if body > self.voice {
            0.25
        } else if body > self.voice * 0.01 {
            1.5
        } else {
            8.0
        };
        self.voice += (body - self.voice) * over(pace);
        // A thump hardly counts for what is usual; a low voice or a hum soon does.
        let heard = self.lows.now.min(self.usual.max(self.voice * 0.03) * 4.0);
        if heard > self.voice * 0.001 {
            self.usual += (heard - self.usual) * over(if heard > self.usual { 0.6 } else { 2.0 });
        }
        let (mut s, mut p) = (0.0, 0.0);
        if self.voice > SILENCE {
            let much = self.set.s.clamp(0.0, 1.0);
            let highs = decibels(self.highs.now);
            // Louder than an S should be next to the voice, and not just a bright vowel.
            let sticks_out = highs - decibels(self.voice) + 8.0 + 10.0 * much;
            let alone = highs - decibels(body) + 6.0;
            s = (sticks_out.min(alone).max(0.0) * (0.6 + 0.4 * much)).min(4.0 + 10.0 * much) * (much * 4.0).min(1.0);
            let much = self.set.p.clamp(0.0, 1.0);
            let usual = self.usual.max(self.voice * 0.03).max(self.clear.now * 0.7);
            let over = decibels(self.lows.now) - decibels(usual);
            // Once it is surely a thump it comes most of the way down to what is usual.
            let sticks_out = (over - 9.0 + 5.0 * much).max(0.0) * (0.5 + 2.0 * much);
            p = sticks_out.min(over.max(0.0)).min(6.0 + 18.0 * much) * (much * 4.0).min(1.0);
        }
        let gain = |down: f32| 10.0_f32.powf(-down / 20.0);
        self.coming.push_back(gain(s));
        self.turned[0].wanted = self.coming.pop_front().unwrap_or(1.0);
        self.turned[1].wanted = gain(p);
    }
}

fn lead(rate: u32) -> usize {
    (WARM * rate as f32) as usize
}

/// What picks out the highs: everything, less the mean weighed to leave only what is under them.
fn picks(rate: u32) -> Vec<f32> {
    let half = (rate / 1000).max(8) as i32;
    let turn = 2.0 * PI * (HIGHS / rate as f32).min(0.45);
    let mut picks: Vec<f32> = (-half..=half)
        .map(|at| {
            let window = 0.54 + 0.46 * (PI * at as f32 / half as f32).cos();
            let wave = if at == 0 { turn } else { (turn * at as f32).sin() / at as f32 };
            wave * window
        })
        .collect();
    let sum: f32 = picks.iter().sum();
    picks.iter_mut().for_each(|pick| *pick /= -sum);
    picks[half as usize] += 1.0;
    picks
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn run(set: Soften, sound: &[f32]) -> Vec<f32> {
        let mut softener = Softener::new(set, RATE).unwrap();
        let lead = softener.lead();
        let mut at = 0;
        let mut out = vec![0.0; (sound.len() - lead) * CHANNELS];
        // In pieces of an odd size, as they are asked for.
        for piece in out.chunks_mut(997 * CHANNELS) {
            softener
                .read(piece, |fresh| {
                    for pair in fresh.chunks_exact_mut(CHANNELS) {
                        pair.fill(sound.get(at).copied().unwrap_or(0.0));
                        at += 1;
                    }
                    Ok::<(), ()>(())
                })
                .unwrap();
        }
        out.into_iter().step_by(CHANNELS).collect()
    }

    /// A low voice at 110 Hz with its overtones, loud and quiet by turns as words are.
    fn voice(seconds: f32) -> Vec<f32> {
        (0..(seconds * RATE as f32) as usize)
            .map(|at| {
                let time = at as f32 / RATE as f32;
                let word = 0.55 - 0.45 * (2.0 * PI * 3.0 * time).cos();
                let tones = (1..=30).map(|tone| (2.0 * PI * 110.0 * tone as f32 * time).sin() / tone as f32);
                0.15 * word * tones.sum::<f32>()
            })
            .collect()
    }

    fn add_hiss(sound: &mut [f32], from: f32, seconds: f32, loud: f32) {
        let mut seed = 7_u32;
        let mut last = 0.0;
        for value in sound[(from * RATE as f32) as usize..].iter_mut().take((seconds * RATE as f32) as usize) {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 16) as f32 / 32_768.0 - 1.0;
            *value = (noise - last) * loud;
            last = noise;
        }
    }

    fn add_thump(sound: &mut [f32], from: f32, loud: f32) {
        for (at, value) in sound[(from * RATE as f32) as usize..].iter_mut().take(2_400).enumerate() {
            let along = at as f32 / 2_400.0;
            *value += loud * (PI * along).sin() * (2.0 * PI * 70.0 * at as f32 / RATE as f32).sin();
        }
    }

    /// How loud `sound` is between two moments, in seconds after the lead, in decibels.
    fn loud(sound: &[f32], from: f32, to: f32) -> f32 {
        let part = &sound[(from * RATE as f32) as usize..(to * RATE as f32) as usize];
        decibels(part.iter().map(|value| value * value).sum::<f32>() / part.len() as f32)
    }

    fn set(s: f32, p: f32) -> Soften {
        Soften { s, p, taken: false }
    }

    #[test]
    fn a_harsh_s_is_softened_and_the_voice_is_left() {
        let mut sound = voice(5.0);
        add_hiss(&mut sound, 3.0, 0.12, 0.15);
        let was = &sound[RATE as usize..];
        let mut before = 0.0;
        for much in [0.25, 0.5, 1.0] {
            let out = run(set(much, 0.0), &sound);
            let softer = loud(was, 2.02, 2.1) - loud(&out, 2.02, 2.1);
            assert!(softer > before + 1.0, "{much}: {softer}, after {before}");
            before = softer;
            // Elsewhere it is the very same, in time too.
            let same = |from: usize, to: usize| (from..to).all(|at| (out[at] - was[at]).abs() < 1e-3);
            assert!(same(0, 2 * 48_000 - 600) && same(112_000, out.len()), "{much}");
        }
        assert!(before > 8.0 && before < 15.0, "{before}");
    }

    #[test]
    fn a_thump_is_softened_and_a_low_voice_is_left() {
        let mut sound = voice(5.0);
        add_thump(&mut sound, 3.0, 0.5);
        let was = &sound[RATE as usize..];
        let mut before = 0.0;
        for much in [0.25, 0.5, 1.0] {
            let out = run(set(0.0, much), &sound);
            let softer = loud(was, 2.0, 2.05) - loud(&out, 2.0, 2.05);
            assert!(softer > before + 0.5, "{much}: {softer}, after {before}");
            before = softer;
            // The voice's own lows stay, after the thump as before it.
            for (from, to) in [(0.0, 1.9), (2.5, 3.9)] {
                let lost = loud(was, from, to) - loud(&out, from, to);
                assert!(lost.abs() < 0.2, "{much}: {lost}");
            }
        }
        assert!(before > 6.0, "{before}");
    }

    #[test]
    fn what_is_taken_away_and_what_is_left_make_the_whole() {
        let mut sound = voice(4.0);
        add_hiss(&mut sound, 2.0, 0.1, 0.2);
        add_thump(&mut sound, 2.6, 0.5);
        let left = run(set(0.7, 0.7), &sound);
        let taken = run(Soften { taken: true, ..set(0.7, 0.7) }, &sound);
        assert!(loud(&taken, 1.0, 1.1) > -30.0 && loud(&taken, 1.6, 1.65) > -30.0);
        for (at, was) in sound[RATE as usize..].iter().enumerate() {
            assert!((left[at] + taken[at] - was).abs() < 1e-4, "at {at}");
        }
        assert!(Softener::new(Soften::default(), RATE).is_none());
        // Silence stays silent.
        assert!(run(set(1.0, 1.0), &vec![0.0; 2 * RATE as usize]).iter().all(|value| *value == 0.0));
    }
}
