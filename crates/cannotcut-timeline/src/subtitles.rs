//! Text clips as subtitles: which tracks hold them, their lines in order, finding and replacing
//! words in them, and `.srt` files.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use crate::edit::{Edit, NewClip, Placement};
use crate::model::{Clip, ClipId, Rate, Timeline, Track, TrackKind};
use crate::title::Title;

/// A track is taken for subtitles with this many text clips, and this share of all its clips.
const LEAST_LINES: usize = 5;
const LEAST_SHARE: f32 = 0.8;

/// One subtitle: a text clip's words, and the frames it is shown from and until.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub clip: ClipId,
    pub text: String,
    pub start: i64,
    pub end: i64,
}

fn words(clip: &Clip) -> Option<&Title> {
    // A shape is a title too, but has no words.
    clip.media.title.as_ref().filter(|title| title.plate.is_none())
}

fn holds_subtitles(track: &Track) -> bool {
    if let Some(said) = track.subtitles {
        return said && track.kind == TrackKind::Video;
    }
    let (all, text) = track
        .clips()
        .fold((0, 0), |(all, text), (_, clip)| (all + 1, text + usize::from(words(clip).is_some())));
    text >= LEAST_LINES && text as f32 >= LEAST_SHARE * all as f32
}

impl Timeline {
    /// The tracks that hold subtitles, the one with the most lines first: those said to, and
    /// those that look like it.
    pub fn subtitle_tracks(&self) -> Vec<usize> {
        let mut found: Vec<(usize, usize)> = self
            .tracks()
            .enumerate()
            .filter(|(_, track)| holds_subtitles(track))
            .map(|(index, _)| (index, self.subtitle_lines(index).len()))
            .collect();
        found.sort_by_key(|(_, lines)| std::cmp::Reverse(*lines));
        found.into_iter().map(|(index, _)| index).collect()
    }

    /// The text clips of a track, in the order they show.
    pub fn subtitle_lines(&self, track: usize) -> Vec<Line> {
        let clips = self.track(track).into_iter().flat_map(Track::clips);
        clips
            .filter_map(|(start, clip)| {
                let text = words(clip)?.text.clone();
                Some(Line { clip: clip.id, text, start, end: start + clip.duration })
            })
            .collect()
    }
}

/// How words are looked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Looking {
    pub match_case: bool,
    pub whole_word: bool,
}

/// Where the words were found: the lines, by their place in the list, each with the part of its
/// text; more than one when the words run on over several.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub parts: Vec<(usize, Range<usize>)>,
}

/// Every place `wanted` is in `lines`, read as one text: words can run on from one line to the
/// next. Any space, or the end of a line, is as good as any other.
pub fn find(lines: &[Line], wanted: &str, looking: Looking) -> Vec<Found> {
    let folded = |letter: char| -> Vec<char> {
        if looking.match_case { vec![letter] } else { letter.to_lowercase().collect() }
    };
    let wanted: Vec<char> = wanted.split_whitespace().collect::<Vec<_>>().join(" ").chars().flat_map(folded).collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    // Every letter, with the line and the part of its text it is from.
    let mut text: Vec<(char, usize, Range<usize>)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        for (at, letter) in line.text.char_indices() {
            let part = at..at + letter.len_utf8();
            if letter.is_whitespace() {
                match text.last_mut() {
                    Some((' ', last, whole)) if *last == index => whole.end = part.end,
                    Some((' ', ..)) | None => {}
                    Some(_) => text.push((' ', index, part)),
                }
            } else {
                text.extend(folded(letter).into_iter().map(|folded| (folded, index, part.clone())));
            }
        }
        if text.last().is_some_and(|(letter, ..)| *letter != ' ') {
            text.push((' ', index, line.text.len()..line.text.len()));
        }
    }
    let in_word = |at: Option<usize>| at.and_then(|at| text.get(at)).is_some_and(|(letter, ..)| letter.is_alphanumeric());
    let mut found = Vec::new();
    let mut at = 0;
    while at + wanted.len() <= text.len() {
        let end = at + wanted.len();
        let same = text[at..end].iter().zip(&wanted).all(|((letter, ..), wanted)| letter == wanted);
        let whole = !looking.whole_word || !(in_word(at.checked_sub(1)) || in_word(Some(end)));
        if !(same && whole) {
            at += 1;
            continue;
        }
        let mut parts: Vec<(usize, Range<usize>)> = Vec::new();
        for (letter, line, part) in &text[at..end] {
            match parts.last_mut() {
                Some((last, whole)) if last == line => whole.end = part.end,
                // The space between two lines is of neither.
                _ if *letter == ' ' => {}
                _ => parts.push((*line, part.clone())),
            }
        }
        found.push(Found { parts });
        at = end;
    }
    found
}

