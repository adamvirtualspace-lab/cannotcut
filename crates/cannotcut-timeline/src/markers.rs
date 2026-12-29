//! Markers on the timeline: named places, kept where OpenTimelineIO has them (on the stack of
//! tracks), so that other editors see them too, and what they are as a video's chapters.

use serde_json::{Value, json};

use crate::model::{MAX_FRAMES, Rate, Timeline};

/// YouTube takes chapters when there are this many, each this many seconds long.
const LEAST_CHAPTERS: usize = 3;
const SHORTEST_CHAPTER: f64 = 10.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub frame: i64,
    pub name: String,
}

fn frame_of(marker: &Value, rate: Rate) -> Option<i64> {
    let start = marker.get("marked_range")?.get("start_time")?;
    let (value, own) = (start.get("value")?.as_f64()?, start.get("rate")?.as_f64()?);
    let frame = (value / own * rate.as_f64()).round();
    (own > 0.0 && (0.0..=MAX_FRAMES as f64).contains(&frame)).then_some(frame as i64)
}

impl Timeline {
    /// The markers, the earliest first.
    pub fn markers(&self) -> Vec<Marker> {
        let mut markers: Vec<Marker> = self
            .stack
            .markers
            .iter()
            .filter_map(|marker| {
                let name = marker.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                Some(Marker { frame: frame_of(marker, self.rate)?, name })
            })
            .collect();
        markers.sort_by_key(|marker| marker.frame);
        markers
    }

    /// Puts a marker at `frame`, names the one there, or takes it away.
    pub(crate) fn set_marker(&mut self, frame: i64, name: Option<&str>) {
        let rate = self.rate;
        let there = self.stack.markers.iter().position(|marker| frame_of(marker, rate) == Some(frame));
        match (there, name) {
            (Some(there), None) => drop(self.stack.markers.remove(there)),
            (Some(there), Some(name)) => self.stack.markers[there]["name"] = json!(name),
            (None, Some(name)) => {
                let time = |frame: i64| json!({ "OTIO_SCHEMA": "RationalTime.1", "rate": rate.as_f64(), "value": frame as f64 });
                self.stack.markers.push(json!({
                    "OTIO_SCHEMA": "Marker.2",
                    "color": "ORANGE",
                    "marked_range": { "OTIO_SCHEMA": "TimeRange.1", "duration": time(0), "start_time": time(frame) },
                    "metadata": {},
                    "name": name,
                }));
            }
            (None, None) => {}
        }
    }

    /// Moves every marker to where `to` says it goes, or takes it away.
    pub(crate) fn move_markers(&mut self, mut to: impl FnMut(i64) -> Option<i64>) {
        let rate = self.rate;
        self.stack.markers.retain_mut(|marker| {
            let Some(from) = frame_of(marker, rate) else {
                return true;
            };
            let Some(to) = to(from) else {
                return false;
            };
            if to != from {
                // At the rate it has, which may be another program's.
                let start = &mut marker["marked_range"]["start_time"];
                let own = start["rate"].as_f64().unwrap_or(rate.as_f64());
                start["value"] = json!(to as f64 / rate.as_f64() * own);
            }
            true
        });
    }

    /// The markers as lines to paste under a video, such as "1:05 Making the map"; and why
    /// YouTube would not make chapters of them, if it would not.
    pub fn chapters(&self) -> (String, Vec<String>) {
        let markers = self.markers();
        let rate = self.rate.as_f64();
        let long = self.duration() as f64 / rate >= 3600.0;
        let lines: Vec<String> = markers
            .iter()
            .map(|marker| {
                let seconds = (marker.frame as f64 / rate).floor() as i64;
                let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
                let time = if long { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") };
                let name = if marker.name.trim().is_empty() { "Chapter" } else { marker.name.trim() };
                format!("{time} {name}")
            })
            .collect();
        let mut wrong = Vec::new();
        if markers.first().is_none_or(|first| first.frame as f64 >= rate) {
            wrong.push("the first has to be at 0:00".to_string());
        }
        if markers.len() < LEAST_CHAPTERS {
            wrong.push(format!("there have to be {LEAST_CHAPTERS} at least"));
        }
        let ends = markers.iter().skip(1).map(|marker| marker.frame).chain([self.duration()]);
        let short = markers.iter().zip(ends).filter(|(marker, end)| ((end - marker.frame) as f64) < SHORTEST_CHAPTER * rate);
        let short: Vec<&str> = short.map(|(marker, _)| marker.name.as_str()).collect();
        if !short.is_empty() {
            wrong.push(format!("each has to be 10 seconds or longer ({})", short.join(", ")));
        }
        (lines.join("\n"), wrong)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Edit, NewClip, Placement, Title};

    #[test]
    fn markers_are_kept_in_the_file_and_make_chapters() {
        let rate = Rate::new(25, 1);
        let mut timeline = Timeline::new("test", rate);
        let clip = NewClip::title(Title::new("a"), 25 * 60, rate);
        timeline.apply(&Edit::Place { track: 0, at: 0, clip, mode: Placement::Insert }).unwrap();
        let set = |timeline: &mut Timeline, frame, name: &str| {
            timeline.apply(&Edit::SetMarker { frame, name: Some(name.to_string()) }).unwrap();
        };
        set(&mut timeline, 500, "Map");
        set(&mut timeline, 0, "Intro");
        assert!(timeline.chapters().1[0].contains("at least"));
        set(&mut timeline, 1400, "End");
        assert!(timeline.chapters().1[0].contains("(End)"));
        timeline.apply(&Edit::MoveMarker { from: 1400, to: 1000 }).unwrap();
        set(&mut timeline, 500, "The map");
        let mut back = Timeline::from_otio(&timeline.to_otio()).unwrap();
        assert_eq!(back.markers(), timeline.markers());
        assert_eq!(back.chapters(), ("0:00 Intro\n0:20 The map\n0:40 End".to_string(), Vec::new()));
        // Counted in time, not in frames.
        back.rate = Rate::new(50, 1);
        assert_eq!(back.markers()[1].frame, 1000);
        timeline.apply(&Edit::SetMarker { frame: 500, name: None }).unwrap();
        assert_eq!(timeline.markers().len(), 2);
    }
}
