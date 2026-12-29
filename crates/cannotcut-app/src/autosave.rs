//! Keeps unsaved work safe: every so often it is written to a file of its own in the settings
//! folder, never over the project. While there is unsaved work a note says which files hold it;
//! the note is held open, so one nobody holds was left by a cannotcut that did not end as it
//! should, and what it names is offered at the next start.

use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cannotcut_timeline::{Error, Timeline};
use serde_json::{Value, json};

use super::media_panel::local_time;

/// How often unsaved work is written.
pub const EVERY: Duration = Duration::from_secs(60);
/// How many autosaves of a project are kept.
const MOST: usize = 10;
/// Under a project's own metadata in an autosave: the project's file.
const FROM: &str = "autosaved_from";
const OWN: &str = "cannotcut";

/// A project with changes that are in no file.
#[derive(Clone)]
pub struct Unsaved {
    /// Its file, if it has one, which its relative paths start from.
    pub path: Option<PathBuf>,
    pub name: String,
    pub timeline: Timeline,
}

/// Work written down, as a note has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub file: PathBuf,
    pub name: String,
    pub at: SystemTime,
    /// The project's file.
    path: Option<PathBuf>,
}

impl Kept {
    /// When, for people: `14:32`, with the day when that is not today.
    pub fn when(&self) -> String {
        let ([year, month, day], [hour, minute, _]) = local_time(self.at);
        let (today, _) = local_time(SystemTime::now());
        if today == [year, month, day] {
            format!("{hour:02}:{minute:02}")
        } else {
            format!("{hour:02}:{minute:02} on {year}-{month:02}-{day:02}")
        }
    }

    /// Whether the project's file was saved after it, so that it holds nothing new.
    fn is_outdated(&self) -> bool {
        let saved = self.path.as_ref().and_then(|path| fs::metadata(path).ok()?.modified().ok());
        saved.is_some_and(|saved| saved > self.at)
    }
}

pub struct Autosave {
    folder: Option<PathBuf>,
    note: Option<(PathBuf, File)>,
    /// What was written last.
    last: Vec<Timeline>,
    writing: bool,
    /// Counts up whenever what is being written stops mattering.
    round: u64,
}

/// Unsaved work to write, on a thread of its own.
pub struct Job {
    folder: PathBuf,
    work: Vec<Unsaved>,
    pub round: u64,
}

impl Autosave {
    /// Keeps its files in `folder`; without one it does nothing.
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self { folder, note: None, last: Vec::new(), writing: false, round: 0 }
    }

    /// Whether `file` is one of its own.
    pub fn holds(&self, file: &Path) -> bool {
        self.folder.as_deref().is_some_and(|folder| file.parent() == Some(folder))
    }

    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// What to write of the work there is now: nothing while the last is being written, or when
    /// nothing changed since.
    pub fn due(&mut self, work: Vec<Unsaved>) -> Option<Job> {
        if work.is_empty() {
            self.clear();
            return None;
        }
        let same = self.last.len() == work.len()
            && self.last.iter().zip(&work).all(|(last, now)| last.same_as(&now.timeline));
        if self.writing || same {
            return None;
        }
        let folder = self.folder.clone()?;
        self.writing = true;
        self.last = work.iter().map(|work| work.timeline.clone()).collect();
        Some(Job { folder, work, round: self.round })
    }

    /// Notes down what was written, for the next start should this one not end well.
    pub fn written(&mut self, round: u64, kept: Result<Vec<Kept>, String>) -> Result<(), String> {
        self.writing = false;
        if round != self.round {
            return Ok(());
        }
        let noted = kept.and_then(|kept| self.note_down(&kept).map_err(|error| error.to_string()));
        if noted.is_err() {
            // Tried again next time.
            self.last.clear();
        }
        noted
    }

    fn note_down(&mut self, kept: &[Kept]) -> std::io::Result<()> {
        let Some(folder) = &self.folder else {
            return Ok(());
        };
        if self.note.is_none() {
            let notes = notes(folder);
            fs::create_dir_all(&notes)?;
            let path = notes.join(format!("{}.json", cannotcut_control::random_token()));
            let file = File::options().read(true).write(true).create_new(true).open(&path)?;
            file.lock()?;
            self.note = Some((path, file));
        }
        let Some((_, file)) = &mut self.note else {
            return Ok(());
        };
        let list: Vec<Value> = kept
            .iter()
            .map(|kept| {
                let at = kept.at.duration_since(UNIX_EPOCH).map_or(0, |at| at.as_secs());
                json!({ "file": kept.file, "name": kept.name, "at": at, "path": kept.path })
            })
            .collect();
        file.seek(SeekFrom::Start(0))?;
        file.set_len(0)?;
        file.write_all(Value::Array(list).to_string().as_bytes())?;
        file.flush()
    }

    /// All is saved, or was given up: nothing is to be offered at the next start. The files stay.
    pub fn clear(&mut self) {
        self.round += 1;
        self.last.clear();
        if let Some((path, file)) = self.note.take() {
            drop(file);
            let _ = fs::remove_file(path);
        }
    }
}

