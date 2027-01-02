//! Finding out how a clip's camera shook, for taking it out (see `cannotcut_timeline::Steady`).

use std::path::Path;
use std::sync::Arc;

use cannotcut_timeline::{BENDS, Bend, Clip, Move, Rate, Shake};

/// Seconds measured before and after the part a clip shows, so that it can be trimmed longer.
const SPARE: f64 = 1.0;

/// Whether a clip has a camera's pictures, which can be held steady.
pub fn can_steady(clip: &Clip) -> bool {
    clip.media.title.is_none() && clip.media.project.is_none() && clip.media.path().is_some() && !clip.media.is_photo()
}

/// The first and last frame of its media that `clip` shows, on a timeline at `rate`.
pub fn shown_frames(clip: &Clip, rate: Rate) -> (i64, i64) {
    let first = clip.media_frame(0, rate).max(0);
    (first, clip.media_frame(clip.duration - 1, rate).max(first))
}

/// Measures the part of its media `clip` shows, and a little round it. `told` is told how far it
/// is, 0 to 1, and says whether to go on; None when it did not.
pub fn measured_shake(
    clip: &Clip,
    folder: Option<&Path>,
    rate: Rate,
    told: &dyn Fn(f32) -> bool,
) -> Result<Option<Arc<Shake>>, String> {
    let path = clip.media.file(folder).filter(|_| can_steady(clip));
    let path = path.ok_or_else(|| format!("the media of \"{}\" is missing", clip.name))?;
    let (first, last) = shown_frames(clip, rate);
    let spare = (SPARE * clip.media.rate.as_f64()).ceil() as i64;
    let first = (first - spare).max(0);
    let end = clip.media.available.map_or(i64::MAX, |available| available.duration - 1);
    let last = (last + spare).min(end).max(first);
    let measured = cannotcut_media::measure_shake(&path, first..=last, BENDS, told)
        .map_err(|error| format!("{}: {error}", clip.name))?;
    let Some(measured) = measured else {
        return Ok(None);
    };
    if measured.moves.is_empty() {
        return Err(format!("\"{}\" is too short to stabilize", clip.name));
    }
    let moves: Vec<Move> =
        measured.moves.iter().map(|[x, y, turn, grow]| Move { x: *x, y: *y, turn: *turn, grow: *grow }).collect();
    let bends: Vec<Bend> = measured.bends.iter().filter_map(|bend| bend.as_slice().try_into().ok()).collect();
    Ok(Some(Arc::new(Shake::new(first, &moves, &bends, clip.media.rate, measured.size))))
}
