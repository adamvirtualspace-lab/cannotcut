//! A timeline run at another frame rate. All on it is counted in frames, so every count is made
//! anew: each cut goes to the frame nearest to when it was, on every track alike, so what was
//! together stays together and nothing opens or overlaps.

use std::sync::Arc;

use crate::edit::EditError;
use crate::model::{Clip, Item, MAX_FRAMES, Rate, Timeline, Track};
use crate::transform::{Keyed, Keyframes};

/// The slowest and fastest a film can be made to run, in frames a second.
pub const FRAME_RATES: std::ops::RangeInclusive<f64> = 1.0..=240.0;

/// The frame at `to` nearest to when `frame` is, for a length one at least if it was.
fn length(frames: i64, from: Rate, to: Rate) -> i64 {
    from.rescale_nearest(frames, to).max(frames.min(1))
}

fn keys<P: Keyed>(keyframes: &mut Keyframes<P>, from: Rate, to: Rate) {
    keyframes.remap(|at| from.rescale_nearest(at, to));
}

fn retime_clip(clip: &mut Clip, duration: i64, from: Rate, to: Rate) {
    clip.source_start = from.rescale_nearest(clip.source_start, to);
    clip.duration = duration;
    keys(&mut clip.volume_keys, from, to);
    keys(&mut clip.keyframes, from, to);
    keys(&mut clip.grade_keys, from, to);
    keys(&mut clip.style_keys, from, to);
    keys(&mut clip.animation_keys, from, to);
    if let Some(dips) = &mut clip.dips {
        dips.made.iter_mut().for_each(|key| key.at = from.rescale_nearest(key.at, to));
    }
    clip.fade_in = length(clip.fade_in, from, to);
    clip.fade_out = length(clip.fade_out, from, to);
    for way in [&mut clip.transition_in, &mut clip.transition_out].into_iter().flatten() {
        way.duration = length(way.duration, from, to).min(duration).max(1);
    }
    // Rounded, it can end a frame past its media: it starts that much sooner then.
    if let Some(longest) = clip.longest_at(clip.speed, to).filter(|longest| *longest < duration) {
        let over = ((duration - longest) as f64 * clip.speed).ceil() as i64;
        clip.source_start = (clip.source_start - over).max(clip.source_start.min(0));
    }
}

fn retime_track(track: &mut Track, from: Rate, to: Rate) {
    let (mut before, mut after) = (0, 0);
    let mut items = Vec::with_capacity(track.items.len());
    for mut item in std::mem::take(&mut track.items) {
        before += item.duration();
        let end = from.rescale_nearest(before, to);
        match &mut item {
            Item::Clip(clip) => {
                // However short, it does not go.
                let duration = (end - after).max(1);
                retime_clip(clip, duration, from, to);
                after += duration;
                items.push(item);
            }
            Item::Gap(_) if end > after => {
                items.push(Item::Gap(end - after));
                after = end;
            }
            Item::Gap(_) => {}
        }
    }
    track.items = items;
}

impl Timeline {
    /// Whether the frame rate was chosen, rather than the first clip's.
    pub fn is_rate_chosen(&self) -> bool {
        self.rate_chosen
    }

    /// The rate of the first clip with pictures of a camera: what the film runs at unless
    /// another rate is chosen.
    pub fn first_clip_rate(&self) -> Option<Rate> {
        self.first_shot_of(false).map(|shot| shot.clip.media.rate)
    }

