//! What an edit on a magnetic track leaves behind. Its clips close up or make room, and those
//! after them move; what other tracks have over them stays where it was, and is then over
//! something else. Here that is found out, with the edit that moves it along.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::edit::{Edit, EditError};
use crate::model::{Clip, ClipId, MAX_FRAMES, Timeline, Track};
use crate::ripple::lay;

/// What stayed where it was while the clips under it moved.
#[derive(Clone, Debug, PartialEq)]
pub struct LeftBehind {
    /// How far the last clips moved, in frames: negative is earlier.
    pub frames: i64,
    /// How many clips stayed, and on how many tracks.
    pub clips: usize,
    pub tracks: usize,
    pub markers: usize,
    /// How many of the clips cannot go all the way, one before them being in the way.
    pub short: usize,
    /// Moves them along.
    pub edit: Edit,
}

/// Where frames over a track's clips go as those do.
struct Moves<'a> {
    before: Vec<(i64, &'a Clip)>,
    after: HashMap<ClipId, (i64, &'a Clip)>,
    /// Clips there were not before: parts of one that was cut, perhaps.
    new: Vec<(i64, &'a Clip)>,
    ends: (i64, i64),
}

impl<'a> Moves<'a> {
    fn new(before: &'a Track, after: &'a Track) -> Self {
        Self::among(before, after.clips().collect(), after.duration())
    }

    /// The same where the clips are `after`, on whatever track, and their own ends at `end`.
    fn among(before: &'a Track, after: Vec<(i64, &'a Clip)>, end: i64) -> Self {
        let was: HashSet<ClipId> = before.clips().map(|(_, clip)| clip.id).collect();
        Self {
            before: before.clips().collect(),
            after: after.iter().map(|(start, clip)| (clip.id, (*start, *clip))).collect(),
            new: after.into_iter().filter(|(_, clip)| !was.contains(&clip.id)).collect(),
            ends: (before.duration(), end),
        }
    }

    /// Where what was over the clips at `frame` is over the same picture, or where that was cut.
    fn to(&self, frame: i64) -> i64 {
        let past = frame + self.ends.1 - self.ends.0;
        let index = self.before.partition_point(|(start, clip)| start + clip.duration <= frame);
        let Some((start, clip)) = self.before.get(index).copied() else {
            return past;
        };
        let next = || {
            self.before[index..].iter().find_map(|(start, clip)| Some((*start, self.after.get(&clip.id)?.0)))
        };
        if frame < start {
            // Over a gap: along with what comes after it.
            return next().map_or(past, |(was, now)| (frame + now - was).max(0));
        }
        let offset = frame - start;
        let source = clip.source_at(offset);
        let held = |part: &Clip| (part.source_start..part.source_at(part.duration)).contains(&source);
        match self.after.get(&clip.id) {
            // Another file in its place: as far into it.
            Some((now, same)) if same.media != clip.media => now + offset.min(same.duration),
            Some((now, same)) if (same.source_start, same.speed) == (clip.source_start, clip.speed) && offset < same.duration => {
                now + offset
            }
            Some((now, same)) if held(same) => now + same.offset_of(source),
            own => {
                let part = self.new.iter().find(|(_, part)| part.media == clip.media && held(part));
                match (part, own) {
                    (Some((now, part)), _) => now + part.offset_of(source),
                    // That part of it is gone: where it was cut.
                    (None, Some((now, same))) if source < same.source_start => *now,
                    (None, Some((now, same))) => now + same.duration,
                    (None, None) => next().map_or(self.ends.1, |(_, now)| now),
                }
            }
        }
    }
}

impl Timeline {
    /// The clip another goes along with when it is attached: the one on the main track it starts
    /// over, or where there is none, the nearest below it. None when it starts over nothing, and on a
    /// magnetic track, whose clips keep together instead.
    pub fn host_of(&self, id: ClipId) -> Option<ClipId> {
        let (_, host) = self.host(id)?;
        Some(host)
    }

    /// That clip, and the track it is on.
    fn host(&self, id: ClipId) -> Option<(usize, ClipId)> {
        let (own, _, start) = self.clip(id)?;
        if self.track(own)?.magnetic {
            return None;
        }
        let main = self.main_track().filter(|main| *main != own && self.track(*main).is_some_and(|track| track.magnetic));
        main.into_iter().chain((0..own).rev()).find_map(|index| {
            let (at, clip) = self.track(index)?.clips().find(|(at, clip)| (*at..at + clip.duration).contains(&start))?;
            (at <= start).then_some((index, clip.id))
        })
    }

    /// Moves the attached clips that an edit left where they were along with the clips they were
    /// over in `before`, from the lowest track up, as one can be over another. Where there is no
    /// room they go to the nearest place there is.
    pub(crate) fn follow(&mut self, before: &Timeline) {
        if self.rate() != before.rate() {
            return;
        }
        let count = self.tracks().len();
        for index in 0..count {
            let attached = |track: &&Track| !track.magnetic && track.clips().any(|(_, clip)| clip.attached);
            let Some(track) = self.track(index).filter(attached) else {
                continue;
            };
            let all: Vec<(i64, &Clip)> = self.tracks().flat_map(Track::clips).collect();
            // By the track below, for each that clips of this one are over.
            let mut ways: HashMap<usize, Moves> = HashMap::new();
            let mut going: Vec<(i64, ClipId)> = Vec::new();
            for (start, clip) in track.clips().filter(|(_, clip)| clip.attached) {
                // One the edit itself moved is where it is to be.
                let was = before.clip(clip.id).filter(|(_, _, was)| *was == start);
                let Some((below, host)) = was.and_then(|_| before.host(clip.id)) else {
                    continue;
                };
                let Some(under) = before.track(below) else {
                    continue;
                };
                let ways = ways.entry(below).or_insert_with(|| {
                    // The track as it is now: others may have been put in under it.
                    let ids: HashSet<ClipId> = under.clips().map(|(_, clip)| clip.id).collect();
                    let same = |track: &&Track| track.clips().any(|(_, clip)| ids.contains(&clip.id));
                    Moves::among(under, all.clone(), self.tracks().find(same).map_or(0, Track::duration))
                });
                // Covered by another or made into one: what it was over is still there, in a way.
                if !ways.after.contains_key(&host) && (!under.magnetic || ways.ends.0 == ways.ends.1) {
                    continue;
                }
                let to = ways.to(start).max(0);
                if to != start {
                    going.push((to, clip.id));
                }
            }
            if going.is_empty() {
                continue;
            }
            going.sort_unstable_by_key(|(to, _)| *to);
            let goes: HashSet<ClipId> = going.iter().map(|(_, id)| *id).collect();
            // What stays first; then each of the others where it is to be, or nearest to that.
            let mut made = track.clone();
            let mut placed: Vec<(i64, Clip)> =
                track.clips().filter(|(_, clip)| !goes.contains(&clip.id)).map(|(start, clip)| (start, clip.clone())).collect();
            let mut clips = Vec::new();
            for (to, id) in going {
                lay(&mut made, placed.clone());
                let Some((_, clip, _)) = self.clip(id) else {
                    continue;
                };
                let at = made.free_start(to, clip.duration);
                clips.push((id, at));
                placed.push((at, clip.clone()));
                placed.sort_by_key(|(start, _)| *start);
            }
            // None is over another, so it is not refused.
            let _ = self.move_along(&clips, &[]);
        }
    }

    /// What is left behind on this timeline by the edit that made it out of `before`: clips and
    /// markers that stayed, though the clips of a magnetic track they were over moved. None when
    /// nothing is.
    pub fn left_behind(&self, before: &Timeline) -> Option<LeftBehind> {
        if self.rate() != before.rate() {
            return None;
        }
        // The main track first: it has the picture the others go by.
        let main = before.main_track();
        let mut order: Vec<usize> = (0..before.tracks().len()).collect();
        order.sort_by_key(|index| Some(*index) != main);
        let magnetic = order.into_iter().filter_map(|index| before.track(index)).filter(|track| track.magnetic);
        magnetic.into_iter().find_map(|was| self.left_by(before, was))
    }

    fn left_by(&self, before: &Timeline, was: &Track) -> Option<LeftBehind> {
        let ids: HashSet<ClipId> = was.clips().map(|(_, clip)| clip.id).collect();
        // Tracks may have been added under it: it is the one with its clips.
        let shared = |track: &Track| track.clips().filter(|(_, clip)| ids.contains(&clip.id)).count();
        let index = (0..self.tracks().len()).filter(|index| self.track(*index).is_some_and(|track| shared(track) > 0));
        let index = index.max_by_key(|index| self.track(*index).map_or(0, shared))?;
        let now = self.track(index)?;
        // As long as before, its clips only changed places.
        if now.duration() == was.duration() || !now.magnetic {
            return None;
        }
        let moves = Moves::new(was, now);
        let frames = moves.before.iter().rev().find_map(|(start, clip)| {
            let (now, same) = moves.after.get(&clip.id)?;
            Some(now + same.duration - start - clip.duration)
        })?;
        let places: HashMap<ClipId, i64> = before.tracks().flat_map(Track::clips).map(|(start, clip)| (clip.id, start)).collect();
        let (mut clips, mut left, mut tracks, mut short) = (Vec::new(), 0, 0, 0);
        for track in self.tracks().filter(|track| !track.magnetic) {
            let known = left;
            let mut placed: Vec<(i64, i64, &Clip)> = track
                .clips()
                .map(|(start, clip)| {
                    // One the edit itself moved or made is where it is to be.
                    let stayed = places.get(&clip.id) == Some(&start);
                    (if stayed { moves.to(start) } else { start }, start, clip)
                })
                .collect();
            if placed.iter().all(|(to, start, _)| to == start) {
                continue;
            }
            placed.sort_by_key(|(to, start, _)| (*to, *start));
            let mut free = 0;
            for (to, start, clip) in placed {
                let at = to.max(free);
                free = at + clip.duration;
                // Others only make way for those that go.
                if to != start {
                    left += 1;
                    short += usize::from(at != to);
                }
                if to != start || at != start {
                    clips.push((clip.id, at));
                }
            }
            tracks += usize::from(left > known);
        }
        let old: HashSet<i64> = before.markers().iter().map(|marker| marker.frame).collect();
        let markers: Vec<(i64, i64)> = (self.markers().iter().map(|marker| marker.frame))
            .filter(|frame| old.contains(frame))
            .map(|frame| (frame, moves.to(frame)))
            .filter(|(from, to)| from != to)
            .collect();
        if clips.is_empty() && markers.is_empty() {
            return None;
        }
        let marked = markers.len();
        Some(LeftBehind { frames, clips: left, tracks, markers: marked, short, edit: Edit::MoveAlong { clips, markers } })
    }

    /// See [`Edit::MoveAlong`].
    pub(crate) fn move_along(&mut self, clips: &[(ClipId, i64)], markers: &[(i64, i64)]) -> Result<(), EditError> {
        let to: HashMap<ClipId, i64> = clips.iter().copied().collect();
        for id in to.keys() {
            self.clip(*id).ok_or(EditError::NoSuchClip(*id))?;
        }
        for track in &mut self.tracks {
            if !track.clips().any(|(_, clip)| to.contains_key(&clip.id)) {
                continue;
            }
            let mut placed: Vec<(i64, Clip)> =
                track.clips().map(|(start, clip)| (to.get(&clip.id).copied().unwrap_or(start), clip.clone())).collect();
            placed.sort_by_key(|(start, _)| *start);
            let mut free = 0;
            for (start, clip) in &placed {
                if *start < free || start + clip.duration > MAX_FRAMES {
                    return Err(EditError::OutOfBounds);
                }
                free = start + clip.duration;
            }
            // A crossfade is between clips that touch.
            for index in 0..placed.len() {
                let touches = index > 0 && placed[index - 1].0 + placed[index - 1].1.duration == placed[index].0;
                let clip = &mut placed[index].1;
                clip.transition_in = clip.transition_in.filter(|way| touches || !way.overlap);
            }
            lay(Arc::make_mut(track), placed);
        }
        let moved: HashMap<i64, i64> = markers.iter().copied().collect();
        let mut taken = HashSet::new();
        self.move_markers(|frame| {
            let to = moved.get(&frame).copied().unwrap_or(frame);
            taken.insert(to).then_some(to)
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Edge, Media, NewClip, Placement, Rate, Title, TrackKind};
    use std::path::Path;

    const RATE: Rate = Rate::new(30, 1);

    /// Three clips of 100 frames on the magnetic track, notes of 20 at 50, 150 and 250, music
    /// under all of it, and a marker at 210.
    fn film() -> (Timeline, Vec<ClipId>) {
        let mut timeline = Timeline::new("Film", RATE);
        for (name, kind) in [("Notes", TrackKind::Video), ("Music", TrackKind::Audio)] {
            let index = timeline.tracks().len();
            timeline.apply(&Edit::AddTrack { index, kind, name: name.into() }).unwrap();
        }
        let mut place = |track, at, clip, mode| timeline.apply(&Edit::Place { track, at, clip, mode }).unwrap().unwrap();
        let file = |name: &str, source_start, duration| NewClip {
            name: name.into(),
            media: Arc::new(Media::from_path(Path::new(name), RATE, 1000)),
            source_start,
            duration,
        };
        let ids = (0..3).map(|at| place(0, at * 100, file("a.mp4", 200 * at, 100), Placement::Insert)).collect();
        for at in [50, 150, 250] {
            place(1, at, NewClip::title(Title::new(at.to_string()), 20, RATE), Placement::Overwrite);
        }
        place(2, 0, file("m.wav", 0, 300), Placement::Overwrite);
        timeline.apply(&Edit::SetMarker { frame: 210, name: Some("here".into()) }).unwrap();
        (timeline, ids)
    }

    fn starts(timeline: &Timeline, track: usize) -> Vec<i64> {
        timeline.track(track).unwrap().clips().map(|(start, _)| start).collect()
    }

    /// Makes `edit`, and moves along what it leaves behind: what that was, and where the notes and
    /// the marker are then.
    fn followed(edit: impl Fn(&[ClipId]) -> Edit) -> (Option<(i64, usize, usize, usize)>, Vec<i64>, i64) {
        let (before, ids) = film();
        let mut timeline = before.clone();
        timeline.apply(&edit(&ids)).unwrap();
        let left = timeline.left_behind(&before);
        if let Some(left) = &left {
            timeline.apply(&left.edit).unwrap();
            assert_eq!(starts(&timeline, 2), [0], "what began before stays");
        }
        let told = left.map(|left| (left.frames, left.clips, left.markers, left.short));
        (told, starts(&timeline, 1), timeline.markers()[0].frame)
    }

    fn trim(clip: ClipId, edge: Edge, frames: i64) -> Edit {
        Edit::Trim { clip, edge, frames, ripple: true }
    }

    #[test]
    fn notes_go_along_with_the_pictures_they_were_over() {
        // Shorter at its end: the next ones come sooner.
        assert_eq!(followed(|ids| trim(ids[0], Edge::End, -30)), (Some((-30, 2, 1, 0)), vec![50, 120, 220], 180));
        // At its start: what is over the clip itself too.
        assert_eq!(followed(|ids| trim(ids[0], Edge::Start, 30)), (Some((-30, 3, 1, 0)), vec![20, 120, 220], 180));
        // Longer: they make room.
        assert_eq!(followed(|ids| trim(ids[1], Edge::End, 40)), (Some((40, 1, 1, 0)), vec![50, 150, 290], 250));
        // Twice as fast.
        assert_eq!(followed(|ids| Edit::SetSpeed { clip: ids[1], speed: 2.0 }), (Some((-50, 2, 1, 0)), vec![50, 125, 200], 160));
        // A clip taken out: the note over it goes to the cut.
        assert_eq!(followed(|ids| Edit::Remove { clip: ids[1], ripple: true }), (Some((-100, 2, 1, 0)), vec![50, 100, 150], 110));
        // One put in, in the middle of another.
        let new = |_: &[ClipId]| Edit::Place {
            track: 0,
            at: 120,
            clip: NewClip { name: "b".into(), media: Arc::new(Media::from_path(Path::new("b.mp4"), RATE, 60)), source_start: 0, duration: 60 },
            mode: Placement::Insert,
        };
        assert_eq!(followed(new), (Some((60, 2, 1, 0)), vec![50, 210, 310], 270));
    }

    /// The film with its notes attached, after `edit`: where the notes are, and whether anything is
    /// said to be left.
    fn attached(edit: impl Fn(&[ClipId]) -> Edit) -> (Vec<i64>, bool) {
        let (mut before, ids) = film();
        let notes: Vec<ClipId> = before.track(1).unwrap().clips().map(|(_, clip)| clip.id).collect();
        for clip in &notes {
            before.apply(&Edit::SetAttached { clip: *clip, on: true }).unwrap();
        }
        assert_eq!(notes.iter().map(|id| before.host_of(*id).unwrap()).collect::<Vec<_>>(), ids);
        before.apply(&Edit::SetMarker { frame: 210, name: None }).unwrap();
        let mut timeline = Timeline::from_otio(&before.to_otio()).unwrap();
        assert!(timeline.track(1).unwrap().clips().all(|(_, clip)| clip.attached));
        timeline = before.clone();
        timeline.apply(&edit(&ids)).unwrap();
        (notes.iter().map(|id| timeline.clip(*id).unwrap().2).collect(), timeline.left_behind(&before).is_some())
    }

    #[test]
    fn attached_clips_go_along_by_themselves() {
        let gone = |notes: [i64; 3]| (notes.to_vec(), false);
        assert_eq!(attached(|ids| trim(ids[0], Edge::End, -30)), gone([50, 120, 220]));
        assert_eq!(attached(|ids| trim(ids[0], Edge::Start, 30)), gone([20, 120, 220]));
        assert_eq!(attached(|ids| Edit::SetSpeed { clip: ids[1], speed: 2.0 }), gone([50, 125, 200]));
        // Also where clips change places, which is told of by nothing else.
        let first_last = |ids: &[ClipId]| Edit::Move { clip: ids[0], track: 0, at: 200, mode: Placement::Insert, ripple: true };
        assert_eq!(attached(first_last), gone([250, 50, 150]));
        // Cut in two, each is over the half it was over; taken out, its note is at the cut.
        assert_eq!(attached(|_| Edit::Split { track: 0, at: 140 }), gone([50, 150, 250]));
        assert_eq!(attached(|ids| Edit::Remove { clip: ids[1], ripple: true }), gone([50, 100, 150]));
        // With a gap left, everything stays.
        assert_eq!(attached(|ids| Edit::Remove { clip: ids[1], ripple: false }), gone([50, 150, 250]));
        // Onto the notes' own track, to another time: the note has to go beside it.
        let away = |ids: &[ClipId]| Edit::Move { clip: ids[2], track: 1, at: 400, mode: Placement::Overwrite, ripple: false };
        assert_eq!(attached(away), gone([50, 150, 500]));
        // Time taken out of every track took them along already.
        let all = |_: &[ClipId]| Edit::RemoveTime { ranges: vec![(70, 100)], keep: vec![], fit: crate::Fit::Cut };
        assert_eq!(attached(all), gone([50, 120, 220]));
    }

    #[test]
    fn only_those_left_are_counted_as_left() {
        let (mut before, ids) = film();
        let last = before.track(1).unwrap().clips().nth(2).unwrap().1.id;
        before.apply(&Edit::SetAttached { clip: last, on: true }).unwrap();
        let mut timeline = before.clone();
        timeline.apply(&Edit::Remove { clip: ids[1], ripple: true }).unwrap();
        // The attached one is to be at 150, where the one before it still is: it goes beside it.
        assert_eq!(starts(&timeline, 1), [50, 130, 150]);
        let left = timeline.left_behind(&before).unwrap();
        assert_eq!((left.clips, left.tracks), (1, 1));
        timeline.apply(&left.edit).unwrap();
        assert_eq!(starts(&timeline, 1), [50, 100, 130]);
    }

    #[test]
    fn attached_clips_go_with_what_is_under_them_on_any_track() {
        // A title over a shape, over nothing else; the shape is moved, and the title goes along.
        let mut timeline = Timeline::new("Film", RATE);
        for index in 1..4 {
            timeline.apply(&Edit::AddTrack { index, kind: TrackKind::Video, name: index.to_string() }).unwrap();
        }
        let mut place = |track, at, duration| {
            let clip = NewClip::title(Title::new("x"), duration, RATE);
            timeline.apply(&Edit::Place { track, at, clip, mode: Placement::Overwrite }).unwrap().unwrap()
        };
        let (shape, title, over, still) = (place(1, 100, 100), place(2, 120, 30), place(3, 130, 10), place(2, 320, 40));
        for clip in [title, over] {
            timeline.apply(&Edit::SetAttached { clip, on: true }).unwrap();
        }
        assert_eq!((timeline.host_of(title), timeline.host_of(over), timeline.host_of(shape)), (Some(shape), Some(title), None));
        let to = |at| Edit::Move { clip: shape, track: 1, at, mode: Placement::Overwrite, ripple: false };
        let start = |timeline: &Timeline, id| timeline.clip(id).unwrap().2;
        let mut moved = timeline.clone();
        moved.apply(&to(200)).unwrap();
        assert_eq!([title, over, still].map(|id| start(&moved, id)), [220, 230, 320]);
        // No clip is covered: with one in the way it goes beside that.
        moved.apply(&to(310)).unwrap();
        assert_eq!([title, still].map(|id| start(&moved, id)), [360, 320]);
        // Moved itself, it stays where it is put; detached, it is left.
        let own = Edit::Move { clip: title, track: 2, at: 190, mode: Placement::Overwrite, ripple: false };
        timeline.apply(&own).unwrap();
        assert_eq!((start(&timeline, title), start(&timeline, over)), (190, 200));
        timeline.apply(&Edit::SetAttached { clip: title, on: false }).unwrap();
        timeline.apply(&to(400)).unwrap();
        assert_eq!(start(&timeline, title), 190);
    }

    #[test]
    fn nothing_is_said_where_nothing_is_left() {
        let untouched = (None, vec![50, 150, 250], 210);
        assert_eq!(followed(|ids| trim(ids[2], Edge::End, 10)), untouched);
        assert_eq!(followed(|ids| trim(ids[2], Edge::End, -10)), untouched);
        assert_eq!(followed(|ids| Edit::Trim { clip: ids[0], edge: Edge::End, frames: -30, ripple: false }), untouched);
        assert_eq!(followed(|_| Edit::Split { track: 0, at: 140 }), untouched);
        // Changing places, they are as long as before.
        assert_eq!(followed(|ids| Edit::Move { clip: ids[0], track: 0, at: 200, mode: Placement::Insert, ripple: true }), untouched);
        // Time taken out everywhere took them along already.
        let (told, notes, _) = followed(|_| Edit::RemoveTime { ranges: vec![(70, 100)], keep: vec![], fit: crate::Fit::Cut });
        assert_eq!((told, notes), (None, vec![50, 120, 220]));
    }

    #[test]
    fn notes_with_no_room_go_as_far_as_there_is() {
        let (mut before, ids) = film();
        let long = before.track(1).unwrap().clips().nth(1).unwrap().1.id;
        before.apply(&Edit::Trim { clip: long, edge: Edge::End, frames: 70, ripple: false }).unwrap();
        // From 150 to 240, over the cut, with the next at 250.
        let mut timeline = before.clone();
        timeline.apply(&trim(ids[1], Edge::End, -40)).unwrap();
        let left = timeline.left_behind(&before).unwrap();
        assert_eq!((left.clips, left.short), (1, 1));
        timeline.apply(&left.edit).unwrap();
        assert_eq!(starts(&timeline, 1), [50, 150, 240]);
        // Done by hand since, there is nothing left to do.
        assert_eq!(timeline.left_behind(&before).map(|left| left.clips), None);
        assert!(timeline.apply(&Edit::MoveAlong { clips: vec![(long, 30)], markers: vec![] }).is_err());
    }
}
