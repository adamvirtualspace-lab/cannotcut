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

/// Where frames over a magnetic track's clips go as those do.
struct Moves<'a> {
    before: Vec<(i64, &'a Clip)>,
    after: HashMap<ClipId, (i64, &'a Clip)>,
    /// Clips there were not before: parts of one that was cut, perhaps.
    new: Vec<(i64, &'a Clip)>,
    ends: (i64, i64),
}

impl<'a> Moves<'a> {
    fn new(before: &'a Track, after: &'a Track) -> Self {
        let was: HashSet<ClipId> = before.clips().map(|(_, clip)| clip.id).collect();
        Self {
            before: before.clips().collect(),
            after: after.clips().map(|(start, clip)| (clip.id, (start, clip))).collect(),
            new: after.clips().filter(|(_, clip)| !was.contains(&clip.id)).collect(),
            ends: (before.duration(), after.duration()),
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
        let (mut clips, mut tracks, mut short) = (Vec::new(), 0, 0);
        for track in self.tracks().filter(|track| !track.magnetic) {
            let known = clips.len();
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
                if to != start {
                    short += usize::from(at != to);
                }
                if to != start || at != start {
                    clips.push((clip.id, at));
                }
            }
            tracks += usize::from(clips.len() > known);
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
        let (count, marked) = (clips.len(), markers.len());
        Some(LeftBehind { frames, clips: count, tracks, markers: marked, short, edit: Edit::MoveAlong { clips, markers } })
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
