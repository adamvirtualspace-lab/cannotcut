//! `stabilize`: takes the shake out of clips. Finding out how a camera moved takes longer than a
//! request may, so it goes on by itself on a thread, and is kept: a request waits for it a while,
//! tells how far it is when that is not enough, and the next one finds it further on or done.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use cannotcut_export::{can_steady, measured_shake, shown_frames};
use cannotcut_timeline::{Clip, ClipId, Edit, Parts, Rate, Shake, Smoothing, Steady};
use serde_json::{Value, json};

use crate::Host;
use crate::args::{Args, find};

/// How long a request waits for measuring: programs that ask give up after a minute or so.
const WAIT: Duration = Duration::from_secs(45);
/// How many clips' shake is kept.
const KEPT: usize = 32;

/// A file as it was when it was measured.
#[derive(Clone, PartialEq)]
struct File {
    path: PathBuf,
    changed: Option<SystemTime>,
}

/// Part of a file being measured, or measured.
struct Job {
    file: File,
    frames: (i64, i64),
    /// In thousandths.
    done: AtomicU32,
    found: Mutex<Option<Result<Arc<Shake>, String>>>,
    finished: Condvar,
}

static JOBS: Mutex<Vec<Arc<Job>>> = Mutex::new(Vec::new());

impl Job {
    fn result(&self) -> Option<Result<Arc<Shake>, String>> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn finish(&self, found: Result<Arc<Shake>, String>) {
        *self.found.lock().unwrap_or_else(PoisonError::into_inner) = Some(found);
        self.finished.notify_all();
    }

