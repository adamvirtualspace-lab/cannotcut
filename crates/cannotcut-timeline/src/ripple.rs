//! Taking time out of the film, or putting some in, on every track at once.
//!
//! What is over the time that goes: pictures and sounds are cut there, or pictures play a
//! little faster to fit; words and shapes get shorter; music plays on whole, ending sooner. The
//! keyframes of those that are not cut are moved to stay with what is around them.

use std::sync::Arc;

use crate::edit::EditError;
use crate::model::{Clip, ClipId, Item, MAX_FRAMES, SPEEDS, Timeline, Track, TrackKind, new_id};
use crate::transform::{Keyed, Keyframes};

/// How pictures fit into less time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// The part that goes is cut out of them.
    #[default]
    Cut,
    /// They play a little faster, so that nothing jumps; cut only where that would be too fast.
    Speed {
        /// How many frames a picture may be away from the sound it belongs to.
        drift: i64,
    },
}

/// At most this many times as fast as before.
const FASTEST: f64 = 1.3;
/// Pictures are not split into parts shorter than this, in frames.
const SHORTEST: i64 = 12;

/// How frames before are frames after: some taken out, or some put in.
enum Change {
    /// Ranges that go, in order, none touching another.
    Remove(Vec<(i64, i64)>),
    Insert { at: i64, frames: i64 },
}

impl Change {
    /// Where `frame` is afterwards; one that goes, where its range was.
    fn to(&self, frame: i64) -> i64 {
        match self {
            Self::Remove(ranges) => {
                let gone: i64 = ranges.iter().map(|(from, to)| (frame.min(*to) - from).max(0)).sum();
                frame - gone
            }
            Self::Insert { at, frames } => frame + if frame >= *at { *frames } else { 0 },
        }
    }

    /// Where a clip's end at `frame` is afterwards: one that ends where time goes in stays.
    fn end_to(&self, frame: i64) -> i64 {
        match self {
            Self::Insert { at, .. } if frame == *at => frame,
            _ => self.to(frame),
        }
    }

    /// The parts of `start..end` that stay, each with where it starts afterwards.
    fn kept(&self, start: i64, end: i64) -> Vec<(i64, i64)> {
        let mut kept = Vec::new();
        let mut at = start;
        match self {
            Self::Remove(ranges) => {
                for (from, to) in ranges.iter().filter(|(from, to)| *from < end && *to > start) {
                    if *from > at {
                        kept.push((at, *from));
                    }
                    at = at.max(*to);
                }
            }
            Self::Insert { at: cut, .. } => {
                if (start + 1..end).contains(cut) {
                    kept.push((start, *cut));
                    at = *cut;
                }
            }
        }
        if at < end {
            kept.push((at, end));
        }
        kept
    }
}

/// A part of a clip afterwards: which frames of the timeline before it plays, and when.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Part {
    from: (i64, i64),
    to: (i64, i64),
}

/// `start..end` with the `ranges` in it taken out by playing it faster, in parts none of which
/// is off by more than `drift`; those that are too long for that cut.
fn sped(start: i64, end: i64, ranges: &[(i64, i64)], drift: i64) -> Vec<Part> {
    let within: Vec<(i64, i64)> = ranges
        .iter()
        .map(|(from, to)| (*from.max(&start), *to.min(&end)))
        .filter(|(from, to)| from < to)
        .collect();
    let mut cut: Vec<(i64, i64)> = Vec::new();
    loop {
        let whole = Change::Remove(ranges.to_vec());
        let pieces = Change::Remove(cut.clone()).kept(start, end);
        let mut parts = Vec::new();
        let mut too_fast = None;
        for (first, last) in pieces {
            let to = (whole.to(first), whole.to(last));
            parts_of(Part { from: (first, last), to }, &within, drift, &mut parts);
        }
        for part in &parts {
            let (before, after) = (part.from.1 - part.from.0, part.to.1 - part.to.0);
            if before as f64 > after as f64 * FASTEST + 1.0 {
                // The longest there is to cut in it.
                let longest = within
                    .iter()
                    .filter(|range| range.0 < part.from.1 && range.1 > part.from.0 && !cut.contains(range))
                    .max_by_key(|(from, to)| to - from);
                too_fast = longest.copied().or(too_fast);
            }
        }
        match too_fast {
            Some(range) => {
                cut.push(range);
                cut.sort_unstable();
            }
            None => {
                parts.retain(|part| part.to.1 > part.to.0 && part.from.1 > part.from.0);
                return parts;
            }
        }
    }
}