/// The lines' new words once `with` is in the places `found`. Over several lines, each gets as
/// many of the new words as it had of the old, and the last one what is over.
pub fn replaced(lines: &[Line], found: &[Found], with: &str) -> Vec<(ClipId, String)> {
    let mut changes: HashMap<usize, Vec<(Range<usize>, String)>> = HashMap::new();
    for found in found {
        let mut new = with.split_whitespace();
        let count = found.parts.len();
        for (place, (line, part)) in found.parts.iter().enumerate() {
            let words = if count == 1 {
                with.to_string()
            } else if place + 1 == count {
                new.by_ref().collect::<Vec<_>>().join(" ")
            } else {
                let had = lines[*line].text[part.clone()].split_whitespace().count();
                new.by_ref().take(had).collect::<Vec<_>>().join(" ")
            };
            changes.entry(*line).or_default().push((part.clone(), words));
        }
    }
    let mut made: Vec<(usize, String)> = changes
        .into_iter()
        .map(|(line, mut changes)| {
            let mut text = lines[line].text.clone();
            changes.sort_by_key(|(part, _)| std::cmp::Reverse(part.start));
            for (part, words) in changes {
                let gone = words.is_empty();
                let at = part.start;
                text.replace_range(part, &words);
                // Nothing in its place: no two spaces in a row either.
                if gone && text[at..].starts_with(' ') && (at == 0 || text[..at].ends_with([' ', '\n'])) {
                    text.remove(at);
                }
            }
            (line, text.trim_end_matches(' ').to_string())
        })
        .collect();
    made.sort_by_key(|(line, _)| *line);
    made.into_iter().map(|(line, text)| (lines[line].clip, text)).collect()
}

/// The edit that gives text clips these words. Their look, place and time stay.
pub fn rewrite(timeline: &Timeline, words: Vec<(ClipId, String)>) -> Option<Edit> {
    let edits: Vec<Edit> = words
        .into_iter()
        .filter_map(|(id, text)| {
            let (_, clip, _) = timeline.clip(id)?;
            let title = clip.media.title.as_ref().filter(|title| title.text != text)?;
            let media = Arc::new(clip.media.with_title(Title { text, ..title.clone() }));
            Some(Edit::SetMedia { clip: id, media })
        })
        .collect();
    (!edits.is_empty()).then_some(Edit::Many { label: "Replace words", edits })
}

/// One entry of an `.srt` file, its times in milliseconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start: i64,
    pub end: i64,
    pub text: String,
}

/// The text of an `.srt` file: UTF-8, or UTF-16 with a mark at its start, or else what Windows
/// wrote before those.
pub fn decode(bytes: &[u8]) -> String {
    let wide = |swap: bool| {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| if swap { u16::from_be_bytes([pair[0], pair[1]]) } else { u16::from_le_bytes([pair[0], pair[1]]) })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xff, 0xfe, ..] => wide(false),
        [0xfe, 0xff, ..] => wide(true),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.trim_start_matches('\u{feff}').to_string(),
            Err(_) => bytes.iter().map(|byte| char::from(*byte)).collect(),
        },
    }
}

