use std::path::PathBuf;

use cannotcut_media::{AudioReader, CHANNELS};
pub use cannotcut_timeline::frame_to_sample;
use cannotcut_timeline::{ClipId, Sound, Timeline};

use crate::limiter::Limiter;
use crate::soften::Softener;
use crate::stretch::{Stretcher, factor};
use crate::vocals::{LEAD, Splitter};

/// Mixes the sound of every clip on a timeline, from a starting frame onwards, in order. Clips
/// that play other projects are heard through, down to the media files inside them.
pub struct Mixer {
    /// Everything there is to hear, worked out once: the timeline does not change under a mix.
    sounds: Vec<Sound>,
    /// Where the project file is; relative media paths start from here.
    folder: Option<PathBuf>,
    rate: u32,
    /// The timeline sample mixed next.
    position: i64,
    end: i64,
    voices: Vec<Voice>,
    /// Sounds whose media has no sound, or sound that could not be read, by key. They are not
    /// tried again.
    silent: Vec<Vec<ClipId>>,
    scratch: Vec<f32>,
    /// What went wrong reading a clip's sound, most recently.
    pub problem: Option<String>,
}

/// A sound being heard: its media file, read from front to back.
struct Voice {
    /// The key of the sound it plays.
    sound: Vec<ClipId>,
    /// The timeline sample after the clip's last.
    end: i64,
    reader: AudioReader,
    /// Turns down a voice's S and P sounds, as recorded: before anything else is done to it.
    softener: Option<Softener>,
    /// Takes the voice out, or everything else.
    splitter: Option<Splitter>,
    /// Makes it longer or shorter, for it to be read faster or slower: that changes its pitch.
    stretcher: Option<Stretcher>,
    /// Turns down what gets too loud. It is fed ahead of what is heard, up to `fed`.
    limiter: Option<Limiter>,
    fed: i64,
    /// Samples from the limiter not mixed yet.
    limited: Vec<f32>,
    /// For a sound played faster or slower: media samples read but not yet passed, and how
    /// far past the first of them the next one heard falls.
    held: Vec<f32>,
    phase: f64,
}

impl Voice {
    /// The next samples of the media, as they are to be heard, but for the speed.
    fn read(&mut self, out: &mut [f32]) -> Result<(), cannotcut_media::Error> {
        let Self { softener, splitter, stretcher, reader, .. } = self;
        let mut soft = |out: &mut [f32]| match softener {
            Some(softener) => softener.read(out, |fresh| reader.read(fresh)),
            None => reader.read(out),
        };
        let mut split = |out: &mut [f32]| match splitter {
            Some(splitter) => splitter.read(out, &mut soft),
            None => soft(out),
        };
        match stretcher {
            Some(stretcher) => stretcher.read(out, split),
            None => split(out),
        }
    }

    /// The next `count` samples at `speed`, each value (by its place among the interleaved
    /// values) to `put`.
    fn play(
        &mut self,
        speed: f64,
        count: usize,
        scratch: &mut Vec<f32>,
        mut put: impl FnMut(usize, f32),
    ) -> Result<(), cannotcut_media::Error> {
        if speed != 1.0 {
            return resampled(self, speed, count, put);
        }
        scratch.resize(count * CHANNELS, 0.0);
        self.read(scratch)?;
        scratch.iter().enumerate().for_each(|(at, value)| put(at, *value));
        Ok(())
    }
}

impl Mixer {
    /// A mix of `timeline` from frame `from`, at `rate` samples a second.
    pub fn new(timeline: Timeline, from: i64, rate: u32, folder: Option<PathBuf>) -> Self {
        let from = frame_to_sample(from, timeline.rate(), rate);
        Self::from_sample(timeline, from, rate, folder)
    }

