//! The tools for subtitles: reading them, replacing words in them, and `.srt` files.

use cannotcut_timeline::subtitles::{self, Line, Looking};
use cannotcut_timeline::{Edit, Timeline};
use serde_json::{Value, json};

use crate::args::{Args, find};
use crate::{Host, resolve};

/// The tracks asked for: the one named, or all that hold subtitles.
fn tracks(timeline: &Timeline, args: &Args) -> Result<Vec<usize>, String> {
    if let Some(track) = args.index("track")? {
        if timeline.subtitle_lines(track).is_empty() {
            return Err(format!("track {track} has no text clips"));
        }
        return Ok(vec![track]);
    }
    let tracks = timeline.subtitle_tracks();
    if tracks.is_empty() {
        return Err("no track looks like subtitles (mostly text clips, 5 or more): give \"track\", or mark one with set_track and \"subtitles\": true".to_string());
    }
    Ok(tracks)
}

fn looking(args: &Args) -> Result<Looking, String> {
    Ok(Looking {
        match_case: args.flag("match_case")?.unwrap_or(false),
        whole_word: args.flag("whole_word")?.unwrap_or(false),
    })
}

pub fn list(timeline: &Timeline, args: &Args) -> Result<Value, String> {
    let from = args.int("from")?.unwrap_or(0);
    let to = args.int("to")?.unwrap_or(i64::MAX);
    let wanted = args.text("find")?;
    let looking = looking(args)?;
    let mut listed = Vec::new();
    for track in tracks(timeline, args)? {
        let lines = timeline.subtitle_lines(track);
        let shown: Vec<usize> = match wanted {
            Some(wanted) => {
                let found = subtitles::find(&lines, wanted, looking);
                let mut places: Vec<usize> = found.iter().flat_map(|found| found.parts.iter().map(|(line, _)| *line)).collect();
                places.dedup();
                places
            }
            None => (0..lines.len()).collect(),
        };
        let rows: Vec<Value> = shown
            .into_iter()
            .map(|index| (index, &lines[index]))
            .filter(|(_, line)| line.end > from && line.start < to)
            .map(|(index, line)| json!([index, line.clip.number(), line.start, line.end, line.text]))
            .collect();
        listed.push(json!({ "track": track, "total": lines.len(), "lines": rows }));
    }
    Ok(json!({
        "columns": ["line", "clip", "start", "end", "text"],
        "tracks": listed,
        "fps": timeline.rate().as_f64(),
    }))
}

/// The edit that replaces words, and how many places it does so in.
pub fn replace(timeline: &Timeline, args: &Args) -> Result<(Edit, usize), String> {
    let (wanted, with) = (args.need_text("find")?, args.need_text("with")?);
    let looking = looking(args)?;
    let (mut words, mut places) = (Vec::new(), 0);
    for track in tracks(timeline, args)? {
        let lines: Vec<Line> = timeline.subtitle_lines(track);
        let found = subtitles::find(&lines, wanted, looking);
        places += found.len();
        words.extend(subtitles::replaced(&lines, &found, with));
    }
    if places == 0 {
        return Err(format!("\"{wanted}\" is not in the subtitles"));
    }
    let edit = subtitles::rewrite(timeline, words).ok_or("the words are the same already")?;
    Ok((edit, places))
}

/// The edit that puts an `.srt` file on a new track, and how many lines it has.
pub fn import(host: &dyn Host, args: &Args) -> Result<(Edit, usize), String> {
    let path = resolve(host, args.need_text("path")?)?;
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let cues = subtitles::read_srt(&subtitles::decode(&bytes));
    let timeline = host.timeline();
    let like = match args.has("like") {
        true => {
            let clip = find(timeline, args.clip_named("like")?)?.1;
            if clip.media.title.as_ref().is_none_or(|title| title.plate.is_some()) {
                return Err("\"like\" must be a text clip".to_string());
            }
            Some(clip)
        }
        false => None,
    };
    let edit = subtitles::import(timeline, &cues, like).ok_or_else(|| format!("{} has no captions in it", path.display()))?;
    Ok((edit, cues.len()))
}

pub fn export(host: &dyn Host, args: &Args) -> Result<Value, String> {
    let path = resolve(host, args.need_text("path")?)?;
    if !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("srt")) {
        return Err("\"path\" must end in .srt".to_string());
    }
    let timeline = host.timeline();
    let track = tracks(timeline, args)?[0];
    let lines = timeline.subtitle_lines(track);
    std::fs::write(&path, subtitles::write_srt(&lines, timeline.rate())).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(json!({ "saved": path, "track": track, "lines": lines.len() }))
}