fn notes(folder: &Path) -> PathBuf {
    folder.join("open")
}

impl Job {
    /// Writes the work, and takes away the oldest autosaves of the same projects beyond the most
    /// that are kept.
    pub fn run(self) -> Result<Vec<Kept>, String> {
        fs::create_dir_all(&self.folder).map_err(|error| format!("autosave: {error}"))?;
        let at = SystemTime::now();
        let ([year, month, day], [hour, minute, second]) = local_time(at);
        let mut done = Vec::new();
        for work in self.work {
            let start = start_of(&work);
            let file = self
                .folder
                .join(format!("{start}{year}-{month:02}-{day:02} {hour:02}.{minute:02}.{second:02}.otio"));
            let folder = work.path.as_deref().and_then(Path::parent);
            let mut timeline = match folder {
                Some(folder) => work.timeline.anchored(folder),
                None => work.timeline,
            };
            if let Some(path) = &work.path {
                let own = timeline.metadata.entry(OWN).or_insert_with(|| json!({}));
                own[FROM] = json!(path);
            }
            timeline.save(&file).map_err(|error: Error| format!("autosave: {error}"))?;
            keep_newest(&self.folder, &start);
            done.push(Kept { file, name: work.name, at, path: work.path });
        }
        Ok(done)
    }
}

/// What the names of a project's autosaves start with: its name, and a mark that sets it apart
/// from others by that name.
fn start_of(work: &Unsaved) -> String {
    let name: String = work
        .name
        .chars()
        .filter(|letter| !letter.is_control() && !"<>:\"/\\|?*".contains(*letter))
        .take(60)
        .collect();
    let mut mark = DefaultHasher::new();
    work.path.hash(&mut mark);
    format!("{} #{:04x} ", name.trim(), mark.finish() & 0xffff)
}

fn keep_newest(folder: &Path, start: &str) {
    let Ok(files) = fs::read_dir(folder) else {
        return;
    };
    let mut own: Vec<PathBuf> = files
        .flatten()
        .map(|file| file.path())
        .filter(|path| {
            path.extension().is_some_and(|ending| ending == "otio")
                && path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(start))
        })
        .collect();
    // Their names have the time in them.
    own.sort();
    let over = own.len().saturating_sub(MOST);
    for old in &own[..over] {
        let _ = fs::remove_file(old);
    }
}

/// Takes from an autosave which project it is of: its file, when it had one.
pub fn take_origin(timeline: &mut Timeline) -> Option<PathBuf> {
    let own = timeline.metadata.get_mut(OWN)?.as_object_mut()?;
    let from = own.remove(FROM)?;
    if own.is_empty() {
        timeline.metadata.remove(OWN);
    }
    from.as_str().map(PathBuf::from)
}