    /// A mix of `timeline` from sample `from`, at `rate` samples a second.
    pub fn from_sample(timeline: Timeline, from: i64, rate: u32, folder: Option<PathBuf>) -> Self {
        Self {
            position: from.max(0),
            end: frame_to_sample(timeline.duration(), timeline.rate(), rate),
            sounds: timeline.sounds(rate),
            folder,
            rate,
            voices: Vec::new(),
            silent: Vec::new(),
            scratch: Vec::new(),
            problem: None,
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Leaves out all but what is heard through `clip`.
    pub fn hear_only(&mut self, clip: ClipId) {
        self.sounds.retain(|sound| sound.key.first() == Some(&clip));
    }

    /// The timeline sample mixed next.
    pub fn position(&self) -> i64 {
        self.position
    }

    pub fn finished(&self) -> bool {
        self.position >= self.end
    }

    /// Mixes the next stretch of sound into `out`, interleaved with [`CHANNELS`] values per
    /// sample. Returns how many samples it made: as many as fit, fewer only where the timeline
    /// ends.
    pub fn mix(&mut self, out: &mut [f32]) -> usize {
        let count = ((out.len() / CHANNELS) as i64).min(self.end - self.position).max(0);
        let (from, to) = (self.position, self.position + count);
        let out = &mut out[..count as usize * CHANNELS];
        out.fill(0.0);

        let heard: Vec<usize> = (0..self.sounds.len())
            .filter(|index| {
                let sound = &self.sounds[*index];
                sound.begins < to && sound.ends > from && !self.silent.contains(&sound.key)
            })
            .collect();
        for index in heard {
            let sound = &self.sounds[index];
            let (first, last) = (sound.begins.max(from), sound.ends.min(to));
            let voice = match self.voices.iter().position(|voice| voice.sound == sound.key) {
                Some(voice) => voice,
                None => {
                    // A sound is joined where it is first heard: at its start, or wherever
                    // the mix began if that was part-way into it.
                    let skipped = ((first - sound.begins) as f64 * sound.speed).round() as i64;
                    let splitter = Splitter::new(sound.vocals, self.rate);
                    let stretcher = Stretcher::new(sound.pitch, self.rate);
                    let softener = Softener::new(sound.soften, self.rate);
                    let lead = softener.as_ref().map_or(0, Softener::lead) + if splitter.is_some() { LEAD } else { 0 }
                        + stretcher.as_ref().map_or(0, Stretcher::lead);
                    let media_sample = sound.media_sample + skipped - lead as i64;
                    match self.open(sound, media_sample) {
                        Ok(Some(reader)) => {
                            self.voices.push(Voice {
                                sound: sound.key.clone(),
                                end: sound.ends,
                                reader,
                                softener,
                                splitter,
                                stretcher,
                                limiter: sound.limit.then(|| Limiter::new(self.rate)),
                                fed: first,
                                limited: Vec::new(),
                                held: Vec::new(),
                                phase: 0.0,
                            });
                            self.voices.len() - 1
                        }
                        Ok(None) => {
                            self.silent.push(sound.key.clone());
                            continue;
                        }
                        Err(problem) => {
                            self.problem = Some(format!("{}: {problem}", sound.name));
                            self.silent.push(sound.key.clone());
                            continue;
                        }
                    }
                }
            };
            let offset = (first - from) as usize * CHANNELS;
            // How loud each of these samples is: the same for all unless keyframes change it.
            let (gain, swelling) = (sound.gain, !sound.swells.is_empty());
            let loud = |sample: usize| if swelling { sound.gain_at(first + sample as i64) } else { gain };
            let playing = &mut self.voices[voice];
            let speed = if sound.pitch == 0.0 { sound.speed } else { sound.speed * factor(sound.pitch) };
            let heard = (last - first) as usize;
            let done = if let Some(mut limiter) = playing.limiter.take() {
                // What is after the clip's end is silence to it.
                let until = last + limiter.ahead() as i64;
                let count = (until.min(sound.ends) - playing.fed).max(0) as usize;
                let from_sample = playing.fed;
                let mut fresh = vec![0.0; (until - from_sample).max(0) as usize * CHANNELS];
                let done = playing.play(speed, count, &mut self.scratch, |at, value| {
                    let sample = from_sample + (at / CHANNELS) as i64;
                    fresh[at] = value * if swelling { sound.gain_at(sample) } else { gain };
                });
                limiter.pass(&fresh, |value| playing.limited.push(value));
                playing.fed = until.max(from_sample);
                playing.limiter = Some(limiter);
                let ready = playing.limited.drain(..(heard * CHANNELS).min(playing.limited.len()));
                out[offset..].iter_mut().zip(ready).for_each(|(mixed, value)| *mixed += value);
                done
            } else {
                playing.play(speed, heard, &mut self.scratch, |at, value| {
                    out[offset + at] += value * loud(at / CHANNELS);
                })
            };
            if let Err(problem) = done {
                self.problem = Some(format!("{}: {problem}", sound.name));
                self.silent.push(sound.key.clone());
                self.voices.remove(voice);
            }
        }
        self.voices.retain(|voice| voice.end > to);
        self.position = to;
        count as usize
    }

    /// The sound of a sound's media file, at `media_sample` samples after its first frame.
    fn open(&self, sound: &Sound, media_sample: i64) -> Result<Option<AudioReader>, String> {
        let Some(path) = sound.file(self.folder.as_deref()) else {
            return Ok(None);
        };
        let Some(mut reader) =
            AudioReader::open(&path, self.rate).map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        reader.seek(media_sample).map_err(|error| error.to_string())?;
        Ok(Some(reader))
    }
}

/// Plays `count` samples of a voice's media at `speed`, each value (by its place among the
/// interleaved values) to `put`: between two media samples, the line joining them. The pitch
/// goes up or down with the speed.
fn resampled(
    voice: &mut Voice,
    speed: f64,
    count: usize,
    mut put: impl FnMut(usize, f32),
) -> Result<(), cannotcut_media::Error> {
    // The media samples needed: up to the one after the last heard.
    let needed = (voice.phase + count as f64 * speed).floor() as usize + 2;
    let held = voice.held.len() / CHANNELS;
    if needed > held {
        let start = voice.held.len();
        let mut held = std::mem::take(&mut voice.held);
        held.resize(needed * CHANNELS, 0.0);
        let read = voice.read(&mut held[start..]);
        voice.held = held;
        read?;
    }
    for sample in 0..count {
        let at = voice.phase + sample as f64 * speed;
        let base = at.floor() as usize;
        let fraction = (at - base as f64) as f32;
        for channel in 0..CHANNELS {
            let before = voice.held[base * CHANNELS + channel];
            let after = voice.held[(base + 1) * CHANNELS + channel];
            put(sample * CHANNELS + channel, before + (after - before) * fraction);
        }
    }
    voice.phase += count as f64 * speed;
    let passed = (voice.phase.floor() as usize).min(voice.held.len() / CHANNELS);
    voice.held.drain(..passed * CHANNELS);
    voice.phase -= passed as f64;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cannotcut_timeline::{Edit, Keyframes, Media, NewClip, Placement, Rate, VolumeProperty};
    use std::sync::Arc;

    /// A second of stereo sound at 48 kHz, every sample a quarter of the loudest.
    fn steady_wav(path: &std::path::Path) {
        let samples: Vec<u8> = [8192i16; 2 * 48_000].iter().flat_map(|value| value.to_le_bytes()).collect();
        let mut file = Vec::new();
        file.extend(b"RIFF");
        file.extend((36 + samples.len() as u32).to_le_bytes());
        file.extend(b"WAVEfmt ");
        file.extend(16u32.to_le_bytes());
        file.extend([1u16, 2].iter().flat_map(|value| value.to_le_bytes()));
        file.extend([48_000u32, 192_000].iter().flat_map(|value| value.to_le_bytes()));
        file.extend([4u16, 16].iter().flat_map(|value| value.to_le_bytes()));
        file.extend(b"data");
        file.extend((samples.len() as u32).to_le_bytes());
        file.extend(samples);
        std::fs::write(path, file).unwrap();
    }

    #[test]
    fn a_keyed_volume_is_heard_as_it_changes() {
        let path = std::env::temp_dir().join(format!("cannotcut-swell-{}.wav", std::process::id()));
        steady_wav(&path);
        let rate = Rate::new(25, 1);
        for speed in [1.0, 0.5] {
            let mut timeline = Timeline::new("test", rate);
            let media = Arc::new(Media::from_path(&path, rate, 25));
            let clip = NewClip { name: "a".to_string(), media, source_start: 0, duration: 25 };
            let place = Edit::Place { track: 0, at: 0, clip, mode: Placement::Insert };
            let clip = timeline.apply(&place).unwrap().unwrap();
            timeline.apply(&Edit::SetSpeed { clip, speed }).unwrap();
            // From silent at the start of the media to four times as loud on its frame 20.
            let mut keyframes = Keyframes::default();
            keyframes.put(VolumeProperty, 0, 0.0);
            keyframes.put(VolumeProperty, 20, 4.0);
            timeline.apply(&Edit::SetVolumeKeys { clip, keyframes }).unwrap();
            let mut mixer = Mixer::new(timeline, 0, 48_000, None);
            // In pieces of an odd size, as they are asked for.
            let mut heard = Vec::new();
            let mut piece = [0.0; 2 * 1021];
            while !mixer.finished() {
                let count = mixer.mix(&mut piece);
                heard.extend(piece[..count * 2].chunks_exact(2).map(|pair| pair[0]));
            }
            assert_eq!(mixer.problem, None);
            let whole = (20.0 * 1920.0 / speed) as usize;
            for (at, wanted) in [(whole / 4, 0.25), (whole / 2, 0.5), (whole, 1.0), (whole + 2000, 1.0)] {
                assert!((heard[at] - wanted).abs() < 0.003, "{speed}: {} at {at}, not {wanted}", heard[at]);
            }
        }
        std::fs::remove_file(&path).unwrap();
    }

    /// Two seconds of a tone, `height` hertz.
    fn tone_wav(path: &std::path::Path, height: f32, loud: f32) {
        steady_wav(path);
        let mut file = std::fs::read(path).unwrap()[..44].to_vec();
        let samples = 2 * 48_000;
        file[4..8].copy_from_slice(&(36 + samples * 4u32).to_le_bytes());
        file[40..44].copy_from_slice(&(samples * 4u32).to_le_bytes());
        for at in 0..samples {
            let value = (loud * 32_767.0 * (at as f32 * height * std::f32::consts::TAU / 48_000.0).sin()) as i16;
            file.extend(value.to_le_bytes().repeat(2));
        }
        std::fs::write(path, file).unwrap();
    }

    fn heard(timeline: Timeline, from: i64) -> Vec<f32> {
        let mut mixer = Mixer::new(timeline, from, 48_000, None);
        let mut heard = Vec::new();
        let mut piece = [0.0; 2 * 1021];
        while !mixer.finished() {
            let count = mixer.mix(&mut piece);
            heard.extend(piece[..count * 2].chunks_exact(2).map(|pair| pair[0]));
        }
        assert_eq!(mixer.problem, None);
        heard
    }

    fn placed(path: &std::path::Path, frames: i64) -> (Timeline, ClipId) {
        let rate = Rate::new(25, 1);
        let mut timeline = Timeline::new("test", rate);
        let media = Arc::new(Media::from_path(path, rate, frames));
        let clip = NewClip { name: "a".to_string(), media, source_start: 0, duration: frames };
        let clip = timeline.apply(&Edit::Place { track: 0, at: 0, clip, mode: Placement::Insert }).unwrap().unwrap();
        (timeline, clip)
    }

    /// How many times a second `sound` goes up through nothing.
    fn height(sound: &[f32]) -> f32 {
        let ups = sound.windows(2).filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0).count();
        ups as f32 * 48_000.0 / sound.len() as f32
    }

    #[test]
    fn pitch_changes_apart_from_speed() {
        let path = std::env::temp_dir().join(format!("cannotcut-pitch-{}.wav", std::process::id()));
        tone_wav(&path, 440.0, 0.5);
        let (whole, clip) = placed(&path, 50);
        for (speed, pitch, wanted) in
            [(1.5, 0.0, 660.0), (1.5, -7.019_55, 440.0), (0.5, 12.0, 440.0), (1.0, 12.0, 880.0), (1.0, -5.0, 329.6)]
        {
            let mut timeline = whole.clone();
            timeline.apply(&Edit::SetSpeed { clip, speed }).unwrap();
            timeline.apply(&Edit::SetPitch { clip, pitch }).unwrap();
            for from in [0, 7] {
                let sound = heard(timeline.clone(), from);
                let inside = &sound[..sound.len() - 4000];
                let found = height(inside);
                assert!((found - wanted).abs() < 6.0, "{speed}x, {pitch}: {found} Hz, not {wanted}");
                // As loud all the way as it was: the pieces fit onto each other.
                for part in inside[200..].chunks_exact(2000) {
                    let most = part.iter().fold(0.0_f32, |most, value| most.max(value.abs()));
                    assert!((most - 0.5).abs() < 0.06, "{speed}x, {pitch}: {most}");
                }
            }
        }
        // Through a compound clip, speeds and pitches go together.
        let mut timeline = whole.clone();
        timeline.apply(&Edit::SetSpeed { clip, speed: 2.0 }).unwrap();
        timeline.apply(&Edit::SetPitch { clip, pitch: -5.0 }).unwrap();
        let media = Arc::new(Media::inside(timeline.compound(&[clip], "both").unwrap()));
        let outer = timeline.apply(&Edit::Compound { clips: vec![clip], media }).unwrap().unwrap();
        timeline.apply(&Edit::SetSpeed { clip: outer, speed: 0.75 }).unwrap();
        timeline.apply(&Edit::SetPitch { clip: outer, pitch: -2.019_55 }).unwrap();
        let sound = heard(timeline, 0);
        assert!((height(&sound[..sound.len() - 4000]) - 440.0).abs() < 6.0);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn pauses_are_found_and_music_goes_down_between_them() {
        let path = std::env::temp_dir().join(format!("cannotcut-pauses-{}.wav", std::process::id()));
        tone_wav(&path, 440.0, 0.4);
        // Speaks for a second twice, with a second and 0.2 s of nothing after each.
        let rate = Rate::new(25, 1);
        let (mut timeline, music) = placed(&path, 50);
        timeline.apply(&Edit::Remove { clip: music, ripple: true }).unwrap();
        for index in 0..2 {
            timeline.apply(&Edit::AddTrack { index, kind: cannotcut_timeline::TrackKind::Audio, name: String::new() }).unwrap();
        }
        let part = |start, duration| NewClip {
            name: "a".to_string(),
            media: Arc::new(Media::from_path(&path, rate, 50)),
            source_start: start,
            duration,
        };
        let put = |timeline: &mut Timeline, track, at, clip| {
            timeline.apply(&Edit::Place { track, at, clip, mode: Placement::Overwrite }).unwrap().unwrap()
        };
        put(&mut timeline, 0, 10, part(0, 10));
        put(&mut timeline, 0, 25, part(0, 5));
        let music = put(&mut timeline, 1, 0, part(0, 50));
        let looking = crate::Looking { quieter_than: None, at_least: 0.15, leave: 0.16 };
        let found = crate::find_pauses(&timeline, None, crate::Heard::Track(0), 0, 50, looking).pauses;
        let spans: Vec<_> = found.iter().map(|pause| (pause.start, pause.end, pause.remove)).collect();
        // A sound that is cut off rings for a moment.
        assert_eq!(spans, [(0, 10, Some((2, 8))), (21, 25, None), (31, 50, Some((33, 48)))], "{found:?}");

        let mut dips = cannotcut_timeline::Dips { voice: 0, pause: 0.5, change: 0.12, ..cannotcut_timeline::Dips::USUAL };
        let keys = |timeline: &Timeline| -> Vec<(i64, f32)> {
            let clip = timeline.clip(music).unwrap().1;
            clip.volume_keys.of(VolumeProperty).iter().map(|key| (key.at, key.value)).collect()
        };
        timeline.apply(&crate::dipped(&timeline, None, music, &dips).unwrap()).unwrap();
        // The short pause between is no time to come up in.
        assert_eq!(keys(&timeline), [(7, 0.3), (10, 0.08), (31, 0.08), (34, 0.3)]);
        // One put by hand stays when it is done again, which leaves none of its own twice.
        let mut keyframes = timeline.clip(music).unwrap().1.volume_keys.clone();
        keyframes.put(VolumeProperty, 40, 1.0);
        timeline.apply(&Edit::SetVolumeKeys { clip: music, keyframes }).unwrap();
        dips.pause = 0.15;
        let back = Timeline::from_otio(&timeline.to_otio()).unwrap();
        let there = |timeline: &Timeline| timeline.tracks().nth(1).unwrap().clips().next().unwrap().1.dips.clone();
        assert_eq!(there(&back), there(&timeline));
        dips.change = 0.04;
        timeline.apply(&crate::dipped(&timeline, None, music, &dips).unwrap()).unwrap();
        assert_eq!(
            keys(&timeline),
            [(9, 0.3), (10, 0.08), (21, 0.08), (22, 0.3), (24, 0.3), (25, 0.08), (31, 0.08), (32, 0.3), (40, 1.0)]
        );
        let edit = crate::undipped(timeline.clip(music).unwrap().1).unwrap();
        timeline.apply(&edit).unwrap();
        assert_eq!(keys(&timeline), [(40, 1.0)]);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_clip_fades_at_its_edges_and_is_raised_without_going_over() {
        let path = std::env::temp_dir().join(format!("cannotcut-fades-{}.wav", std::process::id()));
        tone_wav(&path, 440.0, 0.05);
        let (mut timeline, clip) = placed(&path, 50);
        let most = |sound: &[f32], at: usize| sound[at..at + 480].iter().fold(0.0_f32, |most, value| most.max(value.abs()));
        timeline.apply(&Edit::SetFades { clip, fade_in: 10, fade_out: 5 }).unwrap();
        let sound = heard(timeline.clone(), 0);
        assert!(most(&sound, 0) < 0.005 && (most(&sound, 9_600) - 0.035).abs() < 0.003 && most(&sound, 95_500) < 0.005);
        assert!((most(&sound, 48_000) - 0.05).abs() < 0.001);
        timeline.apply(&Edit::SetFades { clip, fade_in: 0, fade_out: 0 }).unwrap();

        // Thirty times as loud would be 1.5.
        timeline.apply(&Edit::SetVolume { clip, volume: 30.0 }).unwrap();
        timeline.apply(&Edit::SetLimit { clip, on: true }).unwrap();
        for from in [0, 13] {
            let sound = heard(timeline.clone(), from);
            assert_eq!(sound.len(), (50 - from as usize) * 1920);
            assert!((most(&sound, 0) - 0.891).abs() < 0.01 && (most(&sound, sound.len() - 480) - 0.891).abs() < 0.01);
        }

        // And made as loud as asked, both ways.
        for target in [-30.0, -12.0] {
            let edit = crate::matched(&timeline, None, clip, target).unwrap();
            let mut made = timeline.clone();
            made.apply(&edit).unwrap();
            let found = crate::clip_loudness(&made, None, clip).unwrap();
            assert!((found.lufs.unwrap() - target).abs() < 0.3, "{found:?}, not {target}");
            assert!(!made.clip(clip).unwrap().1.limit);
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn frames_start_on_the_sample_they_are_heard_on() {
        assert_eq!(frame_to_sample(30, Rate::new(30, 1), 48_000), 48_000);
        assert_eq!(frame_to_sample(1, Rate::new(30000, 1001), 48_000), 1601);
        assert_eq!(frame_to_sample(30000, Rate::new(30000, 1001), 44_100), 1001 * 44_100);
        assert_eq!(frame_to_sample(-1, Rate::new(25, 1), 48_000), -1920);
    }
}
