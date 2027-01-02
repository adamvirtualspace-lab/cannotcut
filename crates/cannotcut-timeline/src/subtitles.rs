//! Text clips as subtitles: which tracks hold them, their lines in order, finding and replacing
//! words in them, and `.srt` files.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use crate::highlight::{Highlight, filled, lengths};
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
            let media = Arc::new(clip.media.with_title(title.with_text(text)));
            Some(Edit::SetMedia { clip: id, media })
        })
        .collect();
    (!edits.is_empty()).then_some(Edit::Many { label: "Replace words", edits })
}

/// One entry of a captions file, its times in milliseconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start: i64,
    pub end: i64,
    pub text: String,
    /// When each of its words starts, where the file says; empty where it does not.
    pub words: Vec<i64>,
}

/// The text of a captions file: UTF-8, or UTF-16 with a mark at its start, or else what Windows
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

/// An entry's words without their marks, and what the marks said of when they are spoken.
struct Marked {
    text: String,
    /// Times among the words (`<00:00:01.500>`, as WebVTT has them), by the letter they are before.
    stamps: Vec<(usize, i64)>,
    /// The letter an underlined part begins at, as Whisper marks the word being spoken.
    underlined: Option<usize>,
}

impl Marked {
    /// When each word starts by its stamps; the rest share the time between.
    fn starts(&self, start: i64, end: i64) -> Vec<i64> {
        if self.stamps.is_empty() {
            return Vec::new();
        }
        let mut known = Vec::new();
        let mut before = 0;
        for at in word_places(&self.text) {
            // Said right before the word, or before the space there.
            let own = self.stamps.iter().rev().find(|(place, _)| *place <= at && *place >= before);
            known.push(own.map(|(_, time)| (time - start) as f32));
            before = at + 1;
        }
        let made = filled(&known, &lengths(&self.text), 0.0, (end - start) as f32);
        made.into_iter().map(|at| start + at.round() as i64).collect()
    }
}

/// The letter each word of `text` begins at.
fn word_places(text: &str) -> Vec<usize> {
    let letters: Vec<char> = text.chars().collect();
    (0..letters.len())
        .filter(|at| !letters[*at].is_whitespace() && at.checked_sub(1).is_none_or(|before| letters[before].is_whitespace()))
        .collect()
}

/// Entries that show one line again and again, each time with another word underlined, made into
/// one with the time of each word. `marked` are the underlined places.
fn joined(cues: Vec<(Cue, Option<usize>)>) -> Vec<Cue> {
    /// The most between two entries of one line, in milliseconds.
    const APART: i64 = 100;
    /// A line, and for each word when it was underlined.
    type Group = (Cue, Vec<Option<i64>>, usize);
    let mut made: Vec<Group> = Vec::new();
    for (cue, place) in cues {
        let places = word_places(&cue.text);
        let word = place.and_then(|place| places.iter().rposition(|at| *at <= place));
        let goes_on = made.last().is_some_and(|(last, known, _)| {
            let spoken = known.iter().rposition(Option::is_some);
            last.text == cue.text
                && (cue.start - last.end).abs() <= APART
                && word.is_none_or(|word| spoken.is_none_or(|spoken| word > spoken))
                && (word.is_some() || spoken.is_some())
        });
        if goes_on {
            let (last, known, times) = made.last_mut().expect("there is one it goes on from");
            last.end = cue.end.max(last.end);
            *times += 1;
            if let Some(word) = word {
                known[word] = Some(cue.start);
            }
        } else {
            let mut known = vec![None; places.len()];
            if let Some(word) = word {
                known[word] = Some(cue.start);
            }
            made.push((cue, known, 1));
        }
    }
    made.into_iter()
        .map(|(mut cue, known, times)| {
            // A word underlined once is only that.
            if times > 1 && cue.words.is_empty() && known.iter().any(Option::is_some) {
                let known: Vec<Option<f32>> = known.iter().map(|at| at.map(|at| (at - cue.start) as f32)).collect();
                let starts = filled(&known, &lengths(&cue.text), 0.0, (cue.end - cue.start) as f32);
                cue.words = starts.into_iter().map(|at| cue.start + at.round() as i64).collect();
            }
            cue
        })
        .collect()
}