    /// See [`crate::Edit::SetRate`].
    pub(crate) fn set_rate(&mut self, rate: Rate, chosen: bool) -> Result<(), EditError> {
        let from = self.rate;
        let possible = rate.num > 0 && rate.den > 0 && (!chosen || FRAME_RATES.contains(&rate.as_f64()));
        if !possible || from.rescale_nearest(self.duration(), rate) > MAX_FRAMES {
            return Err(EditError::OutOfBounds);
        }
        self.rate_chosen = chosen;
        if from == rate {
            return Ok(());
        }
        self.start = from.rescale(self.start, rate);
        for track in &mut self.tracks {
            if !track.items.is_empty() {
                retime_track(Arc::make_mut(track), from, rate);
            }
        }
        // Markers say their own rate, and stay when they are.
        self.rate = rate;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use crate::{Edit, History, Media, NewClip, Placement, Property, Recipe, Title, Transition};

    const THIRTY: Rate = Rate::new(30, 1);

    fn film() -> Timeline {
        let mut timeline = Timeline::new("Film", THIRTY);
        timeline.apply(&Edit::AddTrack { index: 1, kind: crate::TrackKind::Video, name: "Words".into() }).unwrap();
        let media = Arc::new(Media::from_path(Path::new("a.mp4"), THIRTY, 900));
        for (at, source_start, duration) in [(0, 10, 101), (101, 200, 77), (178, 500, 400)] {
            let clip = NewClip { name: "a".into(), media: media.clone(), source_start, duration };
            timeline.apply(&Edit::Place { track: 0, at, clip, mode: Placement::Insert }).unwrap();
        }
        // Words over the second clip, from cut to cut.
        let clip = NewClip::title(Title::new("Hi"), 77, THIRTY);
        timeline.apply(&Edit::Place { track: 1, at: 101, clip, mode: Placement::Overwrite }).unwrap();
        timeline
    }

    fn spans(timeline: &Timeline, track: usize) -> Vec<(i64, i64)> {
        timeline.track(track).unwrap().clips().map(|(start, clip)| (start, start + clip.duration)).collect()
    }

    #[test]
    fn everything_stays_when_it_was() {
        for rate in [Rate::new(60, 1), Rate::new(24, 1), Rate::new(30000, 1001), Rate::new(25, 1)] {
            let mut history = History::new(film());
            let before = history.timeline().clone();
            let marker = Edit::SetMarker { frame: 101, name: Some("Cut".into()) };
            history.apply(&marker).unwrap();
            history.apply(&Edit::SetRate { rate, chosen: true }).unwrap();
            let after = history.timeline();
            assert_eq!(after.rate(), rate);
            let clips = spans(after, 0);
            // Touching still, the words from cut to cut still, each cut within half a frame.
            assert!(clips.windows(2).all(|two| two[0].1 == two[1].0));
            assert_eq!(spans(after, 1), [clips[1]]);
            for ((start, end), (was, was_end)) in clips.iter().zip(spans(&before, 0)) {
                let off = |now: i64, was: i64| (now as f64 / rate.as_f64() - was as f64 / 30.0).abs() * rate.as_f64();
                assert!(off(*start, was) <= 0.501 && off(*end, was_end) <= 0.501, "{rate:?}");
            }
            assert_eq!(after.markers()[0].frame, clips[1].0);
            // And the same of the media is seen.
            for second in [0.5, 4.0, 12.0] {
                let shown = |timeline: &Timeline| {
                    timeline.shots_at((second * timeline.rate().as_f64()) as i64)[0].media_frame
                };
                assert!((shown(after) - shown(&before)).abs() <= 2, "{rate:?} at {second}");
            }
            history.undo();
            history.undo();
            assert_eq!(*history.timeline(), before);
        }
    }

    #[test]
    fn keyframes_fades_and_ways_in_last_as_long() {
        let mut timeline = film();
        let id = timeline.track(0).unwrap().clips().nth(1).unwrap().1.id;
        let mut keyframes = Keyframes::default();
        keyframes.put(Property::X, 200, 0.0);
        keyframes.put(Property::X, 230, 1.0);
        let way = Transition { recipe: Recipe::from_value(&serde_json::Value::Null), duration: 15, overlap: false };
        for edit in [
            Edit::SetKeyframes { clip: id, keyframes },
            Edit::SetFades { clip: id, fade_in: 10, fade_out: 1 },
            Edit::SetTransition { clip: id, edge: crate::Edge::Start, transition: Some(way) },
            Edit::SetTransition { clip: id, edge: crate::Edge::End, transition: Some(way) },
        ] {
            timeline.apply(&edit).unwrap();
        }
        timeline.apply(&Edit::SetRate { rate: Rate::new(60, 1), chosen: true }).unwrap();
        let clip = timeline.clip(id).unwrap().1;
        let at: Vec<i64> = clip.keyframes.of(Property::X).iter().map(|key| key.at).collect();
        assert_eq!((clip.source_start, at), (400, vec![400, 460]));
        assert_eq!((clip.fade_in, clip.fade_out, clip.transition_in.unwrap().duration), (20, 2, 30));
        assert_eq!(clip.transition_out.unwrap().duration, 30);
        // So few frames that some would have none.
        timeline.apply(&Edit::SetRate { rate: Rate::new(1, 1), chosen: true }).unwrap();
        let clip = timeline.clip(id).unwrap().1;
        assert!(clip.duration >= 1 && clip.fade_out == 1);
        assert_eq!(clip.keyframes.of(Property::X).len(), 2);
    }

    #[test]
    fn a_whole_file_does_not_run_past_its_end() {
        for frames in 1..200 {
            let own = Rate::new(3002, 100);
            let mut timeline = Timeline::new("Film", own);
            let media = Arc::new(Media::from_path(Path::new("a.mp4"), own, frames + 7));
            let clip = NewClip { name: "a".into(), media, source_start: 7, duration: frames };
            let id = timeline.apply(&Edit::Place { track: 0, at: 0, clip, mode: Placement::Insert }).unwrap().unwrap();
            for rate in [THIRTY, Rate::new(24, 1), Rate::new(60, 1)] {
                let mut timeline = timeline.clone();
                timeline.apply(&Edit::SetRate { rate, chosen: true }).unwrap();
                let clip = timeline.clip(id).unwrap().1;
                assert!(clip.duration <= clip.longest_at(1.0, rate).unwrap(), "{frames} at {rate:?}");
            }
        }
    }

    #[test]
    fn a_rate_chosen_stays_when_the_first_clip_comes() {
        let asset = crate::Asset::new(Arc::new(Media::from_path(Path::new("a.mp4"), Rate::new(60, 1), 600)), false);
        let mut timeline = Timeline::new("Film", THIRTY);
        assert_eq!(timeline.rate_with(&asset), Rate::new(60, 1));
        timeline.apply(&Edit::SetRate { rate: Rate::new(24, 1), chosen: true }).unwrap();
        timeline.apply(&timeline.append_asset(&asset).unwrap()).unwrap();
        assert_eq!((timeline.rate(), timeline.duration()), (Rate::new(24, 1), 240));
        assert_eq!(timeline.first_clip_rate(), Some(Rate::new(60, 1)));
        // A file keeps that it was chosen.
        let back = Timeline::from_otio(&timeline.to_otio()).unwrap();
        assert!(back.is_rate_chosen() && back.rate() == Rate::new(24, 1));
        assert!(!film().to_otio().contains("rate_chosen"));
        for wrong in [Rate::new(0, 1), Rate::new(1, 0), Rate::new(1000, 1)] {
            assert!(timeline.apply(&Edit::SetRate { rate: wrong, chosen: true }).is_err());
        }
    }
}