    /// Waits until it is done, or `until`.
    fn wait(&self, until: Instant) -> Option<Result<Arc<Shake>, String>> {
        let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        while found.is_none() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            found = self.finished.wait_timeout(found, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        found.clone()
    }
}

fn file_of(clip: &Clip, folder: Option<&Path>) -> Result<File, String> {
    let path = clip.media.file(folder).ok_or_else(|| format!("the media of \"{}\" is missing", clip.name))?;
    let changed = std::fs::metadata(&path).and_then(|facts| facts.modified()).ok();
    Ok(File { path, changed })
}

/// The job that measures all `clip` shows, if there is one.
fn job_for(file: &File, (first, last): (i64, i64)) -> Option<Arc<Job>> {
    let jobs = JOBS.lock().unwrap_or_else(PoisonError::into_inner);
    let fits = |job: &&Arc<Job>| job.file == *file && job.frames.0 <= first && job.frames.1 >= last;
    jobs.iter().rev().find(fits).cloned()
}

fn forget(job: &Arc<Job>) {
    JOBS.lock().unwrap_or_else(PoisonError::into_inner).retain(|kept| !Arc::ptr_eq(kept, job));
}

/// Starts measuring what `clip` shows, on a thread of its own.
fn start(clip: Clip, folder: Option<PathBuf>, rate: Rate, file: File) -> Result<Arc<Job>, String> {
    let job = Arc::new(Job {
        file,
        frames: shown_frames(&clip, rate),
        done: AtomicU32::new(0),
        found: Mutex::new(None),
        finished: Condvar::new(),
    });
    {
        let mut jobs = JOBS.lock().unwrap_or_else(PoisonError::into_inner);
        if jobs.len() >= KEPT
            && let Some(old) = jobs.iter().position(|job| job.result().is_some())
        {
            jobs.remove(old);
        }
        jobs.push(job.clone());
    }
    let own = job.clone();
    let started = std::thread::Builder::new().name("cannotcut-steady".to_string()).spawn(move || {
        cannotcut_media::give_way();
        let told = |share: f32| {
            own.done.store((share * 1000.0) as u32, Ordering::Relaxed);
            true
        };
        let work = || measured_shake(&clip, folder.as_deref(), rate, &told);
        // Whatever goes wrong, nobody is left waiting.
        let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
        own.finish(match found {
            Ok(Ok(Some(shake))) => Ok(shake),
            Ok(Ok(None)) | Err(_) => Err(format!("measuring \"{}\" failed", clip.name)),
            Ok(Err(error)) => Err(error),
        });
    });
    if let Err(error) = started {
        forget(&job);
        return Err(error.to_string());
    }
    Ok(job)
}

/// What a request comes to.
pub enum Asked {
    /// All is known: the edit, and what to tell of it.
    Now(Edit, Value),
    /// Something is to be measured first. The work gives an answer when that takes too long;
    /// else the request is to be carried out again.
    First(crate::Before),
}

pub fn stabilize(host: &dyn Host, args: &Args) -> Result<Asked, String> {
    let timeline = host.timeline();
    let rate = timeline.rate();
    let mut ids = args.clip_ids("clips")?;
    let mut seen = Vec::<ClipId>::new();
    ids.retain(|id| !seen.contains(id) && { seen.push(*id); true });
    let number = |name: &str, range: std::ops::RangeInclusive<f32>| -> Result<Option<f32>, String> {
        let value = args.number(name)?.map(|value| value as f32);
        match value {
            Some(value) if !range.contains(&value) => {
                Err(format!("{name} must be from {} to {}", range.start(), range.end()))
            }
            value => Ok(value),
        }
    };
    let smooth = number("smoothness", Smoothing::SMOOTHS)?;
    let most = number("most_zoom", Smoothing::MOSTS)?;
    let still = args.flag("hold_still")?;
    let parts = [args.flag("position")?, args.flag("rotation")?, args.flag("warp")?];
    if args.flag("off")?.unwrap_or(false) {
        if smooth.is_some() || most.is_some() || still.is_some() || parts.iter().any(Option::is_some) {
            return Err("\"off\" goes with nothing but \"clips\"".to_string());
        }
        for id in &ids {
            find(timeline, *id)?;
        }
        let edits = ids.iter().map(|id| Edit::SetSteady { clip: *id, steady: None }).collect();
        return Ok(Asked::Now(Edit::Many { label: "Stabilize", edits }, json!({ "stabilized": [] })));
    }
    let folder = host.folder();
    let mut edits = Vec::new();
    let mut told = Vec::new();
    let mut unknown = Vec::new();
    for id in ids {
        let (_, clip, _) = find(timeline, id)?;
        if !can_steady(clip) {
            return Err(format!("clip {} is not of a video file: only those can be stabilized", id.number()));
        }
        let frames = shown_frames(clip, rate);
        let was = clip.steady.as_ref().map_or(Smoothing::USUAL, Steady::set);
        let set = Smoothing {
            smooth: smooth.unwrap_or(was.smooth),
            most: most.unwrap_or(was.most),
            still: still.unwrap_or(was.still),
            parts: Parts {
                position: parts[0].unwrap_or(was.parts.position),
                rotation: parts[1].unwrap_or(was.parts.rotation),
                warp: parts[2].unwrap_or(was.parts.warp),
            },
        };
        if set.parts.is_none() {
            return Err("at least one of position, rotation and warp has to be on; \"off\" puts the shake back".to_string());
        }
        // One measured before bending was has to be measured again to be warped.
        let own = clip.steady.as_ref().filter(|steady| {
            steady.shake().covers(frames.0, frames.1) && (steady.shake().has_bends() || !set.parts.warp)
        });
        let shake = match own {
            Some(steady) => steady.shake().clone(),
            None => {
                let file = file_of(clip, folder.as_deref())?;
                match job_for(&file, frames).and_then(|job| Some((job.result()?, job))) {
                    Some((Ok(shake), _)) => shake,
                    Some((Err(error), job)) => {
                        // Told once; asked again, it is tried again.
                        forget(&job);
                        return Err(error);
                    }
                    None => {
                        unknown.push((clip.clone(), file));
                        continue;
                    }
                }
            }
        };
        let steady = Steady::new(shake, set);
        told.push(json!({ "clip": id.number(), "settings": described(&steady) }));
        edits.push(Edit::SetSteady { clip: id, steady: Some(steady) });
    }
    if unknown.is_empty() {
        return Ok(Asked::Now(Edit::Many { label: "Stabilize", edits }, json!({ "stabilized": told })));
    }
    let known = edits.len();
    Ok(Asked::First(Box::new(move || {
        let until = Instant::now() + WAIT;
        let count = known + unknown.len();
        for (at, (clip, file)) in unknown.into_iter().enumerate() {
            let job = match job_for(&file, shown_frames(&clip, rate)) {
                Some(job) => job,
                None => start(clip, folder.clone(), rate, file)?,
            };
            // One that failed is told of when the request is carried out again.
            if job.wait(until).is_none() {
                return Ok(Some(json!({
                    "state": "measuring",
                    "clips_measured": known + at,
                    "of": count,
                    "percent_of_this_clip": job.done.load(Ordering::Relaxed) / 10,
                    "about": "nothing has changed yet: finding out how the camera moved goes on by itself. Call stabilize again with the same arguments to go on waiting; it is applied when all is measured",
                })));
            }
        }
        Ok(None)
    })))
}

/// How a clip's shake is taken out, as told to who asks.
pub fn described(steady: &Steady) -> Value {
    let Smoothing { smooth, most, still, parts } = steady.set();
    json!({
        "position": parts.position,
        "rotation": parts.rotation,
        "warp": parts.warp,
        "smoothness": smooth,
        "most_zoom": most,
        "hold_still": still,
        "zoom": steady.zoom(),
        "some_shake_stays_for_want_of_zoom": steady.wants_zoom(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measuring_is_waited_for_only_so_long() {
        let job = Job {
            file: File { path: PathBuf::new(), changed: None },
            frames: (0, 10),
            done: AtomicU32::new(0),
            found: Mutex::new(None),
            finished: Condvar::new(),
        };
        let soon = Instant::now() + Duration::from_millis(50);
        assert!(job.wait(soon).is_none());
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                job.finish(Err("no".to_string()));
            });
            assert!(job.wait(Instant::now() + Duration::from_secs(20)).is_some());
        });
    }
}