/// Splits `part` until none of what comes of it is off by more than `drift`.
fn parts_of(part: Part, ranges: &[(i64, i64)], drift: i64, into: &mut Vec<Part>) {
    let (first, last) = part.from;
    let inside: Vec<(i64, i64)> = ranges.iter().copied().filter(|(from, to)| *from >= first && *to <= last).collect();
    let length = (part.to.1 - part.to.0).max(1) as f64;
    let speed = (last - first) as f64 / length;
    let own = Change::Remove(inside.clone());
    // It is furthest off right before a range that goes, and right after.
    let off = inside.iter().map(|(from, to)| {
        let there = (own.to(*from) - own.to(first)) as f64;
        let shown = first as f64 + there * speed;
        let furthest = (shown - *from as f64).abs().max((shown - *to as f64).abs());
        (furthest, (*from, *to), part.to.0 + there as i64)
    });
    let worst = off.max_by(|a, b| a.0.total_cmp(&b.0));
    let split = worst.filter(|(furthest, (from, to), at)| {
        // A range longer than that is off by half of it at best.
        *furthest > (drift as f64).max((to - from) as f64 / 2.0 + 1.0)
            && at - part.to.0 >= SHORTEST
            && part.to.1 - at >= SHORTEST
    });
    match split {
        Some((_, (from, to), at)) => {
            let middle = (from + to) / 2;
            // The two halves of the range go with the parts beside them.
            let halves: Vec<(i64, i64)> = inside
                .iter()
                .flat_map(|range| if *range == (from, to) { vec![(from, middle), (middle, to)] } else { vec![*range] })
                .filter(|(from, to)| from < to)
                .collect();
            parts_of(Part { from: (first, middle), to: (part.to.0, at) }, &halves, drift, into);
            parts_of(Part { from: (middle, last), to: (at, part.to.1) }, &halves, drift, into);
        }
        None => into.push(part),
    }
}

/// Has each keyframe where its frame of the timeline goes.
fn moved<P: Keyed>(keyframes: &Keyframes<P>, to: &impl Fn(i64) -> i64) -> Keyframes<P> {
    let mut moved = Keyframes::default();
    for property in P::EVERY {
        for key in keyframes.of(*property) {
            moved.put(*property, to(key.at), key.value);
        }
    }
    moved
}

/// `clip`, at `start`, played on whole: as long as the time it is over is afterwards, its
/// keyframes with what is around them.
fn carried(clip: &Clip, start: i64, change: &Change, rate: crate::Rate) -> Option<(i64, Clip)> {
    let end = start + clip.duration;
    let (first, last) = (change.to(start), change.end_to(end));
    let mut clip = clip.clone();
    let longest = if clip.media.title.is_some() { i64::MAX } else { clip.longest_at(clip.speed, rate).unwrap_or(i64::MAX) };
    let duration = (last - first).min(longest);
    if duration <= 0 {
        return None;
    }
    let was = clip.clone();
    let to = |at: i64| {
        let offset = ((at - was.source_start) as f64 / was.speed).round() as i64;
        let frame = start + offset;
        // Those before and after the clip keep their distance from its edges.
        let after = if frame < start {
            offset
        } else if frame > end {
            last - first + frame - end
        } else {
            change.to(frame) - first
        };
        was.source_at(after)
    };
    clip.volume_keys = moved(&clip.volume_keys, &to);
    clip.keyframes = moved(&clip.keyframes, &to);
    clip.grade_keys = moved(&clip.grade_keys, &to);
    clip.style_keys = moved(&clip.style_keys, &to);
    clip.animation_keys = moved(&clip.animation_keys, &to);
    if let Some(dips) = &mut clip.dips {
        dips.made.iter_mut().for_each(|key| key.at = to(key.at));
    }
    clip.duration = duration;
    for way in [&mut clip.transition_in, &mut clip.transition_out].into_iter().flatten() {
        way.duration = way.duration.min(duration);
    }
    Some((first, clip))
}

