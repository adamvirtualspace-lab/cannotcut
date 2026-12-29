//! Finding where nobody speaks, and turning music down where somebody does.

use std::path::PathBuf;

use cannotcut_media::CHANNELS;
use cannotcut_timeline::{Clip, ClipId, Dips, Edit, Key, Timeline, VolumeProperty};

use crate::loudness::{Heard, listen};

/// Loudness is looked at in stretches this long, in samples at 48 kHz: a hundredth of a second.
const STEP: usize = 480;
/// Quieter than this is nothing at all, in dB.
const NOTHING: f32 = -90.0;
/// A sound and its noise closer together than this, in dB, cannot be told apart.
const CLOSE: f32 = 12.0;

/// What to take for a pause.
#[derive(Clone, Copy, Debug)]
pub struct Looking {
    /// In dB; None works it out from the sound's own noise.
    pub quieter_than: Option<f32>,
    /// In seconds.
    pub at_least: f64,
    /// How much of a pause is left, half at each end, in seconds.
    pub leave: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pause {
    /// Timeline frames, all of it.
    pub start: i64,
    pub end: i64,
    /// What can go of it once some is left; None when that is nothing.
    pub remove: Option<(i64, i64)>,
    /// Its level in dB.
    pub level: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pauses {
    pub pauses: Vec<Pause>,
    /// The level told apart by, in dB.
    pub quieter_than: f32,
    pub problem: Option<String>,
}

/// A band-pass from 2 to 10 kHz, where a soft f, s, th or h is.
#[derive(Default)]
struct Hiss {
    lows: f32,
    highs: f32,
}

impl Hiss {
    fn pass(&mut self, value: f32) -> f32 {
        // One step each way, at 48 kHz: enough to tell a hiss from a hum.
        self.lows += (value - self.lows) * 0.23;
        let high = value - self.lows;
        self.highs += (high - self.highs) * 0.73;
        self.highs
    }
}

/// The level of each stretch, in dB: of all of it, and of its hiss.
fn levels(sound: &[f32], hiss: &mut Hiss, into: &mut Vec<(f32, f32)>) {
    for stretch in sound.chunks_exact(STEP * CHANNELS) {
        let (mut all, mut high) = (0.0, 0.0);
        for pair in stretch.chunks_exact(CHANNELS) {
            let value = (pair[0] + pair[1]) / 2.0;
            all += value * value;
            high += hiss.pass(value).powi(2);
        }
        let decibels = |energy: f32| 10.0 * (energy / STEP as f32).max(1e-10).log10();
        into.push((decibels(all), decibels(high)));
    }
}

/// The level that tells a sound from the noise under it: some way up from the quietest tenth
/// towards the loudest.
fn border(levels: impl Iterator<Item = f32>) -> f32 {
    let mut heard: Vec<f32> = levels.filter(|level| *level > NOTHING + 10.0).collect();
    if heard.is_empty() {
        return NOTHING;
    }
    heard.sort_by(f32::total_cmp);
    let at = |share: f32| heard[((heard.len() - 1) as f32 * share) as usize];
    let (noise, loud) = (at(0.1), at(0.9));
    if loud - noise < CLOSE {
        // All alike: what is there is no noise to be taken out.
        return loud - 30.0;
    }
    noise + ((loud - noise) * 0.25).clamp(4.0, 12.0)
}

/// The pauses in what is `heard` from frame `from` to `to`. Takes listening to all of it: call
/// it off the UI thread.
pub fn find_pauses(
    timeline: &Timeline,
    folder: Option<PathBuf>,
    heard: Heard,
    from: i64,
    to: i64,
    looking: Looking,
) -> Pauses {
    let mut found = Vec::new();
    let mut hiss = Hiss::default();
    let problem = listen(timeline, folder, heard, from, to, STEP * 8, |sound| levels(sound, &mut hiss, &mut found));
    let all = looking.quieter_than.unwrap_or_else(|| border(found.iter().map(|(all, _)| *all)));
    let high = match looking.quieter_than {
        // A hiss has less in it than the whole.
        Some(level) => level - 6.0,
        None => border(found.iter().map(|(_, high)| *high)),
    };
    let rate = timeline.rate().as_f64();
    let frame = |step: usize| from as f64 + step as f64 * STEP as f64 / 48_000.0 * rate;
    let least = (looking.at_least * 100.0).round().max(1.0) as usize;
    let keep = (looking.leave / 2.0 * rate).max(0.0);
    let mut pauses = Vec::new();
    let mut began = None;
    for step in 0..=found.len() {
        let quiet = found.get(step).is_some_and(|(whole, hiss)| *whole < all && *hiss < high);
        match (began, quiet) {
            (None, true) => began = Some(step),
            (Some(first), false) => {
                began = None;
                if step - first < least {
                    continue;
                }
                let level = found[first..step].iter().map(|(level, _)| level).sum::<f32>() / (step - first) as f32;
                // Whole frames of it only.
                let (start, end) = (frame(first).ceil() as i64, frame(step).floor() as i64);
                let gone = ((frame(first) + keep).ceil() as i64, (frame(step) - keep).floor() as i64);
                if end > start {
                    pauses.push(Pause { start, end, remove: (gone.1 > gone.0).then_some(gone), level });
                }
            }
            _ => {}
        }
    }
    Pauses { pauses, quieter_than: all, problem }
}

/// The edit that turns `music` down wherever somebody speaks on the track `dips` names, by
/// keyframes. Those it made before make way; those put by hand stay. None when there is nobody
/// to hear while it plays.
pub fn dipped(timeline: &Timeline, folder: Option<PathBuf>, music: ClipId, dips: &Dips) -> Option<Edit> {
    let (_, clip, start) = timeline.clip(music)?;
    let end = start + clip.duration;
    let looking = Looking { quieter_than: None, at_least: 0.1, leave: 0.0 };
    let mut pauses = find_pauses(timeline, folder, Heard::Track(dips.voice), start, end, looking).pauses;
    // Before the first word and after the last it comes up however short that is.
    let shortest = dips.pause * timeline.rate().as_f64();
    pauses.retain(|pause| pause.start == start || pause.end == end || (pause.end - pause.start) as f64 >= shortest);
    let mut spoken = Vec::new();
    let mut at = start;
    for pause in pauses {
        if pause.start > at {
            spoken.push((at, pause.start));
        }
        at = pause.end;
    }
    if at < end {
        spoken.push((at, end));
    }
    if spoken.is_empty() {
        return None;
    }
    let change = ((dips.change * timeline.rate().as_f64()).round() as i64).max(1);
    let mut keyframes = clip.volume_keys.clone();
    for made in clip.dips.iter().flat_map(|dips| &dips.made) {
        // One moved or changed since is the user's.
        if keyframes.key_at(VolumeProperty, made.at) == Some(made.value) {
            keyframes.take(VolumeProperty, made.at);
        }
    }
    let mut made: Vec<Key> = Vec::new();
    let mut put = |frame: i64, value: f32| {
        let at = clip.source_at(frame.clamp(start, end) - start);
        if keyframes.key_at(VolumeProperty, at).is_none() {
            made.push(Key { at, value });
            keyframes.put(VolumeProperty, at, value);
        }
    };
    let mut last: Option<i64> = None;
    for (index, (first, until)) in spoken.iter().enumerate() {
        // Down by the time the first word comes. Where there is no time to come up between
        // two, it stays down.
        let up = last.map_or(start - 1, |last| last + change);
        if first - change > up || (last.is_none() && *first > start) {
            put((first - change).max(start), dips.between);
        }
        put(*first, dips.under);
        let next = spoken.get(index + 1).map_or(i64::MAX, |(next, _)| next - change);
        if until + change <= next && *until < end {
            put(*until, dips.under);
            put(until + change, dips.between);
            last = Some(*until);
        }
    }
    let dips = Dips { made, ..dips.clone() };
    let edits = vec![Edit::SetVolumeKeys { clip: music, keyframes }, Edit::SetDips { clip: music, dips: Some(dips) }];
    Some(Edit::Many { label: "Dip under voice", edits })
}

/// The edit that takes away the keyframes [`dipped`] made for `clip`.
pub fn undipped(clip: &Clip) -> Option<Edit> {
    let dips = clip.dips.as_ref()?;
    let mut keyframes = clip.volume_keys.clone();
    for made in &dips.made {
        if keyframes.key_at(VolumeProperty, made.at) == Some(made.value) {
            keyframes.take(VolumeProperty, made.at);
        }
    }
    let edits = vec![Edit::SetVolumeKeys { clip: clip.id, keyframes }, Edit::SetDips { clip: clip.id, dips: None }];
    Some(Edit::Many { label: "Dip under voice", edits })
}