/// The entries of an `.srt` or WebVTT (`.vtt`) file in order, without marks for italics and the
/// like. One without words or time is left out.
pub fn read_srt(text: &str) -> Vec<Cue> {
    fn time(text: &str) -> Option<i64> {
        let text = text.trim().replace(',', ".");
        let mut parts = text.split(':').rev();
        let seconds: f64 = parts.next()?.trim().parse().ok()?;
        let minutes: i64 = parts.next()?.trim().parse().ok()?;
        let hours: i64 = parts.next().map_or(Some(0), |hours| hours.trim().parse().ok())?;
        Some((hours * 60 + minutes) * 60_000 + (seconds * 1000.0).round() as i64)
    }
    fn plain(text: &str, web: bool) -> Marked {
        let said = |text: &str| if web { unescaped(text) } else { text.to_string() };
        let (mut plain, mut stamps, mut underlined) = (String::new(), Vec::new(), None);
        let mut rest = text;
        while let Some(at) = rest.find(['<', '{']) {
            let (before, mark) = rest.split_at(at);
            plain.push_str(&said(before));
            let close = if mark.starts_with('<') { '>' } else { '}' };
            let stamp = mark.starts_with('<').then(|| time(&mark[1..mark.find('>')?])).flatten();
            let is_mark = stamp.is_some()
                || mark.starts_with("{\\")
                || mark[1..].trim_start_matches('/').starts_with(|letter: char| letter.is_ascii_alphabetic());
            match mark.find(close).filter(|_| is_mark && (mark.starts_with('<') || mark.starts_with("{\\"))) {
                Some(end) => {
                    let place = plain.chars().count();
                    stamps.extend(stamp.map(|time| (place, time)));
                    if mark[..end].eq_ignore_ascii_case("<u") {
                        underlined = underlined.or(Some(place));
                    }
                    rest = &mark[end + 1..];
                }
                None => {
                    plain.push_str(&mark[..1]);
                    rest = &mark[1..];
                }
            }
        }
        plain.push_str(&said(rest));
        let blank = plain.chars().take_while(|letter| letter.is_whitespace()).count();
        for place in stamps.iter_mut().map(|(place, _)| place).chain(&mut underlined) {
            *place = place.saturating_sub(blank);
        }
        Marked { text: plain.trim().to_string(), stamps, underlined }
    }
    let web = text.trim_start_matches('\u{feff}').starts_with("WEBVTT");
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
    // YouTube's own captions show the line before over each, word by word and then once more.
    let rolling = web && lines.iter().any(|line| line.split('<').skip(1).any(|mark| mark.starts_with(|letter: char| letter.is_ascii_digit())));
    let mut above = String::new();
    let mut cues: Vec<(Cue, Option<usize>)> = Vec::new();
    for (index, (at, start, end)) in times.iter().enumerate() {
        let mut until = times.get(index + 1).map_or(lines.len(), |(next, ..)| *next);
        // The next one's number is right over its time.
        if until < lines.len() && until > at + 1 && lines[until - 1].trim().chars().all(|letter| letter.is_ascii_digit()) {
            until -= 1;
        }
        let mut own: Vec<&str> = lines[at + 1..until].to_vec();
        if web {
            // An empty line ends an entry there: what follows is a note, or the next one's name.
            own.truncate(own.iter().position(|line| line.is_empty()).unwrap_or(own.len()));
        }
        if rolling {
            let shown: Vec<String> = own.iter().map(|line| plain(line, web).text).filter(|line| !line.is_empty()).collect();
            if !above.is_empty() {
                own.retain(|line| plain(line, web).text != above);
            }
            above = shown.last().cloned().unwrap_or_default();
        }
        let words = plain(&own.join("\n"), web);
        if !words.text.is_empty() && end > start {
            let starts = words.starts(*start, *end);
            cues.push((Cue { start: *start, end: *end, text: words.text, words: starts }, words.underlined));
        }
    }
    cues.sort_by_key(|(cue, _)| cue.start);
    joined(cues)
}