/// Puts `clips`, in order and none over another, on `track` in place of what it has.
pub(crate) fn lay(track: &mut Track, clips: Vec<(i64, Clip)>) {
    track.items.clear();
    let mut at = 0;
    for (start, clip) in clips {
        if start > at {
            track.items.push(Item::Gap(start - at));
        }
        at = start.max(at) + clip.duration;
        track.items.push(Item::Clip(clip));
    }
}

impl Timeline {
    /// The tracks that hold music: those said to, and those named for it or with a clip that
    /// was turned down under a voice.
    pub fn music_tracks(&self) -> Vec<usize> {
        let music = |track: &Track| {
            track.music.unwrap_or_else(|| {
                track.name.to_lowercase().contains("music") || track.clips().any(|(_, clip)| clip.dips.is_some())
            })
        };
        self.tracks().enumerate().filter(|(_, track)| music(track)).map(|(index, _)| index).collect()
    }

    pub(crate) fn remove_time(&mut self, ranges: &[(i64, i64)], keep: &[usize], fit: Fit) -> Result<(), EditError> {
        let mut sorted: Vec<(i64, i64)> = ranges.to_vec();
        sorted.sort_unstable();
        let mut tidy: Vec<(i64, i64)> = Vec::new();
        for (from, to) in sorted {
            if from < 0 || to > MAX_FRAMES || from >= to {
                return Err(EditError::OutOfBounds);
            }
            match tidy.last_mut() {
                Some((_, last)) if from <= *last => *last = to.max(*last),
                _ => tidy.push((from, to)),
            }
        }
        if tidy.is_empty() {
            return Err(EditError::OutOfBounds);
        }
        self.change_time(&Change::Remove(tidy), keep, fit);
        Ok(())
    }

    pub(crate) fn insert_time(&mut self, at: i64, frames: i64, keep: &[usize]) -> Result<(), EditError> {
        if at < 0 || frames < 1 || self.duration().max(at) + frames > MAX_FRAMES {
            return Err(EditError::OutOfBounds);
        }
        self.change_time(&Change::Insert { at, frames }, keep, Fit::Cut);
        Ok(())
    }

