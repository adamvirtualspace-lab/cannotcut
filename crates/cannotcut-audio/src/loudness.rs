//! How loud a stretch of sound is to the ear, in LUFS (ITU-R BS.1770), and its highest peak.

use std::path::PathBuf;

use cannotcut_media::CHANNELS;
use cannotcut_timeline::{Clip, ClipId, Edit, MOST_VOLUME, Timeline, VolumeProperty};

use crate::Mixer;
use crate::limiter::CEILING;

/// Samples a second it is measured at.
const RATE: u32 = 48_000;
/// Loudness is taken over blocks of 0.4 s, a new one every 0.1 s.
const STEP: usize = RATE as usize / 10;
const STEPS_IN_BLOCK: usize = 4;
/// Blocks under this are silence.
const SILENCE: f64 = -70.0;
/// So are those this much under the loudness of the rest.
const UNDER: f64 = -10.0;

/// One of the two filters that make it as the ear hears it.
#[derive(Clone, Copy, Default)]
struct Filter {
    b: [f64; 3],
    a: [f64; 2],
    held: [f64; 2],
}

impl Filter {
    fn new(b: [f64; 3], a: [f64; 2]) -> Self {
        Self { b, a, held: [0.0; 2] }
    }

    fn pass(&mut self, value: f64) -> f64 {
        let out = self.b[0] * value + self.held[0];
        self.held[0] = self.b[1] * value - self.a[0] * out + self.held[1];
        self.held[1] = self.b[2] * value - self.a[1] * out;
        out
    }
}

/// Adds sound up as it comes, at 48 kHz, stereo.
pub struct Meter {
    filters: [[Filter; 2]; CHANNELS],
    /// The energy of each step of 0.1 s so far.
    steps: Vec<f64>,
    sum: f64,
    counted: usize,
    peak: f32,
    /// Samples over the most there is, and the first of each run of them.
    over: u64,
    over_at: Vec<u64>,
    last_over: Option<u64>,
    samples: u64,
}

impl Default for Meter {
    fn default() -> Self {
        // The standard's numbers for 48 kHz: the head's rise in the highs, then the lows cut.
        let head = Filter::new(
            [1.535_124_859_586_97, -2.691_696_189_406_38, 1.198_392_810_852_85],
            [-1.690_659_293_182_41, 0.732_480_774_215_85],
        );
        let lows = Filter::new([1.0, -2.0, 1.0], [-1.990_047_454_833_98, 0.990_072_250_366_21]);
        Self {
            filters: [[head, lows]; CHANNELS],
            steps: Vec::new(),
            sum: 0.0,
            counted: 0,
            peak: 0.0,
            over: 0,
            over_at: Vec::new(),
            last_over: None,
            samples: 0,
        }
    }
}

fn lufs(energy: f64) -> f64 {
    -0.691 + 10.0 * energy.max(1e-12).log10()
}

impl Meter {
    pub fn hear(&mut self, samples: &[f32]) {
        for pair in samples.chunks_exact(CHANNELS) {
            let mut highest = 0.0_f32;
            for (value, [head, lows]) in pair.iter().zip(&mut self.filters) {
                highest = highest.max(value.abs());
                self.sum += lows.pass(head.pass(f64::from(*value))).powi(2);
            }
            self.peak = self.peak.max(highest);
            if highest > 1.0 {
                self.over += 1;
                // Those less than a tenth of a second apart are one place.
                if self.last_over.is_none_or(|last| self.samples - last > STEP as u64) && self.over_at.len() < 100 {
                    self.over_at.push(self.samples);
                }
                self.last_over = Some(self.samples);
            }
            self.samples += 1;
            self.counted += 1;
            if self.counted == STEP {
                self.steps.push(self.sum / STEP as f64);
                (self.sum, self.counted) = (0.0, 0);
            }
        }
    }

    /// The loudness of all heard, without its silences; None when it is all silence.
    pub fn loudness(&self) -> Option<f64> {
        loudness_of(&self.steps, (self.counted > 0).then(|| self.sum / self.counted as f64))
    }
}