/// The entries of an `.srt` file in order, without marks for italics and the like. One without
/// words or time is left out.
pub fn read_srt(text: &str) -> Vec<Cue> {
    fn time(text: &str) -> Option<i64> {
        let text = text.trim().replace(',', ".");
        let mut parts = text.split(':').rev();
        let seconds: f64 = parts.next()?.trim().parse().ok()?;
        let minutes: i64 = parts.next()?.trim().parse().ok()?;
        let hours: i64 = parts.next().map_or(Some(0), |hours| hours.trim().parse().ok())?;
        Some((hours * 60 + minutes) * 60_000 + (seconds * 1000.0).round() as i64)
    }
    fn plain(text: &str) -> String {
        let mut plain = String::new();
        let mut rest = text;
        while let Some(at) = rest.find(['<', '{']) {
            let (before, mark) = rest.split_at(at);
            plain.push_str(before);
            let close = if mark.starts_with('<') { '>' } else { '}' };
            let is_mark = mark.starts_with("{\\")
                || mark[1..].trim_start_matches('/').starts_with(|letter: char| letter.is_ascii_alphabetic());
            match mark.find(close).filter(|_| is_mark && (mark.starts_with('<') || mark.starts_with("{\\"))) {
                Some(end) => rest = &mark[end + 1..],
                None => {
                    plain.push_str(&mark[..1]);
                    rest = &mark[1..];
                }
            }
        }
        plain.push_str(rest);
        plain.trim().to_string()
    }
    let lines: Vec<&str> = text.lines().map(|line| line.trim_end_matches('\r')).collect();
    let times: Vec<(usize, i64, i64)> = lines
        .iter()
        .enumerate()
        .filter_map(|(at, line)| {
            let (start, end) = line.split_once("-->")?;
            // Some put where it goes on the screen after the time.
            Some((at, time(start)?, time(end.split_whitespace().next()?)?))
        })
        .collect();
    let mut cues: Vec<Cue> = Vec::new();
    for (index, (at, start, end)) in times.iter().enumerate() {
        let mut until = times.get(index + 1).map_or(lines.len(), |(next, ..)| *next);
        // The next one's number is right over its time.
        if until < lines.len() && until > at + 1 && lines[until - 1].trim().chars().all(|letter| letter.is_ascii_digit()) {
            until -= 1;
        }
        let words = plain(&lines[at + 1..until].join("\n"));
        if !words.is_empty() && end > start {
            cues.push(Cue { start: *start, end: *end, text: words });
        }
    }
    cues.sort_by_key(|cue| cue.start);
    cues
}

/// `lines` as an `.srt` file. Those without words are left out.
pub fn write_srt(lines: &[Line], rate: Rate) -> String {
    let time = |frame: i64| {
        let ms = (frame as f64 * 1000.0 / rate.as_f64()).round() as i64;
        format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
    };
    let shown = lines.iter().filter(|line| !line.text.trim().is_empty());
    shown
        .enumerate()
        .map(|(index, line)| {
            // An empty line would end the entry.
            let text: Vec<&str> = line.text.lines().filter(|text| !text.trim().is_empty()).collect();
            format!("{}\r\n{} --> {}\r\n{}\r\n\r\n", index + 1, time(line.start), time(line.end), text.join("\r\n"))
        })
        .collect()
}