    fn change_time(&mut self, change: &Change, keep: &[usize], fit: Fit) {
        let (rate, music) = (self.rate, self.music_tracks());
        for index in (0..self.tracks.len()).filter(|index| !keep.contains(index)) {
            let track = Arc::make_mut(&mut self.tracks[index]);
            let clips: Vec<(i64, Clip)> = track.clips().map(|(start, clip)| (start, clip.clone())).collect();
            let mut made: Vec<(i64, Clip)> = Vec::new();
            for (start, clip) in clips {
                let end = start + clip.duration;
                if clip.media.title.is_some() || music.contains(&index) {
                    made.extend(carried(&clip, start, change, rate));
                    continue;
                }
                let parts: Vec<Part> = match (change, fit) {
                    (Change::Remove(ranges), Fit::Speed { drift }) if track.kind == TrackKind::Video => {
                        sped(start, end, ranges, drift)
                    }
                    _ => {
                        let kept = change.kept(start, end).into_iter();
                        kept.map(|(from, to)| Part { from: (from, to), to: (change.to(from), change.to(from) + to - from) }).collect()
                    }
                };
                let count = parts.len();
                for (place, part) in parts.into_iter().enumerate() {
                    let mut piece = clip.clone();
                    let (before, after) = (part.from.1 - part.from.0, part.to.1 - part.to.0);
                    piece.source_start = clip.source_at(part.from.0 - start);
                    piece.duration = after;
                    if before != after {
                        piece.speed = (clip.speed * before as f64 / after as f64).clamp(*SPEEDS.start(), *SPEEDS.end());
                    }
                    if place > 0 {
                        piece.id = new_id(&mut self.next_id);
                        piece.fade_in = 0;
                    }
                    if place + 1 < count {
                        piece.fade_out = 0;
                    }
                    // Its way in goes with its beginning, its way out with its end.
                    let shortened = |way: crate::Transition| crate::Transition { duration: way.duration.min(after), ..way };
                    piece.transition_in = piece.transition_in.filter(|_| part.from.0 == start).map(shortened);
                    piece.transition_out = piece.transition_out.filter(|_| part.from.1 == end).map(shortened);
                    made.push((part.to.0, piece));
                }
            }
            lay(track, made);
        }
        let mut taken: Vec<i64> = Vec::new();
        self.move_markers(|frame| {
            let to = change.to(frame);
            let free = !taken.contains(&to);
            taken.push(to);
            free.then_some(to)
        });
    }

