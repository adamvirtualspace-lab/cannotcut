//! The tools that listen: how loud things are, where nobody speaks, and what follows from it.

use cannotcut_audio::{Heard, Looking, find_pauses, matched, measure_sound, usual_loudness};
use cannotcut_timeline::{Dips, Edit, Timeline};
use serde_json::{Value, json};

use crate::Host;
use crate::args::{Args, find};

/// What is to be listened to, and from which frame to which.
fn heard(timeline: &Timeline, args: &Args) -> Result<(Heard, i64, i64), String> {
    let (heard, first, last) = match (args.has("clip"), args.index("track")?) {
        (true, Some(_)) => return Err("give \"clip\" or \"track\", not both".to_string()),
        (true, None) => {
            let (_, clip, start) = find(timeline, args.clip_id()?)?;
            (Heard::Clip(clip.id), start, start + clip.duration)
        }
        (false, Some(track)) => {
            let found = timeline.track(track).ok_or_else(|| format!("there is no track {track}"))?;
            (Heard::Track(track), 0, found.duration())
        }
        (false, None) => (Heard::All, 0, timeline.duration()),
    };
    let from = args.int("from")?.unwrap_or(first).clamp(first, last);
    let to = args.int("to")?.unwrap_or(last).clamp(first, last);
    if to <= from {
        return Err("there is nothing between \"from\" and \"to\"".to_string());
    }
    Ok((heard, from, to))
}

type Work = Box<dyn FnOnce() -> Result<Value, String> + Send>;

pub fn measure(host: &dyn Host, args: &Args) -> Result<Work, String> {
    let (heard, from, to) = heard(host.timeline(), args)?;
    let every = args.number("every")?.filter(|every| *every > 0.0);
    let (timeline, folder) = (host.timeline().clone(), host.folder());
    Ok(Box::new(move || {
        let found = measure_sound(&timeline, folder, heard, from, to, every);
        let mut answer = json!({
            "from": from,
            "to": to,
            "lufs": found.lufs,
            "peak_db": found.peak,
            "samples_over_0_db": found.over,
        });
        if found.over > 0 {
            answer["over_at_frames"] = json!(found.over_at);
        }
        if every.is_some() {
            answer["every"] = json!(found.every);
        }
        if let Some(problem) = found.problem {
            answer["problem"] = json!(problem);
        }
        Ok(answer)
    }))
}

pub fn silences(host: &dyn Host, args: &Args) -> Result<Work, String> {
    let (heard, from, to) = heard(host.timeline(), args)?;
    let looking = Looking {
        quieter_than: args.number("quieter_than")?.map(|level| level as f32),
        at_least: args.number("at_least")?.unwrap_or(0.25).max(0.02),
        leave: args.number("leave")?.unwrap_or(0.12).max(0.0),
    };
    let (timeline, folder) = (host.timeline().clone(), host.folder());
    Ok(Box::new(move || {
        let found = find_pauses(&timeline, folder, heard, from, to, looking);
        let gone: i64 = found.pauses.iter().filter_map(|pause| pause.remove).map(|(from, to)| to - from).sum();
        let mut answer = json!({
            "quieter_than_db": found.quieter_than,
            "count": found.pauses.len(),
            "frames_that_could_go": gone,
            "columns": ["start", "end", "level_db", "remove"],
            "pauses": found.pauses.iter().map(|pause| json!([
                pause.start, pause.end, (pause.level * 10.0).round() / 10.0, pause.remove,
            ])).collect::<Vec<_>>(),
        });
        if let Some(problem) = found.problem {
            answer["problem"] = json!(problem);
        }
        Ok(answer)
    }))
}

/// The edit that makes clips as loud as asked, and how many it changes.
pub fn match_loudness(host: &dyn Host, args: &Args) -> Result<(Edit, usize), String> {
    let timeline = host.timeline();
    let clips = args.clip_ids("clips")?;
    let target = args.number("lufs")?;
    if target.is_some_and(|target| !(-60.0..=-5.0).contains(&target)) {
        return Err("lufs must be from -60 to -5".to_string());
    }
    let mut edits = Vec::new();
    for id in &clips {
        let (track, ..) = find(timeline, *id)?;
        let target = target
            .or_else(|| usual_loudness(timeline, host.folder(), track, &clips))
            .ok_or("there are no other clips with sound on the track to go by: give \"lufs\"")?;
        let edit = matched(timeline, host.folder(), *id, target)
            .ok_or_else(|| format!("clip {} has nothing to hear", id.number()))?;
        edits.push(edit);
    }
    let count = edits.len();
    Ok((Edit::Many { label: "Match loudness", edits }, count))
}

pub fn dip(host: &dyn Host, args: &Args) -> Result<Edit, String> {
    let timeline = host.timeline();
    let (own, clip, _) = find(timeline, args.clip_id()?)?;
    if args.flag("remove")?.unwrap_or(false) {
        return cannotcut_audio::undipped(clip).ok_or("that clip was not turned down under a voice".to_string());
    }
    let before = clip.dips.clone().unwrap_or(Dips::USUAL);
    let voice = match args.index("voice_track")? {
        Some(track) => track,
        None if clip.dips.is_some() => before.voice,
        None => return Err("\"voice_track\" is needed".to_string()),
    };
    if voice == own || timeline.track(voice).is_none() {
        return Err("\"voice_track\" must be another track of the project".to_string());
    }
    let number = |name: &str, usual: f64, least: f64, most: f64| -> Result<f64, String> {
        let value = args.number(name)?.unwrap_or(usual);
        if (least..=most).contains(&value) { Ok(value) } else { Err(format!("{name} must be from {least} to {most}")) }
    };
    let dips = Dips {
        voice,
        under: number("under", f64::from(before.under), 0.0, 4.0)? as f32,
        between: number("between", f64::from(before.between), 0.0, 4.0)? as f32,
        pause: number("pause", before.pause, 0.2, 30.0)?,
        change: number("change", before.change, 0.05, 5.0)?,
        made: Vec::new(),
    };
    cannotcut_audio::dipped(timeline, host.folder(), clip.id, &dips)
        .ok_or_else(|| "nobody is heard on that track while the clip plays".to_string())
}