/// Work left behind by a cannotcut that did not end as it should, the latest first. It is offered
/// once: its notes are taken away, the autosaves stay.
pub fn left_behind(folder: &Path) -> Vec<Kept> {
    let mut found = Vec::new();
    for note in fs::read_dir(notes(folder)).into_iter().flatten().flatten() {
        let path = note.path();
        let Ok(mut file) = File::options().read(true).write(true).open(&path) else {
            continue;
        };
        // Held: that one is still at work.
        if file.try_lock().is_err() {
            continue;
        }
        let mut text = String::new();
        let _ = file.read_to_string(&mut text);
        drop(file);
        let _ = fs::remove_file(&path);
        let list: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
        found.extend(list.iter().filter_map(|kept| {
            let path = |key: &str| kept.get(key).and_then(Value::as_str).map(PathBuf::from);
            Some(Kept {
                file: path("file")?,
                name: kept.get("name")?.as_str()?.to_string(),
                at: UNIX_EPOCH + Duration::from_secs(kept.get("at")?.as_u64()?),
                path: path("path"),
            })
        }));
    }
    found.retain(|kept| kept.file.is_file() && !kept.is_outdated());
    found.sort_by_key(|kept| std::cmp::Reverse(kept.at));
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use cannotcut_timeline::Rate;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("cannotcut-autosave-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn work(path: Option<PathBuf>, name: &str) -> Unsaved {
        Unsaved { path, name: name.to_string(), timeline: Timeline::new(name, Rate::new(25, 1)) }
    }

    #[test]
    fn work_is_offered_again_only_after_a_crash() {
        let folder = Folder::new("crash");
        let mut autosave = Autosave::new(Some(folder.0.clone()));
        let film = folder.0.join("films").join("film.otio");
        let job = autosave.due(vec![work(Some(film.clone()), "film")]).unwrap();
        // Not twice at once.
        assert!(autosave.due(vec![work(None, "other")]).is_none());
        let round = job.round;
        let kept = job.run().unwrap();
        autosave.written(round, Ok(kept.clone())).unwrap();
        assert!(autosave.due(vec![work(Some(film.clone()), "film")]).is_none());
        // While it runs, a second cannotcut leaves it alone.
        assert_eq!(left_behind(&folder.0), []);
        // It dies: the note stays, held by no one.
        drop(autosave.note.take());
        let found = left_behind(&folder.0);
        assert_eq!(found.len(), 1);
        assert_eq!((&found[0].file, &found[0].name), (&kept[0].file, &kept[0].name));
        let mut timeline = Timeline::load(&found[0].file).unwrap();
        assert_eq!(take_origin(&mut timeline), Some(film));
        assert!(timeline.same_as(&work(None, "film").timeline));
        assert_eq!(left_behind(&folder.0), []);
    }

    #[test]
    fn work_saved_or_given_up_is_not_offered() {
        let folder = Folder::new("saved");
        let mut autosave = Autosave::new(Some(folder.0.clone()));
        let job = autosave.due(vec![work(None, "film")]).unwrap();
        let round = job.round;
        let kept = job.run().unwrap();
        autosave.written(round, Ok(kept.clone())).unwrap();
        autosave.clear();
        assert_eq!(left_behind(&folder.0), []);
        // What was still being written then does not bring it back.
        autosave.written(round, Ok(kept.clone())).unwrap();
        assert!(autosave.note.is_none());
        assert!(kept[0].file.is_file());
    }

    #[test]
    fn only_the_newest_of_each_project_are_kept() {
        let folder = Folder::new("newest");
        let start = start_of(&work(None, "film"));
        for minute in 0..15 {
            fs::write(folder.0.join(format!("{start}2026-01-01 10.{minute:02}.00.otio")), "").unwrap();
        }
        let other = folder.0.join(format!("{}2025.otio", start_of(&work(Some("a.otio".into()), "film"))));
        fs::write(&other, "").unwrap();
        keep_newest(&folder.0, &start);
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), MOST + 1);
        assert!(other.is_file());
        assert!(!folder.0.join(format!("{start}2026-01-01 10.04.00.otio")).exists());
        assert!(folder.0.join(format!("{start}2026-01-01 10.05.00.otio")).exists());
    }
}