    /// The clips that play faster or slower than they did in `before`, which can be heard in
    /// their pitch if they have sound.
    pub fn sped_since(&self, before: &Timeline) -> Vec<ClipId> {
        let known: Vec<f64> = before.tracks().flat_map(Track::clips).map(|(_, clip)| clip.speed).collect();
        self.tracks()
            .filter(|track| !track.muted && track.enabled)
            .flat_map(Track::clips)
            .filter(|(_, clip)| {
                let was = before.clip(clip.id).map(|(_, clip, _)| clip.speed);
                was.map_or(!known.contains(&clip.speed), |was| was != clip.speed)
            })
            .map(|(_, clip)| clip.id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dips, Edit, FrameRange, Key, Media, NewClip, Placement, Property, Rate, Title, Transition, VolumeProperty};

    const RATE: Rate = Rate::new(25, 1);

    fn file(source_start: i64, duration: i64) -> NewClip {
        let media = Media::from_path(std::path::Path::new("/a.mp4"), RATE, 5000);
        assert_eq!(media.available, Some(FrameRange { start: 0, duration: 5000 }));
        NewClip { name: "a".to_string(), media: Arc::new(media), source_start, duration }
    }

    fn put(timeline: &mut Timeline, track: usize, at: i64, clip: NewClip) -> ClipId {
        while timeline.tracks().len() <= track {
            let kind = if timeline.tracks().len() == 3 { TrackKind::Audio } else { TrackKind::Video };
            let index = timeline.tracks().len();
            timeline.apply(&Edit::AddTrack { index, kind, name: "x".to_string() }).unwrap();
        }
        timeline.apply(&Edit::Place { track, at, clip, mode: Placement::Overwrite }).unwrap().unwrap()
    }

    /// Each clip as start+duration@source, with its speed when it is not 1.
    fn layout(timeline: &Timeline, track: usize) -> String {
        let clips = timeline.track(track).unwrap().clips().map(|(start, clip)| {
            let speed = if clip.speed == 1.0 { String::new() } else { format!("x{:.2}", clip.speed) };
            format!("{start}+{}@{}{speed}", clip.duration, clip.source_start)
        });
        clips.collect::<Vec<_>>().join(" ")
    }

    fn remove(ranges: &[(i64, i64)]) -> Edit {
        Edit::RemoveTime { ranges: ranges.to_vec(), keep: Vec::new(), fit: Fit::Cut }
    }

    #[test]
    fn every_track_closes_up_over_what_is_taken_out() {
        let mut timeline = Timeline::new("test", RATE);
        let first = put(&mut timeline, 0, 0, file(100, 100));
        let second = put(&mut timeline, 0, 100, file(500, 100));
        let words = put(&mut timeline, 1, 60, NewClip::title(Title::new("hi"), 80, RATE));
        put(&mut timeline, 2, 150, file(0, 30));
        put(&mut timeline, 3, 10, file(20, 120));
        timeline.apply(&Edit::SetSpeed { clip: second, speed: 2.0 }).unwrap();
        let mut keyframes = Keyframes::default();
        for at in [0, 10, 30, 79] {
            keyframes.put(Property::X, at, 0.0);
        }
        timeline.apply(&Edit::SetKeyframes { clip: words, keyframes }).unwrap();
        for (frame, name) in [(50, "a"), (85, "b"), (120, "c")] {
            timeline.apply(&Edit::SetMarker { frame, name: Some(name.to_string()) }).unwrap();
        }
        let whole = timeline.clone();
        assert_eq!(layout(&timeline, 0), "0+100@100 100+50@500x2.00");

        timeline.apply(&remove(&[(80, 90), (110, 120)])).unwrap();
        // Given in any order, and in pieces, it is the same.
        let mut again = whole.clone();
        again.apply(&remove(&[(110, 120), (85, 90), (80, 86)])).unwrap();
        assert!(again.same_as(&timeline));
        assert_eq!(layout(&timeline, 0), "0+80@100 80+10@190 90+10@500x2.00 100+30@540x2.00");
        assert_eq!(timeline.clip(first).unwrap().2, 0);
        assert_eq!(layout(&timeline, 1), "60+60@0");
        assert_eq!(timeline.clip(words).unwrap().1.keyframes.times(), [0, 10, 20, 59]);
        assert_eq!(layout(&timeline, 2), "130+30@0");
        assert_eq!(layout(&timeline, 3), "10+70@20 80+20@100 100+10@130");
        assert_eq!(timeline.markers().iter().map(|marker| marker.frame).collect::<Vec<_>>(), [50, 80, 100]);

        // A track kept stays as it is.
        let mut kept = whole.clone();
        kept.apply(&Edit::RemoveTime { ranges: vec![(0, 50)], keep: vec![2], fit: Fit::Cut }).unwrap();
        assert_eq!((layout(&kept, 2), layout(&kept, 1)), ("150+30@0".to_string(), "10+80@0".to_string()));

        // And time put in opens up.
        let mut wider = whole.clone();
        wider.apply(&Edit::InsertTime { at: 100, frames: 25, keep: Vec::new() }).unwrap();
        assert_eq!(layout(&wider, 0), "0+100@100 125+50@500x2.00");
        assert_eq!(layout(&wider, 1), "60+105@0");
        assert_eq!(layout(&wider, 3), "10+90@20 125+30@110");
        assert_eq!(wider.markers()[2].frame, 145);
        assert!(whole.clone().apply(&remove(&[(5, 5)])).is_err());
    }

    #[test]
    fn music_plays_on_and_goes_down_at_the_right_times_still() {
        let mut timeline = Timeline::new("test", RATE);
        put(&mut timeline, 0, 0, file(0, 1000));
        let music = put(&mut timeline, 3, 0, file(50, 1000));
        let mut keyframes = Keyframes::default();
        let made: Vec<Key> = [(50, 1.0), (250, 0.1), (450, 0.1), (650, 1.0)].map(|(at, value)| Key { at, value }).to_vec();
        for key in &made {
            keyframes.put(VolumeProperty, key.at, key.value);
        }
        timeline.apply(&Edit::SetVolumeKeys { clip: music, keyframes }).unwrap();
        timeline.apply(&Edit::SetDips { clip: music, dips: Some(Dips { made, ..Dips::USUAL }) }).unwrap();
        assert_eq!(timeline.music_tracks(), [3]);
        timeline.apply(&remove(&[(300, 350), (500, 600)])).unwrap();
        assert_eq!(layout(&timeline, 3), "0+850@50");
        let clip = timeline.clip(music).unwrap().1;
        assert_eq!(clip.volume_keys.times(), [50, 250, 400, 500]);
        assert_eq!(clip.dips.as_ref().unwrap().made.iter().map(|key| key.at).collect::<Vec<_>>(), [50, 250, 400, 500]);
        // Said not to be, it is cut like the rest.
        timeline.apply(&Edit::SetMusic { track: 3, on: Some(false) }).unwrap();
        timeline.apply(&remove(&[(100, 200)])).unwrap();
        assert_eq!(layout(&timeline, 3), "0+100@50 100+650@250");
    }

    #[test]
    fn pictures_play_faster_rather_than_jump_and_stay_near_their_sound() {
        let mut timeline = Timeline::new("test", RATE);
        let clip = put(&mut timeline, 0, 0, file(0, 1000));
        // Forty pauses of five frames, over all of it.
        let pauses: Vec<(i64, i64)> = (0..40).map(|index| (index * 25 + 10, index * 25 + 15)).collect();
        let speed = |timeline: &Timeline, ranges: &[(i64, i64)], drift| {
            let mut timeline = timeline.clone();
            timeline.apply(&Edit::RemoveTime { ranges: ranges.to_vec(), keep: Vec::new(), fit: Fit::Speed { drift } }).unwrap();
            timeline
        };
        assert_eq!(layout(&speed(&timeline, &pauses, 20), 0), "0+800@0x1.25");
        // All at one end, it would be far off with one speed: parts have their own.
        let lopsided: Vec<(i64, i64)> = (0..20).map(|index| (index * 25 + 10, index * 25 + 15)).collect();
        let made = speed(&timeline, &lopsided, 20);
        assert!(made.track(0).unwrap().clips().count() > 1);
        let whole = Change::Remove(lopsided.clone());
        let mut at = 0;
        for (start, piece) in made.track(0).unwrap().clips() {
            assert_eq!(start, at);
            at += piece.duration;
            assert!(piece.speed <= FASTEST + 0.05, "{}", piece.speed);
            for offset in 0..piece.duration {
                // The frame shown, against those that were there with the sound now heard.
                let shown = piece.source_at(offset);
                let was = (0..1000).filter(|frame| whole.to(*frame) == start + offset);
                let off = was.map(|frame| (frame - shown).abs()).min().unwrap();
                assert!(off <= 21, "{off} off at {}", start + offset);
            }
        }
        assert_eq!(at, 900);
        // One long pause is too much to hurry through: it is cut.
        assert_eq!(layout(&speed(&timeline, &[(100, 900)], 20), 0), "0+100@0 100+100@900");
        assert!(made.sped_since(&timeline).contains(&clip));
    }

    #[test]
    fn a_way_in_stays_with_the_start_of_its_clip() {
        let mut timeline = Timeline::new("test", RATE);
        put(&mut timeline, 0, 0, file(0, 100));
        let second = put(&mut timeline, 0, 100, file(200, 100));
        let transition = Some(Transition { recipe: crate::presets()[0].recipe, duration: 20, overlap: false });
        timeline.apply(&Edit::SetTransition { clip: second, edge: crate::Edge::Start, transition }).unwrap();
        let way = |ranges: &[(i64, i64)]| {
            let mut timeline = timeline.clone();
            timeline.apply(&remove(ranges)).unwrap();
            let (_, clip, _) = timeline.clip(second).unwrap();
            clip.transition_in.map(|way| way.duration)
        };
        assert_eq!(way(&[(50, 60)]), Some(20));
        assert_eq!(way(&[(110, 150)]), Some(10));
        assert_eq!(way(&[(90, 105)]), None);
    }
}
