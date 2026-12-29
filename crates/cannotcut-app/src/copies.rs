//! Copying clips and pasting them back: Ctrl+C, Ctrl+X and Ctrl+V on the timeline.
//!
//! A copy keeps all a clip has (its words, look, speed, keyframes). Pasting puts the copies in
//! at the playhead as they lay against each other, on the tracks they came from; where a copy
//! would cover a clip there, it goes on the next track up with room, or a new one at the top.
//! Nothing already on the timeline is cut away, except on a magnetic track, where a copy goes in
//! at the cut nearest to where it was wanted and what follows moves along.

use std::collections::HashMap;

use cannotcut_timeline::{Clip, ClipId, Edit, Placement, Timeline, Track, TrackKind};

/// A clip kept to paste.
#[derive(Clone, Debug)]
pub struct Copied {
    /// The track it was on, and what kind that was.
    track: usize,
    kind: TrackKind,
    /// How much later it started than the first of the clips copied with it.
    offset: i64,
    clip: Clip,
}

impl Copied {
    pub fn clip(&self) -> &Clip {
        &self.clip
    }
}

/// Copies of `selected`, the earliest first; empty when none of them is on `timeline`.
pub fn copy(timeline: &Timeline, selected: &[ClipId]) -> Vec<Copied> {
    let mut found: Vec<(usize, TrackKind, i64, Clip)> = selected
        .iter()
        .filter_map(|id| {
            let (track, clip, start) = timeline.clip(*id)?;
            let kind = timeline.track(track)?.kind;
            Some((track, kind, start, clip.clone()))
        })
        .collect();
    found.sort_by_key(|(track, _, start, _)| (*start, *track));
    let first = found.first().map_or(0, |(_, _, start, _)| *start);
    found
        .into_iter()
        .map(|(track, kind, start, clip)| Copied {
            track,
            kind,
            offset: start - first,
            clip,
        })
        .collect()
}

/// Whether `track` has no clip anywhere in the `duration` frames from `start`.
fn free(track: &Track, start: i64, duration: i64) -> bool {
    track
        .clips()
        .all(|(at, clip)| at + clip.duration <= start || at >= start + duration)
}