/// See [`Meter::loudness`]; `rest` is a last step not whole yet, which only counts where there
/// is not a block without it.
fn loudness_of(steps: &[f64], rest: Option<f64>) -> Option<f64> {
    let mean = |energies: &[f64]| energies.iter().sum::<f64>() / energies.len() as f64;
    let mut blocks: Vec<f64> = steps.windows(STEPS_IN_BLOCK).map(mean).collect();
    if blocks.is_empty() {
        let short: Vec<f64> = steps.iter().copied().chain(rest).collect();
        if short.is_empty() {
            return None;
        }
        blocks.push(mean(&short));
    }
    blocks.retain(|energy| lufs(*energy) > SILENCE);
    if blocks.is_empty() {
        return None;
    }
    let least = lufs(mean(&blocks)) + UNDER;
    blocks.retain(|energy| lufs(*energy) > least);
    Some(lufs(mean(&blocks)))
}

/// Which sounds are measured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heard {
    All,
    Track(usize),
    Clip(ClipId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Measured {
    /// None for silence.
    pub lufs: Option<f64>,
    /// The highest peak, in dB: 0 is the most there is, over it breaks up.
    pub peak: Option<f64>,
    /// How many samples are over 0 dB, and the timeline frames where that starts.
    pub over: u64,
    pub over_at: Vec<i64>,
    /// The loudness of each stretch, when asked for: the frame it starts at, and None for
    /// silence.
    pub every: Vec<(i64, Option<f64>)>,
    /// What could not be read.
    pub problem: Option<String>,
}

fn decibels(value: f32) -> Option<f64> {
    (value > 1e-6).then(|| 20.0 * f64::from(value).log10())
}

/// `timeline` with only what is `heard`, which is heard even if muted.
fn only(mut timeline: Timeline, heard: Heard) -> Timeline {
    let wanted = match heard {
        Heard::All => return timeline,
        Heard::Track(track) => Some(track),
        Heard::Clip(clip) => timeline.clip(clip).map(|(track, ..)| track),
    };
    let tracks = timeline.tracks().len();
    for track in 0..tracks {
        let _ = timeline.apply(&Edit::SetMuted { track, muted: Some(track) != wanted });
    }
    timeline
}

/// Gives the sound of the frames from `from` to `to` to `hear`, some samples (at 48 kHz, up to
/// `piece` of them) at a time, without a sound card. Gives what could not be read.
pub(crate) fn listen(
    timeline: &Timeline,
    folder: Option<PathBuf>,
    heard: Heard,
    from: i64,
    to: i64,
    piece: usize,
    mut hear: impl FnMut(&[f32]),
) -> Option<String> {
    let sample = |frame: i64| crate::frame_to_sample(frame, timeline.rate(), RATE);
    let mut left = (sample(to) - sample(from)).max(0) as usize;
    let mut mixer = Mixer::new(only(timeline.clone(), heard), from, RATE, folder);
    if let Heard::Clip(clip) = heard {
        mixer.hear_only(clip);
    }
    let mut sound = vec![0.0; piece * CHANNELS];
    while left > 0 && !mixer.finished() {
        let count = mixer.mix(&mut sound[..left.min(piece) * CHANNELS]);
        hear(&sound[..count * CHANNELS]);
        left -= count.min(left);
    }
    mixer.problem
}

/// Listens to the frames from `from` to `to` of `timeline`, without a sound card. Takes about a
/// second for some minutes of film: call it off the UI thread.
pub fn measure(
    timeline: &Timeline,
    folder: Option<PathBuf>,
    heard: Heard,
    from: i64,
    to: i64,
    every: Option<f64>,
) -> Measured {
    let rate = timeline.rate();
    let frame = |sample: u64| from + (sample as f64 * rate.as_f64() / f64::from(RATE)) as i64;
    let mut meter = Meter::default();
    let problem = listen(timeline, folder, heard, from, to, 4096, |sound| meter.hear(sound));
    let every = every.map_or_else(Vec::new, |seconds| {
        let steps = ((seconds * 10.0).round() as usize).max(1);
        let chunks = meter.steps.chunks(steps).enumerate();
        chunks.map(|(index, steps_there)| (frame((index * steps * STEP) as u64), loudness_of(steps_there, None))).collect()
    });
    Measured {
        lufs: meter.loudness(),
        peak: decibels(meter.peak),
        over: meter.over,
        over_at: meter.over_at.iter().map(|at| frame(*at)).collect(),
        every,
        problem,
    }
}

/// The span of a clip on the timeline.
fn span(timeline: &Timeline, id: ClipId) -> Option<(&Clip, i64, i64)> {
    let (_, clip, start) = timeline.clip(id)?;
    Some((clip, start, start + clip.duration))
}

/// How loud a clip is as it is heard.
pub fn clip_loudness(timeline: &Timeline, folder: Option<PathBuf>, id: ClipId) -> Option<Measured> {
    let (_, from, to) = span(timeline, id)?;
    Some(measure(timeline, folder, Heard::Clip(id), from, to, None))
}

/// The usual loudness of the clips on `track` other than `except`: the middle one's.
pub fn usual_loudness(timeline: &Timeline, folder: Option<PathBuf>, track: usize, except: &[ClipId]) -> Option<f64> {
    let mut found: Vec<f64> = timeline
        .track(track)?
        .clips()
        .filter(|(_, clip)| clip.enabled && !except.contains(&clip.id))
        .filter_map(|(_, clip)| clip_loudness(timeline, folder.clone(), clip.id)?.lufs)
        .collect();
    found.sort_by(f64::total_cmp);
    found.get(found.len() / 2).copied()
}

/// The edit that makes a clip as loud as `target` LUFS, by its volume or, where that has
/// keyframes, by all of them alike; its peaks are kept down when that brings them over the most
/// there is. None when it is silent.
pub fn matched(timeline: &Timeline, folder: Option<PathBuf>, id: ClipId, target: f64) -> Option<Edit> {
    let mut timeline = timeline.clone();
    let mut edits = Vec::new();
    timeline.apply(&Edit::SetLimit { clip: id, on: false }).ok()?;
    let mut limited = false;
    // Keeping peaks down takes some loudness, which is made up for.
    for _ in 0..3 {
        let now = clip_loudness(&timeline, folder.clone(), id)?;
        let factor = 10.0_f64.powf((target - now.lufs?) / 20.0) as f32;
        let clip = timeline.clip(id)?.1;
        let volume = if clip.volume_keys.is_empty() {
            Edit::SetVolume { clip: id, volume: (clip.volume * factor).min(MOST_VOLUME) }
        } else {
            let mut keyframes = clip.volume_keys.clone();
            for key in clip.volume_keys.of(VolumeProperty) {
                keyframes.put(VolumeProperty, key.at, (key.value * factor).min(MOST_VOLUME));
            }
            Edit::SetVolumeKeys { clip: id, keyframes }
        };
        let peak = 10.0_f64.powf(now.peak.unwrap_or(-120.0) / 20.0) as f32;
        let over = limited || peak * factor > CEILING;
        edits = vec![volume, Edit::SetLimit { clip: id, on: over }];
        for edit in &edits {
            timeline.apply(edit).ok()?;
        }
        limited = over;
        if !over || (factor - 1.0).abs() < 0.02 {
            break;
        }
    }
    Some(Edit::Many { label: "Match loudness", edits })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(loud: f32, seconds: f32) -> Vec<f32> {
        (0..(seconds * RATE as f32) as usize)
            .flat_map(|at| [loud * (at as f32 * 997.0 * std::f32::consts::TAU / RATE as f32).sin(); 2])
            .collect()
    }

    #[test]
    fn a_tone_is_as_loud_as_the_standard_says() {
        // A 997 Hz sine at full scale in one channel is -3.01 LUFS; in both, 0.
        let mut meter = Meter::default();
        meter.hear(&tone(0.1, 3.0));
        assert!((meter.loudness().unwrap() + 20.0).abs() < 0.1, "{:?}", meter.loudness());
        // Silence between takes nothing from it.
        meter.hear(&vec![0.0; RATE as usize * 2 * 5]);
        meter.hear(&tone(0.1, 3.0));
        assert!((meter.loudness().unwrap() + 20.0).abs() < 0.4, "{:?}", meter.loudness());
        assert_eq!((meter.over, Meter::default().loudness()), (0, None));
        let mut short = Meter::default();
        short.hear(&tone(1.5, 0.05));
        assert!(short.loudness().is_some());
        assert_eq!(short.over_at, [short.over_at[0]]);
    }
}