/// `text` with the signs WebVTT has to spell out.
fn unescaped(text: &str) -> String {
    let signs = [("&lt;", "<"), ("&gt;", ">"), ("&nbsp;", " "), ("&lrm;", ""), ("&rlm;", ""), ("&amp;", "&")];
    signs.iter().fold(text.to_string(), |text, (spelled, sign)| text.replace(spelled, sign))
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
/// it, white words low in the picture. Where the file says when each word is spoken, they light up. Where two are shown at once, the first ends as the second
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
    let timed = cues.iter().any(|cue| !cue.words.is_empty());
    let highlight = title.highlight.clone().or_else(|| timed.then(Highlight::new));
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
        let begins = start as f64 / rate.as_f64();
        let starts = cue.words.iter().map(|at| (*at as f64 / 1000.0 - begins).max(0.0) as f32).collect();
        let highlight = highlight.clone().map(|highlight| Highlight { on: highlight.on || timed, starts, ..highlight });
        let title = Title { text: cue.text.clone(), highlight, ..title.clone() };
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
    fn files_with_the_time_of_each_word_light_them_up() {
        // WebVTT with times among the words, a name for an entry, a note, and a line rolling up.
        let web = "WEBVTT\nKind: captions\n\nfirst\n00:00:01.000 --> 00:00:03.000 align:start\n \nhello<00:00:01.500><c> big</c><00:00:02.000><c> world</c>\n\nNOTE nothing\n\n\
            00:00:03.000 --> 00:00:03.010\nhello big world\n \n\n\
            00:00:03.010 --> 00:00:05.000\nhello big world\nTom &amp;<00:00:04.000><c> Jerry</c>\n\n\
            00:00:05.000 --> 00:00:06.000\nTom &amp; Jerry\nyes\n";
        let cues = read_srt(web);
        let told: Vec<(&str, &[i64])> = cues.iter().map(|cue| (cue.text.as_str(), cue.words.as_slice())).collect();
        assert_eq!(told, [
            ("hello big world", &[1000, 1500, 2000][..]),
            ("Tom & Jerry", &[3010, 3670, 4000]),
            ("yes", &[]),
        ]);
        // Whisper's, with the word spoken underlined in one entry after another.
        let whisper = "1\n00:00:01,000 --> 00:00:01,400\n<u>We</u> made it\n\n2\n00:00:01,400 --> 00:00:01,600\nWe made it\n\n\
            3\n00:00:01,600 --> 00:00:02,000\nWe <u>made</u> it\n\n4\n00:00:02,000 --> 00:00:03,000\nWe made <u>it</u>\n\n\
            5\n00:00:03,000 --> 00:00:04,000\n<u>We</u> made it\n\n6\n00:00:04,000 --> 00:00:05,000\nWe <u>made</u> it\n\n\
            7\n00:00:08,000 --> 00:00:09,000\nonly <u>this</u>\n";
        let cues = read_srt(whisper);
        let told: Vec<(i64, i64, &[i64])> = cues.iter().map(|cue| (cue.start, cue.end, cue.words.as_slice())).collect();
        assert_eq!(told, [(1000, 3000, &[1000, 1600, 2000][..]), (3000, 5000, &[3000, 4000, 4625]), (8000, 9000, &[])]);

        let timeline = captions(&[]);
        let mut made = timeline.clone();
        made.apply(&import(&timeline, &cues, None).unwrap()).unwrap();
        let word = |frame: i64| made.shots_at(frame).first().and_then(|shot| shot.word);
        // From 1 s on, at 25 frames a second.
        assert_eq!([25, 39, 40, 49, 50, 74, 75, 100].map(word), [0, 0, 1, 1, 2, 2, 0, 1].map(Some));
        // Words in that are changed all over keep their times, and a file without times, none.
        let id = made.subtitle_lines(1)[0].clip;
        made.apply(&rewrite(&made, vec![(id, "We built it".into())]).unwrap()).unwrap();
        assert_eq!(made.shots_at(40)[0].word, Some(1));
        let drawn = made.shots_at(40)[0].title().unwrap();
        assert_eq!(drawn.highlight, Some(Highlight { word: Some(1), ..Highlight::new() }));
        let plain = import(&timeline, &read_srt("1\n00:00:01,000 --> 00:00:02,000\nhi\n"), None).unwrap();
        made = timeline.clone();
        made.apply(&plain).unwrap();
        assert_eq!(made.clip(made.subtitle_lines(1)[0].clip).unwrap().1.media.title.as_ref().unwrap().highlight, None);
    }

    #[test]
    fn a_line_cut_or_slowed_lights_the_same_words() {
        let mut timeline = captions(&["one two three four"]);
        let id = timeline.subtitle_lines(0)[0].clip;
        let set = |timeline: &mut Timeline, starts: Vec<f32>| {
            let clip = timeline.clip(id).unwrap().1;
            let title = clip.media.title.clone().unwrap();
            let title = Title { highlight: Some(Highlight { starts, ..Highlight::new() }), ..title };
            let media = Arc::new(clip.media.with_title(title));
            timeline.apply(&Edit::SetMedia { clip: id, media }).unwrap();
        };
        set(&mut timeline, vec![0.0, 0.2, 0.4, 0.8]);
        timeline.apply(&Edit::Split { track: 0, at: 12 }).unwrap();
        let word = |timeline: &Timeline, frame: i64| timeline.shots_at(frame)[0].word;
        assert_eq!([0, 5, 11, 12, 20].map(|frame| word(&timeline, frame)), [0, 1, 2, 2, 3].map(Some));
        timeline.apply(&Edit::SetRate { rate: Rate::new(50, 1), chosen: true }).unwrap();
        assert_eq!([0, 10, 23, 24, 40].map(|frame| word(&timeline, frame)), [0, 1, 2, 2, 3].map(Some));
        let again = Timeline::from_otio(&timeline.to_otio()).unwrap();
        assert_eq!(word(&again, 40), Some(3));
    }

    #[test]
    fn untidy_files_are_read() {
        let text = "\u{feff}1\n00:00:01,000 --> 00:00:02,500 X1:10\n<i>Hi</i> {\\an8}there 2 < 3\n2024\n\n\n00:01.0 --> 00:03.0\nno number\n3\n0:00:05,000 --> 0:00:04,000\nbackwards\n";
        let cues = read_srt(&decode(text.as_bytes()));
        assert_eq!(cues, [
            Cue { start: 1000, end: 2500, text: "Hi there 2 < 3\n2024".into(), words: vec![] },
            Cue { start: 1000, end: 3000, text: "no number".into(), words: vec![] },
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