/// The edit that pastes `copied` with the first of them at frame `at`, and the clips it makes,
/// in the order they were copied. None when there is nothing to paste or it cannot go in.
pub fn paste(timeline: &Timeline, copied: &[Copied], at: i64) -> Option<(Edit, Vec<ClipId>)> {
    let mut scratch = timeline.clone();
    let mut edits = Vec::new();
    let mut made = Vec::new();
    // Where the copies from each track went, so those that follow go with them.
    let mut went: HashMap<usize, usize> = HashMap::new();
    // On a magnetic track, where the next copy goes in: right after the last one.
    let mut next_in: HashMap<usize, i64> = HashMap::new();
    for copy in copied {
        let duration = copy.clip.duration;
        let start = at.max(0) + copy.offset;
        let wanted = went.get(&copy.track).copied().unwrap_or(copy.track);
        let tracks = scratch.tracks().len();
        let found = (wanted..tracks).find(|index| {
            let track = scratch.track(*index).expect("in range");
            track.kind == copy.kind
                && if track.magnetic {
                    *index == wanted
                } else {
                    free(track, start, duration)
                }
        });
        let track = match found {
            Some(track) => track,
            None => {
                let name = match copy.kind {
                    TrackKind::Video => format!("Video {}", tracks + 1),
                    TrackKind::Audio => format!("Audio {}", tracks + 1),
                };
                let add = Edit::AddTrack {
                    index: tracks,
                    kind: copy.kind,
                    name,
                };
                scratch.apply(&add).ok()?;
                edits.push(add);
                tracks
            }
        };
        went.insert(copy.track, track);
        let lane = scratch.track(track).expect("just found");
        let magnetic = lane.magnetic;
        let (place_at, mode) = if magnetic {
            // A magnetic track has no gaps: the copy goes in between two clips.
            let border = next_in.get(&track).copied().unwrap_or_else(|| {
                lane.borders()
                    .min_by_key(|border| (border - start).abs())
                    .unwrap_or(0)
            });
            (border, Placement::Insert)
        } else {
            (start, Placement::Overwrite)
        };
        let edit = Edit::PlaceCopy {
            track,
            at: place_at,
            clip: Box::new(copy.clip.clone()),
            mode,
        };
        let id = scratch.apply(&edit).ok()??;
        if magnetic {
            next_in.insert(track, place_at + duration);
        }
        edits.push(edit);
        made.push(id);
    }
    if made.is_empty() {
        return None;
    }
    Some((
        Edit::Many {
            label: "Paste",
            edits,
        },
        made,
    ))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use cannotcut_timeline::{Item, Media, NewClip, Rate};

    use super::*;

    const RATE: Rate = Rate::new(30, 1);

    fn new_clip(name: &str, duration: i64) -> NewClip {
        NewClip {
            name: name.to_string(),
            media: Arc::new(Media::from_path(Path::new("/clips/a.mp4"), RATE, 10_000)),
            source_start: 0,
            duration,
        }
    }

    fn put(timeline: &mut Timeline, track: usize, at: i64, name: &str, duration: i64) -> ClipId {
        let edit = Edit::Place {
            track,
            at,
            clip: new_clip(name, duration),
            mode: Placement::Overwrite,
        };
        timeline.apply(&edit).unwrap().unwrap()
    }

    /// Two tracks: a magnetic one of video below, a free one above for words.
    fn film() -> (Timeline, ClipId, ClipId) {
        // A new project has its magnetic main track.
        let mut timeline = Timeline::new("film", RATE);
        let add = Edit::AddTrack {
            index: 1,
            kind: TrackKind::Video,
            name: "Video 2".to_string(),
        };
        timeline.apply(&add).unwrap();
        let shot = put(&mut timeline, 0, 0, "shot", 300);
        put(&mut timeline, 0, 300, "shot 2", 300);
        let words = put(&mut timeline, 1, 100, "words", 50);
        put(&mut timeline, 1, 240, "later words", 50);
        assert!(timeline.track(0).unwrap().magnetic);
        (timeline, shot, words)
    }

    /// What is on a track: each clip's name and where it starts.
    fn on(timeline: &Timeline, track: usize) -> Vec<(String, i64)> {
        timeline
            .track(track)
            .unwrap()
            .clips()
            .map(|(start, clip)| (clip.name.clone(), start))
            .collect()
    }

    #[test]
    fn a_copy_goes_where_the_playhead_is_on_its_own_track() {
        let (mut timeline, _, words) = film();
        let copied = copy(&timeline, &[words]);
        let (edit, made) = paste(&timeline, &copied, 160).unwrap();
        timeline.apply(&edit).unwrap();
        assert_eq!(
            on(&timeline, 1),
            [("words".into(), 100), ("words".into(), 160), ("later words".into(), 240)]
        );
        let (track, pasted, _) = timeline.clip(made[0]).unwrap();
        assert_eq!(track, 1);
        assert_ne!(made[0], words);
        assert_eq!(pasted.name, "words");
    }

    #[test]
    fn a_copy_that_would_cover_a_clip_goes_up_a_track_instead() {
        let (mut timeline, _, words) = film();
        let copied = copy(&timeline, &[words]);
        // At 120 it would cover the words it was copied from; at 220, the later words.
        let (edit, _) = paste(&timeline, &copied, 120).unwrap();
        timeline.apply(&edit).unwrap();
        let (edit, _) = paste(&timeline, &copied, 220).unwrap();
        timeline.apply(&edit).unwrap();
        assert_eq!(on(&timeline, 1), [("words".into(), 100), ("later words".into(), 240)]);
        assert_eq!(timeline.tracks().len(), 3);
        assert_eq!(on(&timeline, 2), [("words".into(), 120), ("words".into(), 220)]);
    }

    #[test]
    fn on_a_magnetic_track_a_copy_goes_in_at_the_nearest_cut() {
        let (mut timeline, shot, _) = film();
        let copied = copy(&timeline, &[shot]);
        let (edit, _) = paste(&timeline, &copied, 280).unwrap();
        timeline.apply(&edit).unwrap();
        assert_eq!(
            on(&timeline, 0),
            [("shot".into(), 0), ("shot".into(), 300), ("shot 2".into(), 600)]
        );
        let gaps = timeline.track(0).unwrap().items().iter().any(|item| matches!(item, Item::Gap(_)));
        assert!(!gaps);
    }

    #[test]
    fn clips_copied_together_keep_their_places_against_each_other() {
        let (mut timeline, shot, words) = film();
        let copied = copy(&timeline, &[words, shot]);
        let (edit, made) = paste(&timeline, &copied, 600).unwrap();
        timeline.apply(&edit).unwrap();
        assert_eq!(made.len(), 2);
        assert_eq!(on(&timeline, 0).last(), Some(&("shot".into(), 600)));
        assert_eq!(on(&timeline, 1).last(), Some(&("words".into(), 700)));
    }

    #[test]
    fn nothing_selected_is_nothing_to_paste() {
        let (timeline, ..) = film();
        assert!(copy(&timeline, &[]).is_empty());
        assert!(paste(&timeline, &[], 0).is_none());
    }
}