/// The edit that puts `cues` on a new track on top, as text clips that look like `like`; without
/// it, white words low in the picture. Where two are shown at once, the first ends as the second
/// comes. None when there is nothing to put.
pub fn import(timeline: &Timeline, cues: &[Cue], like: Option<&Clip>) -> Option<Edit> {
    let rate = timeline.rate();
    let frame = |ms: i64| (ms as f64 * rate.as_f64() / 1000.0).round() as i64;
    let like = like.filter(|clip| words(clip).is_some()).cloned().or_else(|| {
        // Made on a timeline of its own, as only that gives a clip.
        let mut scratch = Timeline::new("", rate);
        let title = Title { size: 0.06, ..Title::new("") };
        let place = Edit::Place { track: 0, at: 0, clip: NewClip::title(title, 1, rate), mode: Placement::Insert };
        let id = scratch.apply(&place).ok()??;
        let mut clip = scratch.clip(id)?.1.clone();
        clip.transform.y = 0.36;
        Some(clip)
    })?;
    let title = words(&like)?.clone();
    let track = timeline.tracks().len();
    let mut edits = vec![Edit::AddTrack { index: track, kind: TrackKind::Video, name: "Subtitles".to_string() }];
    let mut last = 0;
    for (index, cue) in cues.iter().enumerate() {
        let start = frame(cue.start.max(0)).max(last);
        let next = cues.get(index + 1).map_or(i64::MAX, |next| frame(next.start));
        let end = frame(cue.end).min(next.max(start + 1));
        if end <= start {
            continue;
        }
        last = end;
        let title = Title { text: cue.text.clone(), ..title.clone() };
        let clip = Clip {
            name: title.label(),
            media: Arc::new(like.media.with_title(title)),
            source_start: 0,
            duration: end - start,
            transition_in: None,
            transition_out: None,
            speed: 1.0,
            ..like.clone()
        };
        edits.push(Edit::PlaceCopy { track, at: start, clip: Box::new(clip), mode: Placement::Overwrite });
    }
    if edits.len() < 2 {
        return None;
    }
    edits.push(Edit::SetSubtitles { track, on: Some(true) });
    Some(Edit::Many { label: "Import captions", edits })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Plate, Transform};

    const RATE: Rate = Rate::new(25, 1);

    fn captions(texts: &[&str]) -> Timeline {
        let mut timeline = Timeline::new("test", RATE);
        for (index, text) in texts.iter().enumerate() {
            let title = if *text == "[]" {
                Title::shape(Plate { width: 0.1, height: 0.1, round: [0.0; 4], hides: None })
            } else {
                Title::new(*text)
            };
            let clip = NewClip::title(title, 25, RATE);
            timeline.apply(&Edit::Place { track: 0, at: index as i64 * 25, clip, mode: Placement::Insert }).unwrap();
        }
        timeline
    }

    #[test]
    fn a_track_mostly_of_words_is_one_of_subtitles() {
        assert_eq!(captions(&["a"; 5]).subtitle_tracks(), [0]);
        assert_eq!(captions(&["a"; 4]).subtitle_tracks(), [0usize; 0]);
        assert_eq!(captions(&["a", "[]", "a", "[]", "a", "a", "a"]).subtitle_tracks(), [0usize; 0]);
        let mut said = captions(&["a"]);
        said.apply(&Edit::SetSubtitles { track: 0, on: Some(true) }).unwrap();
        assert_eq!(said.subtitle_tracks(), [0]);
        assert_eq!(Timeline::from_otio(&said.to_otio()).unwrap().subtitle_tracks(), [0]);
        let mut not = captions(&["a"; 9]);
        not.apply(&Edit::SetSubtitles { track: 0, on: Some(false) }).unwrap();
        assert_eq!(not.subtitle_tracks(), [0usize; 0]);
    }

    fn replaced_in(texts: &[&str], wanted: &str, with: &str, looking: Looking) -> (usize, Vec<String>) {
        let mut timeline = captions(texts);
        let lines = timeline.subtitle_lines(0);
        let found = find(&lines, wanted, looking);
        if let Some(edit) = rewrite(&timeline, replaced(&lines, &found, with)) {
            timeline.apply(&edit).unwrap();
        }
        (found.len(), timeline.subtitle_lines(0).into_iter().map(|line| line.text).collect())
    }

    #[test]
    fn words_are_found_and_replaced_over_the_ends_of_lines() {
        let any = Looking::default();
        let made = |texts: &[&str], wanted, with| replaced_in(texts, wanted, with, any);
        assert_eq!(made(&["Egomus and", "egomus"], "egomus", "EgoMoose"), (2, vec!["EgoMoose and".into(), "EgoMoose".into()]));
        assert_eq!(made(&["I like", "roblox studio", "a lot"], "like roblox", "love Roblox"), (1, vec!["I love".into(), "Roblox studio".into(), "a lot".into()]));
        // Each line gets as many words as it had, the last what is over.
        assert_eq!(made(&["the ego", "moose rig"], "ego moose", "big old EgoMoose"), (1, vec!["the big".into(), "old EgoMoose rig".into()]));
        assert_eq!(made(&["ego", "moose rig"], "ego moose", "EgoMoose"), (1, vec!["EgoMoose".into(), "rig".into()]));
        assert_eq!(made(&["very very good"], "very", ""), (2, vec!["good".into()]));
        assert_eq!(made(&["two\nlines"], "two lines", "one"), (1, vec!["one".into()]));
        assert_eq!(made(&["\u{130}stanbul caf\u{e9}"], "CAF\u{c9}", "bar"), (1, vec!["\u{130}stanbul bar".into()]));
        assert_eq!(made(&["abc"], " ", "x").0, 0);
    }

    #[test]
    fn case_and_whole_words_count_when_asked() {
        let case = Looking { match_case: true, ..Looking::default() };
        let whole = Looking { whole_word: true, ..Looking::default() };
        assert_eq!(replaced_in(&["Cat cat"], "cat", "dog", case).1, ["Cat dog"]);
        assert_eq!(replaced_in(&["concat cat, cats", "cat"], "cat", "dog", whole).1, ["concat dog, cats", "dog"]);
    }

    #[test]
    fn captions_go_out_to_a_file_and_come_back() {
        let timeline = captions(&["one", "two\n\nlines", "", "four"]);
        let lines = timeline.subtitle_lines(0);
        let text = write_srt(&lines, RATE);
        assert!(text.starts_with("1\r\n00:00:00,000 --> 00:00:01,000\r\none\r\n\r\n2\r\n"), "{text}");
        let cues = read_srt(&text);
        assert_eq!(cues.iter().map(|cue| cue.text.as_str()).collect::<Vec<_>>(), ["one", "two\nlines", "four"]);
        assert_eq!((cues[2].start, cues[2].end), (3000, 4000));

        // They come in looking as a clip chosen does.
        let mut timeline = timeline;
        let transform = Transform { x: 0.2, ..Transform::IDENTITY };
        timeline.apply(&Edit::SetTransform { clip: lines[0].clip, transform }).unwrap();
        let like = timeline.clip(lines[0].clip).unwrap().1.clone();
        let edit = import(&timeline, &cues, Some(&like)).unwrap();
        timeline.apply(&edit).unwrap();
        let made = timeline.subtitle_lines(1);
        assert_eq!(made.iter().map(|line| (line.start, line.end)).collect::<Vec<_>>(), [(0, 25), (25, 50), (75, 100)]);
        assert_eq!(timeline.clip(made[2].clip).unwrap().1.transform, transform);
        assert_eq!(import(&timeline, &[], None), None);
    }

    #[test]
    fn untidy_files_are_read() {
        let text = "\u{feff}1\n00:00:01,000 --> 00:00:02,500 X1:10\n<i>Hi</i> {\\an8}there 2 < 3\n2024\n\n\n00:01.0 --> 00:03.0\nno number\n3\n0:00:05,000 --> 0:00:04,000\nbackwards\n";
        let cues = read_srt(&decode(text.as_bytes()));
        assert_eq!(cues, [
            Cue { start: 1000, end: 2500, text: "Hi there 2 < 3\n2024".into() },
            Cue { start: 1000, end: 3000, text: "no number".into() },
        ]);
        // Two at once: the second waits for the first.
        let timeline = captions(&[]);
        let mut made = timeline.clone();
        made.apply(&import(&timeline, &cues, None).unwrap()).unwrap();
        let lines = made.subtitle_lines(1);
        assert_eq!((lines[0].start, lines[1].end), (25, 75));
        assert_eq!(decode(&[b'c', 0xe9]), "c\u{e9}");
        assert_eq!(decode(&[0xff, 0xfe, b'h', 0, b'i', 0]), "hi");
    }
}
