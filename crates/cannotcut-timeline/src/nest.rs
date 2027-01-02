//! Projects used as clips in other projects.
//!
//! A nested project is a kind of media, kept one of two ways. A linked one is another project's
//! file, which is loaded together with the project that uses it, so changes to it show up
//! wherever it is used. One kept inside the project (a compound clip) is written into the
//! project's own file and belongs to its clip alone. What plays at a frame is found by looking
//! through nested clips down to a media file:
//! [`Timeline::shot_at`] for the picture and [`Timeline::sounds`] for the sound.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::Error;
use crate::model::{
    Clip, ClipId, FrameRange, Item, Media, Rate, Timeline, Track, TrackKind, Soften, Vocals, VolumeProperty,
};
use crate::transform::{Framing, Transform};
use crate::animate::Pose;
use crate::highlight::Highlight;
use crate::title::Title;
use crate::style::{Aim, Drawn, Shadow};
use crate::transition::{Phase, Reveal};

/// The extension of project files, which a clip's media can be.
pub(crate) const PROJECT_EXTENSION: &str = "otio";

/// A project as the media of a clip.
#[derive(Clone, Debug, PartialEq)]
pub struct Nested {
    pub timeline: Timeline,
    /// The project's file, as an absolute path; None for one kept inside the project that uses
    /// it.
    pub path: Option<PathBuf>,
    /// The folder of the project's file, where the relative media paths inside it start; None
    /// for one kept inside another project, whose paths start where that project's do.
    pub folder: Option<PathBuf>,
}

impl Nested {
    /// Loads the project at `path` with every project it uses in turn.
    pub fn load(path: &Path) -> Result<Arc<Self>, Error> {
        Loader::default().load(path).map_err(Failure::into_error)
    }

    /// A linked project, from its file at `path` (absolute).
    pub fn linked(timeline: Timeline, path: PathBuf) -> Self {
        let folder = path.parent().map(Path::to_path_buf);
        Self {
            timeline,
            path: Some(path),
            folder,
        }
    }

    /// A project kept inside the one that uses it.
    pub fn inside(timeline: Timeline) -> Self {
        Self {
            timeline,
            path: None,
            folder: None,
        }
    }

    /// Whether the project at `path` is this one or is used anywhere inside it. A project
    /// cannot be put into one that it holds.
    pub fn holds(&self, path: &Path) -> bool {
        let Ok(path) = fs::canonicalize(path) else {
            return false;
        };
        let folder = self.folder.clone().unwrap_or_default();
        self.path.as_ref() == Some(&path) || self.timeline.uses(&path, &folder)
    }
}

impl Media {
    /// Another project, loaded, as media.
    pub fn from_project(path: &Path, nested: Arc<Nested>) -> Self {
        let mut media = Self::from_path(path, nested.timeline.rate(), 0);
        media.adopt(nested);
        media
    }

    /// A project kept inside the one whose clip plays it: a compound clip's media.
    pub fn inside(timeline: Timeline) -> Self {
        let mut media = Self {
            target: None,
            rate: timeline.rate(),
            available: None,
            name: String::new(),
            metadata: serde_json::Map::new(),
            project: None,
            title: None,
        };
        media.adopt(Arc::new(Nested::inside(timeline)));
        media
    }

    /// Whether this is a project rather than a media file. A linked project's `project` is None
    /// when its file could not be loaded.
    pub fn is_project(&self) -> bool {
        self.project.is_some()
            || self.path().is_some_and(|path| {
                path.extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case(PROJECT_EXTENSION))
            })
    }

    /// Whether this is a project kept inside the one that uses it, rather than a file.
    pub fn is_inside(&self) -> bool {
        self.project.as_ref().is_some_and(|nested| nested.path.is_none())
    }

    /// The media file's path, joined to `folder` when it is relative. None when the media is
    /// missing, and for a project, which is not a file a decoder can open.
    pub fn file(&self, folder: Option<&Path>) -> Option<PathBuf> {
        if self.is_project() {
            return None;
        }
        let path = self.path()?;
        Some(match folder {
            Some(folder) if path.is_relative() => folder.join(path),
            _ => path,
        })
    }

    /// Takes on a freshly loaded project: its rate and length are what the file holds now,
    /// whatever they were when the project using it was saved.
    fn adopt(&mut self, nested: Arc<Nested>) {
        self.rate = nested.timeline.rate();
        self.available = Some(FrameRange {
            start: 0,
            duration: nested.timeline.duration(),
        });
        self.project = Some(nested);
    }
}

/// Loads projects and the projects they use, each file once.
#[derive(Default)]
struct Loader {
    loaded: HashMap<PathBuf, Arc<Nested>>,
    /// The projects being loaded, outermost first: one of them showing up again is a loop.
    opening: Vec<PathBuf>,
}

/// Why a project did not load.
enum Failure {
    /// It uses itself, directly or through others. The whole load is refused.
    Loop(Error),
    /// It could not be read. Inside another project, it plays as missing media.
    Unreadable(Error),
}

impl Failure {
    fn into_error(self) -> Error {
        match self {
            Self::Loop(error) | Self::Unreadable(error) => error,
        }
    }
}

impl Loader {
    fn load(&mut self, path: &Path) -> Result<Arc<Nested>, Failure> {
        let path = fs::canonicalize(path)
            .map_err(|error| Failure::Unreadable(Error::new("open project", error)))?;
        if let Some(loaded) = self.loaded.get(&path) {
            return Ok(loaded.clone());
        }
        if let Some(first) = self.opening.iter().position(|opening| *opening == path) {
            let chain: Vec<String> = self.opening[first..]
                .iter()
                .chain([&path])
                .map(|path| file_name(path))
                .collect();
            return Err(Failure::Loop(Error(format!(
                "projects use each other in a loop: {}",
                chain.join(" uses ")
            ))));
        }
        let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let text = fs::read_to_string(&path)
            .map_err(|error| Failure::Unreadable(Error::new("read project", error)))?;
        let mut timeline = Timeline::from_otio(&text).map_err(|error| {
            Failure::Unreadable(Error(format!("{}: {error}", file_name(&path))))
        })?;
        self.opening.push(path.clone());
        let resolved = self.resolve(&mut timeline, &folder);
        self.opening.pop();
        resolved.map_err(Failure::Loop)?;
        let nested = Arc::new(Nested::linked(timeline, path.clone()));
        self.loaded.insert(path, nested.clone());
        Ok(nested)
    }

    /// Loads the projects `timeline` uses as media, looking inside the projects kept within it
    /// too. One that cannot be read stays unloaded and plays as missing media, as a missing
    /// video file does; a loop is refused.
    fn resolve(&mut self, timeline: &mut Timeline, folder: &Path) -> Result<(), Error> {
        for asset in &mut timeline.assets {
            if let Some(path) = asset.media.path().filter(|_| asset.media.is_project()) {
                // Only at hand, it is no part of the film: even one that uses this project does
                // no harm there, and is just not loaded.
                match self.load(&folder.join(path)) {
                    Ok(nested) => Arc::make_mut(&mut asset.media).adopt(nested),
                    Err(_) => Arc::make_mut(&mut asset.media).project = None,
                }
            }
        }
        for track in &mut timeline.tracks {
            if !track.clips().any(|(_, clip)| clip.media.is_project()) {
                continue;
            }
            for item in &mut Arc::make_mut(track).items {
                let Item::Clip(clip) = item else {
                    continue;
                };
                if clip.media.is_inside() {
                    let media = Arc::make_mut(&mut clip.media);
                    let nested = media.project.as_mut().expect("a project kept inside");
                    // Its paths start where this timeline's do.
                    self.resolve(&mut Arc::make_mut(nested).timeline, folder)?;
                    continue;
                }
                let Some(path) = clip.media.path().filter(|_| clip.media.is_project()) else {
                    continue;
                };
                // Joining keeps an absolute path as it is.
                match self.load(&folder.join(path)) {
                    Ok(nested) => Arc::make_mut(&mut clip.media).adopt(nested),
                    Err(Failure::Loop(error)) => return Err(error),
                    Err(Failure::Unreadable(_)) => Arc::make_mut(&mut clip.media).project = None,
                }
            }
        }
        Ok(())
    }
}

/// Projects loaded afresh from their files, to put in place of older copies once one of them has
/// been saved: see [`Timeline::adopt_projects`].
pub struct Projects(HashMap<PathBuf, Arc<Nested>>);

impl Projects {
    /// Loads again, from their files, every project `timeline` uses, however deep. `folder` is
    /// where its relative paths start.
    pub fn load(timeline: &Timeline, folder: &Path) -> Result<Self, Error> {
        let mut loader = Loader::default();
        loader.resolve(&mut timeline.clone(), folder)?;
        Ok(Self(loader.loaded))
    }
}

impl Timeline {
    /// Puts the fresh copies in place of the projects the timeline's clips play; a project that
    /// is gone from disk plays as missing media from now on. `folder` is where the timeline's
    /// relative paths start.
    pub fn adopt_projects(&mut self, projects: &Projects, folder: &Path) {
        self.adopt_projects_with(projects, folder, &mut HashMap::new());
    }

    /// The same, with the paths made canonical so far, which saves asking the disk again for
    /// every earlier state of a timeline. Whether anything changed.
    pub(crate) fn adopt_projects_with(
        &mut self,
        projects: &Projects,
        folder: &Path,
        canonical: &mut HashMap<PathBuf, Option<PathBuf>>,
    ) -> bool {
        let mut changed = false;
        for asset in &mut self.assets {
            changed |= adopt_fresh(&mut asset.media, projects, folder, canonical);
        }
        for track in &mut self.tracks {
            if !track.clips().any(|(_, clip)| clip.media.is_project()) {
                continue;
            }
            // Worked on a copy, so that a track with nothing to take up stays shared.
            let mut fresh = Track::clone(track);
            let mut fresh_changed = false;
            for item in &mut fresh.items {
                if let Item::Clip(clip) = item {
                    fresh_changed |= clip.adopt_projects(projects, folder, canonical);
                }
            }
            if fresh_changed {
                *track = Arc::new(fresh);
                changed = true;
            }
        }
        changed
    }
}

impl Timeline {
    /// Makes every relative media path absolute, starting at `folder`: for a timeline that is
    /// to be saved in a file somewhere else. Projects kept inside are gone through too.
    pub fn make_paths_absolute(&mut self, folder: &Path) {
        let relative = |clip: &Clip| {
            clip.media.is_inside() || clip.media.path().is_some_and(|path| path.is_relative())
        };
        for asset in &mut self.assets {
            if let Some(path) = asset.media.path().filter(|path| path.is_relative()) {
                let target = Media::target_for(&folder.join(path));
                Arc::make_mut(&mut asset.media).target = Some(target);
            }
        }
        for track in &mut self.tracks {
            if !track.clips().any(|(_, clip)| relative(clip)) {
                continue;
            }
            for item in &mut Arc::make_mut(track).items {
                let Item::Clip(clip) = item else {
                    continue;
                };
                if clip.media.is_inside() {
                    let media = Arc::make_mut(&mut clip.media);
                    let nested = media.project.as_mut().expect("a project kept inside");
                    Arc::make_mut(nested).timeline.make_paths_absolute(folder);
                } else if let Some(path) = clip.media.path().filter(|path| path.is_relative()) {
                    let target = Media::target_for(&folder.join(path));
                    Arc::make_mut(&mut clip.media).target = Some(target);
                }
            }
        }
    }
}

impl Clip {
    /// Puts the fresh copy in place of the project the clip plays, or takes fresh copies up in
    /// the project it keeps inside. Whether anything changed.
    fn adopt_projects(
        &mut self,
        projects: &Projects,
        folder: &Path,
        canonical: &mut HashMap<PathBuf, Option<PathBuf>>,
    ) -> bool {
        if self.media.is_inside() {
            let nested = self.media.project.as_ref().expect("a project kept inside");
            let mut inner = nested.timeline.clone();
            // Its paths start where this timeline's do.
            if !inner.adopt_projects_with(projects, folder, canonical) {
                return false;
            }
            Arc::make_mut(&mut self.media).adopt(Arc::new(Nested::inside(inner)));
            return true;
        }
        adopt_fresh(&mut self.media, projects, folder, canonical)
    }
}

/// Puts the fresh copy in place of the linked project `media` is, if it is one. Whether
/// anything changed.
fn adopt_fresh(
    media: &mut Arc<Media>,
    projects: &Projects,
    folder: &Path,
    canonical: &mut HashMap<PathBuf, Option<PathBuf>>,
) -> bool {
    let Some(path) = media.path().filter(|_| media.is_project()) else {
        return false;
    };
    let path = folder.join(path);
    let path = canonical
        .entry(path.clone())
        .or_insert_with(|| fs::canonicalize(&path).ok());
    let fresh = path.as_ref().and_then(|path| projects.0.get(path));
    let current = media.project.as_ref();
    match fresh {
        // Already the fresh copy: nothing to change, nothing to copy.
        Some(fresh) if current.is_some_and(|old| Arc::ptr_eq(old, fresh)) => false,
        Some(fresh) => {
            Arc::make_mut(media).adopt(fresh.clone());
            true
        }
        None if current.is_none() => false,
        None => {
            Arc::make_mut(media).project = None;
            true
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into())
}

impl Timeline {
    /// Loads the project at `path`, and every project it uses as media.
    pub fn load(path: &Path) -> Result<Self, Error> {
        let nested = Nested::load(path)?;
        // Once the loader is gone nothing else holds the outermost project, so it can be taken
        // out whole.
        Ok(Arc::try_unwrap(nested)
            .map(|nested| nested.timeline)
            .unwrap_or_else(|shared| shared.timeline.clone()))
    }

    /// The timeline with its relative paths, which start from `folder`, made full ones, so that
    /// its file can go in another folder.
    pub fn anchored(&self, folder: &Path) -> Self {
        let mut anchored = self.clone();
        anchored.anchor(folder, &mut HashMap::new());
        anchored
    }

    /// The same, in place. `done` has the tracks anchored so far, by the address each had, with
    /// the track it was to keep that address taken: earlier states share theirs.
    pub(crate) fn anchor(&mut self, folder: &Path, done: &mut HashMap<*const Track, (Arc<Track>, Arc<Track>)>) {
        fn media(media: &Arc<Media>, folder: &Path) -> Option<Arc<Media>> {
            if media.is_inside() {
                let nested = media.project.as_ref()?;
                let inner = nested.timeline.anchored(folder);
                return (!inner.same_as(&nested.timeline))
                    .then(|| Arc::new(Media { project: Some(Arc::new(Nested::inside(inner))), ..Media::clone(media) }));
            }
            let path = media.path().filter(|path| path.is_relative() && !path.has_root())?;
            Some(Arc::new(Media { target: Some(Media::target_for(&folder.join(path))), ..Media::clone(media) }))
        }
        for asset in &mut self.assets {
            if let Some(full) = media(&asset.media, folder) {
                asset.media = full;
            }
        }
        for track in &mut self.tracks {
            if let Some((_, anchored)) = done.get(&Arc::as_ptr(track)) {
                *track = anchored.clone();
                continue;
            }
            let was = track.clone();
            let full: Vec<Option<Arc<Media>>> = track
                .items()
                .iter()
                .map(|item| match item {
                    Item::Clip(clip) => media(&clip.media, folder),
                    Item::Gap(_) => None,
                })
                .collect();
            if full.iter().any(Option::is_some) {
                for (item, full) in Arc::make_mut(track).items.iter_mut().zip(full) {
                    if let (Item::Clip(clip), Some(full)) = (item, full) {
                        clip.media = full;
                    }
                }
            }
            done.insert(Arc::as_ptr(&was), (was, track.clone()));
        }
    }

    /// Whether the project file at `path` (made canonical) is used in this timeline, or in a
    /// project it uses. `folder` is where this timeline's relative paths start.
    fn uses(&self, path: &Path, folder: &Path) -> bool {
        self.tracks().flat_map(|track| track.clips()).any(|(_, clip)| {
            let media = &clip.media;
            let target = media.path().map(|target| folder.join(target));
            let is_it = target
                .and_then(|target| fs::canonicalize(target).ok())
                .is_some_and(|target| target == path);
            is_it
                || media.project.as_ref().is_some_and(|nested| {
                    // One kept inside starts its paths where this timeline does.
                    let inner_folder = nested.folder.as_deref().unwrap_or(folder);
                    nested.timeline.uses(path, inner_folder)
                })
        })
    }

    /// The picture on top at `frame`, looked for through nested projects down to a media file.
    /// None where nothing plays, including a part of a nested project where nothing plays.
    pub fn shot_at(&self, frame: i64) -> Option<Shot<'_>> {
        self.shots_at(frame).pop()
    }

    /// Every picture at `frame`, the bottom one first: one for each video track with a clip
    /// there, and as many as a nested project has for a clip that plays one, each placed by its
    /// clip's transform within those of the clips it is seen through.
    pub fn shots_at(&self, frame: i64) -> Vec<Shot<'_>> {
        let mut shots = Vec::new();
        for (clip, offset, phase) in self.pictures_at(frame) {
            shots_through(clip, offset, self, frame, phase, &mut shots);
        }
        shots
    }

    /// The first clip with a media file, the main track's first, then in track order, looking
    /// into nested projects: the one a film takes its shape from. A photo only counts where
    /// there is nothing else.
    pub fn first_shot(&self) -> Option<Shot<'_>> {
        self.first_shot_of(false).or_else(|| self.first_shot_of(true))
    }

    /// As [`first_shot`](Self::first_shot), photos counting or not.
    pub(crate) fn first_shot_of(&self, photos: bool) -> Option<Shot<'_>> {
        let main = self.main_track().and_then(|main| self.track(main));
        main.into_iter()
            .chain(self.tracks())
            // A clip on an audio track is heard, not seen.
            .filter(|track| track.kind == TrackKind::Video)
            .flat_map(|track| track.clips())
            .find_map(|(_, clip)| match &clip.media.project {
                // Words take the shape of the frame; they do not give it one.
                None if clip.media.is_project() || clip.media.title.is_some() => None,
                None if clip.media.is_photo() && !photos => None,
                None => Some(Shot {
                    key: vec![clip.id],
                    clip,
                    media_frame: clip.media_frame(0, self.rate),
                    folder: None,
                    framing: Framing(vec![clip.transform_at(0)], clip.picture_grade(), Drawn::NONE),
                    reveal: Reveal::FULL,
                    pose: None,
                    word: None,
                }),
                Some(nested) => {
                    let mut shot = nested.timeline.first_shot_of(photos)?;
                    shot.key.insert(0, clip.id);
                    shot.folder = shot.folder.or(nested.folder.as_deref());
                    Some(shot)
                }
            })
    }

    /// The frames where the picture can change: every start and end of a video clip, and the
    /// same inside the nested projects that clips play, all as frames of this timeline.
    pub(crate) fn picture_edges(&self) -> Vec<i64> {
        let mut edges = Vec::new();
        let video = self.tracks().filter(|track| track.kind == TrackKind::Video);
        for (start, clip, way_in, way_out) in video.flat_map(|track| track.ways()) {
            edges.extend([start, start + clip.duration]);
            // Where the clip before stops showing beneath it.
            if let Some(transition) = way_in {
                edges.push(start + transition.duration);
            }
            // Where it starts to go.
            if let Some(transition) = way_out {
                edges.push(start + clip.duration - transition.duration);
            }
            if let Some(nested) = &clip.media.project {
                let inner_rate = nested.timeline.rate();
                for edge in nested.timeline.picture_edges() {
                    // The first frame of this timeline on which the inner edge is reached.
                    let offset = clip.offset_reaching(inner_rate.rescale_up(edge, self.rate));
                    if (1..clip.duration).contains(&offset) {
                        edges.push(start + offset);
                    }
                }
            }
        }
        edges
    }

    /// Everything heard, looked for through nested projects down to media files: where each
    /// stretch of sound goes, in samples at `sample_rate`, and where its media is heard from.
    /// Disabled clips and tracks, and muted tracks, are left out; volumes are multiplied
    /// through nested clips.
    pub fn sounds(&self, sample_rate: u32) -> Vec<Sound> {
        let to_sample = |frame| frame_to_sample(frame, self.rate, sample_rate);
        let mut sounds = Vec::new();
        let sounding = self
            .tracks()
            .filter(|track| track.enabled && !track.muted);
        for (volume, (start, clip, crossed)) in sounding
            .flat_map(|track| with_crossfades(track).map(|placed| (track.volume, placed)))
            .filter(|(_, (_, clip, _))| clip.enabled)
        {
            // Into a crossfade it carries on past its end, fading.
            let end = start + clip.duration;
            let (begins, ends) = (to_sample(start), to_sample(end + crossed.1));
            // A crossfade takes the place of the clip's own fade at that end.
            let own_fades = clip.fades();
            let fades = [
                if crossed.0 > 0 {
                    Some(fade(begins, to_sample(start + crossed.0), true))
                } else {
                    (own_fades.0 > 0).then(|| fade(begins, to_sample(start + own_fades.0), true))
                },
                if crossed.1 > 0 {
                    Some(fade(to_sample(end), ends, false))
                } else {
                    (own_fades.1 > 0).then(|| fade(to_sample(end - own_fades.1), ends, false))
                },
            ];
            let own_swells = || {
                let keyed = swell(clip, start, self.rate, sample_rate);
                keyed.into_iter().chain(fades.iter().flatten().cloned())
            };
            // The sample of the media, or of the nested project, heard at `begins`.
            let from = to_sample(clip.source_start);
            let speed = clip.speed;
            match &clip.media.project {
                // A project that would not load, words and photos are not heard.
                None if clip.media.is_project() || clip.media.title.is_some() || clip.media.is_photo() => {}
                None => sounds.push(Sound {
                    key: vec![clip.id],
                    name: clip.name.clone(),
                    media: clip.media.clone(),
                    folder: None,
                    begins,
                    ends,
                    media_sample: from,
                    gain: volume * if clip.volume_keys.is_empty() { clip.volume } else { 1.0 },
                    swells: own_swells().collect(),
                    speed,
                    pitch: clip.pitch,
                    limit: clip.limit,
                    soften: clip.soften,
                    vocals: clip.vocals,
                }),
                Some(nested) => {
                    // Inner samples heard over the clip, and back to this timeline's.
                    let until = from + ((ends - begins) as f64 * speed).round() as i64;
                    let outer =
                        |inner: i64| begins + ((inner - from) as f64 / speed).round() as i64;
                    for inner in nested.timeline.sounds(sample_rate) {
                        let (first, last) = (inner.begins.max(from), inner.ends.min(until));
                        if first >= last {
                            continue;
                        }
                        let mut key = vec![clip.id];
                        key.extend(inner.key);
                        let skipped = ((first - inner.begins) as f64 * inner.speed).round() as i64;
                        // The inner clips' swells, at this timeline's samples, then this clip's.
                        let mut swells = inner.swells;
                        for (at, _) in swells.iter_mut().flat_map(|swell| &mut swell.0) {
                            *at = begins as f64 + (*at - from as f64) / speed;
                        }
                        swells.extend(own_swells());
                        let own = if clip.volume_keys.is_empty() { clip.volume } else { 1.0 };
                        sounds.push(Sound {
                            key,
                            name: inner.name,
                            media: inner.media,
                            folder: inner.folder.or_else(|| nested.folder.clone()),
                            begins: outer(first),
                            ends: outer(last),
                            media_sample: inner.media_sample + skipped,
                            gain: inner.gain * own * volume,
                            swells,
                            speed: inner.speed * speed,
                            pitch: inner.pitch + clip.pitch,
                            limit: inner.limit || clip.limit,
                            soften: inner.soften.with(clip.soften),
                            // Set outside, it holds for all inside that is heard whole.
                            vocals: if inner.vocals == Vocals::Keep { clip.vocals } else { inner.vocals },
                        });
                    }
                }
            }
        }
        sounds
    }
}

/// The clips of a track with where each starts, and for how many frames it fades in from the
/// clip before and goes on past its end, fading out under the next: its crossfades.
fn with_crossfades(track: &Track) -> impl Iterator<Item = (i64, &Clip, (i64, i64))> {
    let clips: Vec<(i64, &Clip)> = track.clips().collect();
    let into = |index: usize| {
        let (start, clip) = *clips.get(index)?;
        let (before, last) = clips[index.checked_sub(1)?];
        let way = clip.transition_in.filter(|way| way.overlap)?;
        (before + last.duration == start && clip.enabled).then_some(way.duration.min(clip.duration))
    };
    let crossed: Vec<(i64, i64)> = (0..clips.len())
        .map(|index| (into(index).unwrap_or(0), into(index + 1).unwrap_or(0)))
        .collect();
    clips.into_iter().zip(crossed).map(|((start, clip), crossed)| (start, clip, crossed))
}

/// A fade between two samples, in or out: along a quarter of a circle, so that two different
/// sounds fading across each other stay about as loud together.
fn fade(from: i64, to: i64, comes_in: bool) -> Swell {
    const STEPS: i32 = 12;
    let points = (0..=STEPS).map(|step| {
        let along = f64::from(step) / f64::from(STEPS);
        let turn = along * std::f64::consts::FRAC_PI_2;
        let loud = if comes_in { turn.sin() } else { turn.cos() };
        (from as f64 + (to - from) as f64 * along, loud as f32)
    });
    Swell(points.collect())
}

/// How loud `clip`, starting on frame `start` of a timeline at `rate`, is by its keyframes; None
/// when its volume has none.
fn swell(clip: &Clip, start: i64, rate: Rate, sample_rate: u32) -> Option<Swell> {
    let keys = clip.volume_keys.of(VolumeProperty);
    let frame = f64::from(rate.den) * f64::from(sample_rate) / f64::from(rate.num.max(1));
    let sample = |at: i64| (start as f64 + (at - clip.source_start) as f64 / clip.speed) * frame;
    (!keys.is_empty()).then(|| Swell(keys.iter().map(|key| (sample(key.at), key.value)).collect()))
}

/// The clip a picture comes from at `offset` frames into `clip`, on a timeline running at
/// `rate`, looking through it when it plays a nested project.
/// The pictures `clip` shows `offset` frames into it, added to `shots` bottom first: its media
/// file's, or those of the project it plays.
fn shots_through<'a>(
    clip: &'a Clip,
    offset: i64,
    timeline: &'a Timeline,
    at: i64,
    phase: Phase,
    shots: &mut Vec<Shot<'a>>,
) {
    let frame = clip.media_frame(offset, timeline.rate());
    // A way in moves the picture as placed by its clip, so its motion goes outside the clip's
    // own transform; its blur goes on top of the clip's own.
    let moving = (phase.motion != Transform::IDENTITY).then_some(phase.motion);
    let Some(nested) = &clip.media.project else {
        let mut grade = clip.picture_grade_at(offset);
        grade.blur += phase.blur;
        shots.push(Shot {
            key: vec![clip.id],
            clip,
            media_frame: frame,
            folder: None,
            framing: Framing(
                moving.into_iter().chain([clip.transform_at(offset)]).collect(),
                grade,
                drawn(clip, offset, timeline, at, frame),
            ),
            reveal: phase.reveal,
            pose: clip.pose_at(offset, timeline.rate()),
            word: clip.word_at(offset, timeline.rate()),
        });
        return;
    };
    let outer = clip.transform_at(offset);
    let first = shots.len();
    for (inner, inner_offset, inner_phase) in nested.timeline.pictures_at(frame) {
        shots_through(inner, inner_offset, &nested.timeline, frame, inner_phase, shots);
    }
    for shot in &mut shots[first..] {
        shot.reveal = shot.reveal.within(&phase.reveal);
        shot.key.insert(0, clip.id);
        // The innermost project file the media sits in decides where its relative path starts.
        shot.folder = shot.folder.or(nested.folder.as_deref());
        shot.framing.0.insert(0, outer);
        shot.framing.0.splice(0..0, moving);
        shot.framing.1.blur += phase.blur;
    }
}

/// `clip`'s shadows and lines `offset` frames into it, at frame `at` of `timeline`, with the way
/// each shadow falls worked out; and how its picture, of `media_frame`, is held steady.
fn drawn(clip: &Clip, offset: i64, timeline: &Timeline, at: i64, media_frame: i64) -> Drawn {
    let style = clip.style_at(offset);
    Drawn {
        style,
        shadow_angle: angle_of(&style.shadow, timeline, at, 0),
        inner_shadow_angle: angle_of(&style.inner_shadow, timeline, at, 0),
        see_through: clip.transparency,
        steady: clip.steady.as_ref().map_or(Drawn::NONE.steady, |steady| steady.at(media_frame)),
    }
}

/// How many clips a shadow follows to the one whose way it falls, at most: shadows following
/// each other round stop there.
const MOST_FOLLOWED: u32 = 4;

/// The way `shadow` falls at frame `at` of `timeline`: its own, the light's, or that of the
/// drop shadow of the clip it follows. A clip that is gone leaves it its own.
fn angle_of(shadow: &Shadow, timeline: &Timeline, at: i64, followed: u32) -> f32 {
    match shadow.aim {
        Aim::Own => shadow.angle,
        Aim::Light => timeline.light(),
        Aim::Clip(id) if followed < MOST_FOLLOWED => timeline
            .clip(id)
            .map_or(shadow.angle, |(_, target, start)| {
                let offset = (at - start).clamp(0, (target.duration - 1).max(0));
                let followed_shadow = target.style_at(offset).shadow;
                angle_of(&followed_shadow, timeline, at, followed + 1)
            }),
        Aim::Clip(_) => shadow.angle,
    }
}

/// A frame of a media file, as the picture at some timeline frame.
#[derive(Debug, PartialEq)]
pub struct Shot<'a> {
    /// The clips it is seen through, from the one on the timeline asked inwards; the same key
    /// means the same picture source.
    pub key: Vec<ClipId>,
    /// The clip whose media file plays.
    pub clip: &'a Clip,
    /// The frame of that file, counted from its first.
    pub media_frame: i64,
    /// Where the media's relative path starts when the clip sits in a nested project; None for
    /// the folder of the timeline asked.
    pub folder: Option<&'a Path>,
    /// Where the picture sits in the frame of the timeline asked: its clip's transform within
    /// those of the clips it is seen through, at this frame.
    pub framing: Framing,
    /// How much of it is seen while a transition brings it in; all of it otherwise.
    pub reveal: Reveal,
    /// For words, how they look by their animators at this frame; None without animators.
    pub pose: Option<Pose>,
    /// For words that light up as they are spoken, which one is.
    pub word: Option<usize>,
}

impl Shot<'_> {
    /// The words or shape to draw, with the word being spoken marked. Alike when they look alike.
    pub fn title(&self) -> Option<Title> {
        let title = self.clip.media.title.as_ref()?;
        let highlight = title.highlight.as_ref().filter(|_| self.word.is_some());
        let highlight = highlight.map(|highlight| Highlight { starts: Vec::new(), word: self.word, ..highlight.clone() });
        Some(Title { highlight, ..title.clone() })
    }

    /// The media file to decode, with relative paths of the timeline asked starting at
    /// `project_folder`. None when the media is missing.
    pub fn file(&self, project_folder: Option<&Path>) -> Option<PathBuf> {
        self.clip.media.file(self.folder.or(project_folder))
    }
}

/// A stretch of one media file's sound, placed on a timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    /// The clips it is heard through, from the timeline's own inwards. Unique among the
    /// timeline's sounds.
    pub key: Vec<ClipId>,
    /// The name of the clip whose media plays, for messages.
    pub name: String,
    pub media: Arc<Media>,
    /// Where the media's relative path starts when it sits in a nested project; None for the
    /// timeline's own folder.
    pub folder: Option<PathBuf>,
    /// The first timeline sample it is heard on.
    pub begins: i64,
    /// The timeline sample after its last.
    pub ends: i64,
    /// The sample of the media heard at `begins`, counted from the media's first frame.
    pub media_sample: i64,
    /// How loud: the volumes of the clips it is heard through that stay the same, multiplied.
    pub gain: f32,
    /// Those that change by keyframes, each multiplying it too.
    pub swells: Vec<Swell>,
    /// Media samples heard for each timeline sample: the speeds of the clips it is heard
    /// through, multiplied.
    pub speed: f64,
    /// How many semitones it is raised, on top of what the speed does: the clips' added up.
    pub pitch: f32,
    /// Whether what gets too loud is turned down.
    pub limit: bool,
    /// How its S and P sounds are softened.
    pub soften: Soften,
    /// What of it is heard, besides.
    pub vocals: Vocals,
}

/// A volume that changes: how loud at chosen samples of the timeline, in order, and on the line
/// between them in between.
#[derive(Clone, Debug, PartialEq)]
pub struct Swell(pub Vec<(f64, f32)>);

impl Swell {
    /// How loud it is at `sample`.
    pub fn at(&self, sample: f64) -> f32 {
        let after = self.0.partition_point(|(at, _)| *at <= sample);
        match (after.checked_sub(1).map(|index| self.0[index]), self.0.get(after)) {
            (None, None) => 1.0,
            (Some((_, value)), None) | (None, Some(&(_, value))) => value,
            (Some((from, before)), Some(&(to, next))) => {
                before + (next - before) * ((sample - from) / (to - from).max(1.0)) as f32
            }
        }
    }
}

impl Sound {
    /// How loud it is at `sample` of the timeline.
    pub fn gain_at(&self, sample: i64) -> f32 {
        self.swells.iter().fold(self.gain, |gain, swell| gain * swell.at(sample as f64))
    }

    /// The media file to read, with the timeline's relative paths starting at
    /// `project_folder`. None when the media is missing.
    pub fn file(&self, project_folder: Option<&Path>) -> Option<PathBuf> {
        self.media.file(self.folder.as_deref().or(project_folder))
    }
}

/// The sample, at `sample_rate`, on which frame `frame` of a timeline at `rate` starts.
pub fn frame_to_sample(frame: i64, rate: Rate, sample_rate: u32) -> i64 {
    let samples = i128::from(frame) * i128::from(rate.den) * i128::from(sample_rate);
    samples.div_euclid(i128::from(rate.num.max(1))) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transform::Transform;
    use crate::transform::{Keyframes, Property};
    use crate::{Edit, EditError, NewClip, Placement};

    const OUTER_RATE: Rate = Rate::new(30, 1);
    const INNER_RATE: Rate = Rate::new(60, 1);
    const SAMPLE_RATE: u32 = 48_000;

    /// A folder of its own for each test, removed when the test is done.
    struct Folder(PathBuf);

    impl Folder {
        fn new(test: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("cannotcut-nest-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(path.join("parts")).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn file(path: &str, rate: Rate, frames: i64) -> Arc<Media> {
        Arc::new(Media::from_path(Path::new(path), rate, frames))
    }

    fn place(timeline: &mut Timeline, track: usize, at: i64, clip: NewClip) -> ClipId {
        let edit = Edit::Place {
            track,
            at,
            clip,
            mode: Placement::Overwrite,
        };
        timeline.apply(&edit).unwrap().unwrap()
    }

    fn part(name: &str, media: Arc<Media>, source_start: i64, duration: i64) -> NewClip {
        NewClip {
            name: name.to_string(),
            media,
            source_start,
            duration,
        }
    }

    /// `parts/inner.otio` at 60 fps: two seconds of `a.mp4`, then one second of `b.mp4`, both
    /// next to it. Returns the ids of the two clips.
    fn save_inner(folder: &Folder) -> (ClipId, ClipId) {
        let mut inner = Timeline::new("inner", INNER_RATE);
        let a = place(&mut inner, 0, 0, part("a", file("a.mp4", INNER_RATE, 600), 0, 120));
        let b = place(&mut inner, 0, 120, part("b", file("b.mp4", INNER_RATE, 600), 0, 60));
        inner.save(&folder.0.join("parts/inner.otio")).unwrap();
        (a, b)
    }

    /// `outer.otio` at 30 fps: a second of `x.mp4`, then two seconds of the inner project
    /// from its second second on, at half volume.
    fn outer(folder: &Folder) -> (Timeline, ClipId) {
        let nested = Nested::load(&folder.0.join("parts/inner.otio")).unwrap();
        let project = Arc::new(Media::from_project(Path::new("parts/inner.otio"), nested));
        let mut outer = Timeline::new("outer", OUTER_RATE);
        place(&mut outer, 0, 0, part("x", file("x.mp4", OUTER_RATE, 300), 0, 30));
        let nest = place(&mut outer, 0, 30, part("inner", project, 30, 60));
        let volume = Edit::SetVolume {
            clip: nest,
            volume: 0.5,
        };
        outer.apply(&volume).unwrap();
        (outer, nest)
    }

    #[test]
    fn a_keyed_volume_swells_through_nested_projects() {
        let folder = Folder::new("swell");
        // Inside, at 60 fps, `a` goes from silent on its frame 60 to full on 120.
        let (a, _) = save_inner(&folder);
        let path = folder.0.join("parts/inner.otio");
        let mut inner = Timeline::load(&path).unwrap();
        let a = inner.tracks().next().unwrap().clips().next().map(|(_, clip)| clip.id).unwrap_or(a);
        let mut keyframes = Keyframes::default();
        keyframes.put(VolumeProperty, 60, 0.0);
        keyframes.put(VolumeProperty, 120, 1.0);
        inner.apply(&Edit::SetVolumeKeys { clip: a, keyframes }).unwrap();
        inner.save(&path).unwrap();
        // Outside, at half volume, it is heard from frame 30, a second in.
        let (outer, nest) = outer(&folder);
        let sounds = outer.sounds(SAMPLE_RATE);
        let heard = sounds.iter().find(|sound| sound.key == [nest, a]).unwrap();
        assert_eq!((heard.begins, heard.ends), (48_000, 96_000));
        let loud = |sample: i64| (heard.gain_at(sample) * 1000.0).round() / 1000.0;
        assert_eq!([48_000, 72_000, 96_000].map(loud), [0.0, 0.25, 0.5]);
    }

    #[test]
    fn a_crossfade_is_heard_from_one_clip_to_the_other() {
        let mut timeline = Timeline::new("songs", OUTER_RATE);
        let a = place(&mut timeline, 0, 0, part("a", file("a.mp3", OUTER_RATE, 900), 0, 90));
        let b = place(&mut timeline, 0, 90, part("b", file("b.mp3", OUTER_RATE, 900), 0, 90));
        let cross = Edit::Cross { clip: b, track: 0, at: 90, ripple: true, before: 30, after: 0 };
        timeline.apply(&cross).unwrap();
        let sounds = timeline.sounds(SAMPLE_RATE);
        let of = |clip: ClipId| sounds.iter().find(|sound| sound.key == [clip]).unwrap();
        // Both from two seconds in to three, the first to where it ended before.
        assert_eq!((of(a).begins, of(a).ends), (0, 3 * 48_000));
        assert_eq!((of(b).begins, of(b).ends), (2 * 48_000, 5 * 48_000));
        let loud = |clip, seconds: f64| of(clip).gain_at((seconds * 48_000.0) as i64);
        assert!((loud(a, 1.0) - 1.0).abs() < 0.01 && loud(b, 2.0) < 0.01);
        assert!((loud(a, 2.5) - 0.707).abs() < 0.01 && (loud(b, 2.5) - 0.707).abs() < 0.01);
        assert!(loud(a, 3.0) < 0.01 && (loud(b, 4.0) - 1.0).abs() < 0.01);
    }

    #[test]
    fn pictures_come_from_inside_nested_projects() {
        let folder = Folder::new("pictures");
        let (a, b) = save_inner(&folder);
        let (outer, nest) = outer(&folder);
        outer.save(&folder.0.join("outer.otio")).unwrap();
        let outer = Timeline::load(&folder.0.join("outer.otio")).unwrap();

        let top = outer.shot_at(10).unwrap();
        assert_eq!((top.clip.name.as_str(), top.media_frame, top.folder), ("x", 10, None));
        assert_eq!(top.file(Some(&folder.0)), Some(folder.0.join("x.mp4")));

        // A second into the inner project, at twice the rate.
        let shot = outer.shot_at(30).unwrap();
        assert_eq!(shot.key, vec![nest, a]);
        assert_eq!(shot.media_frame, 60);
        let inner_folder = fs::canonicalize(folder.0.join("parts")).unwrap();
        assert_eq!(shot.file(Some(&folder.0)), Some(inner_folder.join("a.mp4")));
        assert_eq!(outer.shot_at(59).unwrap().media_frame, 118);
        let later = outer.shot_at(60).unwrap();
        assert_eq!((later.key.clone(), later.media_frame), (vec![nest, b], 0));
        assert_eq!(outer.shot_at(90), None);

        // Cuts inside the nested project are cuts outside it.
        assert_eq!(outer.next_picture_change(0), Some(30));
        assert_eq!(outer.next_picture_change(30), Some(60));
        assert_eq!(outer.next_picture_change(60), Some(90));
        assert_eq!(outer.next_picture_change(90), None);
    }

    #[test]
    fn pictures_are_layered_bottom_first_with_their_transforms() {
        let folder = Folder::new("layers");
        let (a, _) = save_inner(&folder);
        let (mut outer, nest) = outer(&folder);
        // Above the whole film, a logo in a corner, half seen.
        let overlay = Edit::AddTrack {
            index: 1,
            kind: TrackKind::Video,
            name: "Overlay".to_string(),
        };
        outer.apply(&overlay).unwrap();
        let logo = place(&mut outer, 1, 0, part("logo", file("logo.png", OUTER_RATE, 900), 0, 90));
        let corner = Transform {
            x: 0.4,
            y: -0.4,
            scale_x: 0.2,
            scale_y: 0.2,
            opacity: 0.5,
            ..Transform::IDENTITY
        };
        outer.apply(&Edit::SetTransform { clip: logo, transform: corner }).unwrap();
        // The nested project, shrunk to the left half.
        let left = Transform {
            x: -0.25,
            scale_x: 0.5,
            scale_y: 0.5,
            ..Transform::IDENTITY
        };
        outer.apply(&Edit::SetTransform { clip: nest, transform: left }).unwrap();

        let keys = |frame| -> Vec<Vec<ClipId>> {
            outer.shots_at(frame).into_iter().map(|shot| shot.key).collect()
        };
        assert_eq!(keys(10).len(), 2);
        assert_eq!(keys(30), vec![vec![nest, a], vec![logo]]);
        let shots = outer.shots_at(30);
        assert_eq!(shots[0].framing.0, vec![left, Transform::IDENTITY]);
        assert_eq!(shots[1].framing.0, vec![corner]);
        // The top picture is the one on top.
        assert_eq!(outer.shot_at(30).unwrap().key, vec![logo]);
        // Where the film below changes, the pictures change, though the logo stays.
        assert_eq!(outer.next_picture_change(0), Some(30));

        // Transforms are kept in the file, for clips and compound clips alike.
        outer.save(&folder.0.join("outer.otio")).unwrap();
        let back = Timeline::load(&folder.0.join("outer.otio")).unwrap();
        let transforms: Vec<Transform> =
            back.shots_at(30).iter().map(|shot| shot.framing.0[0]).collect();
        assert_eq!(transforms, vec![left, corner]);
        let mut timeline = Timeline::new("compound", OUTER_RATE);
        let clip = place(&mut timeline, 0, 0, part("x", file("x.mp4", OUTER_RATE, 300), 0, 30));
        let inside = Arc::new(Media::inside(timeline.compound(&[clip], "inside").unwrap()));
        timeline.apply(&Edit::Compound { clips: vec![clip], media: inside }).unwrap();
        let compound = timeline.tracks().next().unwrap().clips().next().unwrap().1.id;
        timeline.apply(&Edit::SetTransform { clip: compound, transform: corner }).unwrap();
        let back = Timeline::from_otio(&timeline.to_otio()).unwrap();
        assert_eq!(back.shots_at(5)[0].framing.0[0], corner);
    }

    #[test]
    fn keyframes_move_a_picture_and_stay_with_its_media() {
        let mut timeline = Timeline::new("moving", OUTER_RATE);
        // From the media's frame 100 on.
        let clip = place(&mut timeline, 0, 0, part("x", file("x.mp4", OUTER_RATE, 900), 100, 60));
        let left = Transform {
            x: -0.5,
            ..Transform::IDENTITY
        };
        let right = Transform {
            x: 0.5,
            skew_x: 20.0,
            ..Transform::IDENTITY
        };
        let mut keyframes = Keyframes::default();
        for (at, transform) in [(110, left), (130, right)] {
            for property in [Property::X, Property::SkewX] {
                keyframes.put(property, at, property.of(&transform));
            }
        }
        let keyed = Edit::SetKeyframes {
            clip,
            keyframes: keyframes.clone(),
        };
        timeline.apply(&keyed).unwrap();
        let own = |timeline: &Timeline, frame| timeline.shots_at(frame)[0].framing.own();
        assert_eq!(own(&timeline, 0), left);
        assert_eq!(own(&timeline, 20).x, 0.0);
        assert_eq!(own(&timeline, 59), right);
        let back = Timeline::from_otio(&timeline.to_otio()).unwrap();
        assert_eq!(back.tracks().next().unwrap().clips().next().unwrap().1.keyframes, keyframes);
        // Cut in two, each half keeps the motion where it was.
        timeline.apply(&Edit::Split { track: 0, at: 20 }).unwrap();
        assert_eq!(own(&timeline, 20).x, 0.0);
        assert_eq!(own(&timeline, 25).x, own(&back, 25).x);
        // A value a picture cannot be drawn with is refused.
        keyframes.put(Property::SkewX, 140, 89.0);
        let flat = Edit::SetKeyframes { clip, keyframes };
        assert!(timeline.apply(&flat).is_err());
    }

    #[test]
    fn shadows_fall_the_way_of_the_light_or_of_the_clip_they_follow() {
        use crate::style::{Aim, Shadow, Style};
        let mut timeline = Timeline::new("shadows", OUTER_RATE);
        let a = place(&mut timeline, 0, 0, part("a", file("a.mp4", OUTER_RATE, 900), 0, 30));
        timeline
            .apply(&Edit::AddTrack { index: 1, kind: TrackKind::Video, name: "Over".to_string() })
            .unwrap();
        let b = place(&mut timeline, 1, 0, part("b", file("b.mp4", OUTER_RATE, 900), 0, 30));
        let styled = |aim, angle| Style {
            shadow: Shadow {
                on: true,
                aim,
                angle,
                ..Shadow::NONE
            },
            ..Style::NONE
        };
        let set = |timeline: &mut Timeline, clip, style| {
            let edit = Edit::SetStyle {
                clip,
                style,
                keyframes: Default::default(),
            };
            timeline.apply(&edit).unwrap();
        };
        set(&mut timeline, a, styled(Aim::Light, 0.0));
        set(&mut timeline, b, styled(Aim::Clip(a), 0.0));
        timeline.apply(&Edit::SetLight { angle: 120.0 }).unwrap();
        let angles = |timeline: &Timeline| -> Vec<f32> {
            timeline.shots_at(5).iter().map(|shot| shot.framing.2.shadow_angle).collect()
        };
        // The first follows the light; the second follows the first.
        assert_eq!(angles(&timeline), vec![120.0, 120.0]);
        timeline.apply(&Edit::SetLight { angle: 270.0 }).unwrap();
        assert_eq!(angles(&timeline), vec![-90.0, -90.0]);
        // Kept in the file, still following the same clip.
        let back = Timeline::from_otio(&timeline.to_otio()).unwrap();
        assert_eq!(back.light(), -90.0);
        assert_eq!(angles(&back), vec![-90.0, -90.0]);
        let followed = back.tracks().nth(1).unwrap().clips().next().unwrap().1.style.shadow.aim;
        let first = back.tracks().next().unwrap().clips().next().unwrap().1.id;
        assert_eq!(followed, Aim::Clip(first));
        // Following each other round, each falls its own way in the end.
        set(&mut timeline, a, styled(Aim::Clip(b), 10.0));
        assert_eq!(timeline.shots_at(5).len(), 2);
        // Out of range is refused.
        let wild = Style {
            shadow: Shadow {
                distance: 9.0,
                ..Shadow::NONE
            },
            ..Style::NONE
        };
        let edit = Edit::SetStyle {
            clip: a,
            style: wild,
            keyframes: Default::default(),
        };
        assert!(timeline.apply(&edit).is_err());
    }

    #[test]
    fn a_grade_with_curves_wheels_and_keys_comes_back_from_its_file() {
        use crate::grade::{Curve, Grade, GradeProperty, Wheel};
        let mut timeline = Timeline::new("graded", OUTER_RATE);
        let clip = place(&mut timeline, 0, 0, part("a", file("a.mp4", OUTER_RATE, 900), 0, 30));
        let grade = Grade {
            exposure: 0.5,
            bands: {
                let mut bands = [[0.0; 3]; 8];
                bands[5] = [0.2, -0.5, 0.1];
                bands
            },
            wheels: [
                Wheel { x: 0.3, y: -0.4, level: 0.1 },
                Wheel::NEUTRAL,
                Wheel { x: 0.0, y: 0.5, level: 0.0 },
            ],
            curves: [
                Curve::through(&[[0.25, 0.2], [0.75, 0.8]]).unwrap(),
                Curve::STRAIGHT,
                Curve::through(&[[0.5, 0.6]]).unwrap(),
                Curve::STRAIGHT,
            ],
            ..Grade::NEUTRAL
        };
        timeline.apply(&Edit::SetGrade { clip, grade }).unwrap();
        let exposure = GradeProperty(8);
        assert_eq!(exposure.setting().key, "exposure");
        let mut keyframes = crate::transform::Keyframes::default();
        keyframes.put(exposure, 0, -1.0);
        keyframes.put(exposure, 20, 1.0);
        timeline.apply(&Edit::SetGradeKeys { clip, keyframes }).unwrap();
        let graded = |timeline: &Timeline, frame| timeline.shots_at(frame)[0].framing.1;
        assert!((graded(&timeline, 10).exposure).abs() < 1e-6);
        assert_eq!(graded(&timeline, 25).exposure, 1.0);
        let back = Timeline::from_otio(&timeline.to_otio()).unwrap();
        let kept = back.tracks().next().unwrap().clips().next().unwrap().1;
        assert_eq!(kept.grade.bands, grade.bands);
        assert_eq!(kept.grade.curves, grade.curves);
        assert_eq!(kept.grade.wheels, grade.wheels);
        assert_eq!(graded(&back, 25).exposure, 1.0);
    }

    #[test]
    fn a_push_moves_and_blurs_both_clips_beyond_their_own_placing() {
        let mut timeline = Timeline::new("pushed", OUTER_RATE);
        let a = place(&mut timeline, 0, 0, part("a", file("a.mp4", OUTER_RATE, 900), 0, 30));
        let b = place(&mut timeline, 0, 30, part("b", file("b.mp4", OUTER_RATE, 900), 0, 30));
        let small = Transform {
            scale_x: 0.5,
            scale_y: 0.5,
            ..Transform::IDENTITY
        };
        timeline.apply(&Edit::SetTransform { clip: a, transform: small }).unwrap();
        let push = crate::Transition {
            recipe: crate::Recipe {
                motion: crate::Motion::Push,
                from: crate::Side::Right,
                blur: 1.0,
                ..crate::Recipe::DISSOLVE
            },
            duration: 9,
            overlap: false,
        };
        timeline.apply(&Edit::SetTransition { clip: b, edge: crate::Edge::Start, transition: Some(push) }).unwrap();
        // Halfway, more or less: the clip going out is moving left, still half its size, and
        // blurred.
        let shots = timeline.shots_at(34);
        assert_eq!(shots[0].key, vec![a]);
        let going = &shots[0].framing;
        assert_eq!(going.0.len(), 2);
        assert!(going.0[0].x < 0.0 && going.0[1] == small);
        assert!(going.1.blur > 0.5);
        // The one coming in follows from the right.
        assert!(shots[1].framing.0[0].x > 0.0);
        // After it, nothing is left of either.
        let after = timeline.shots_at(40);
        assert_eq!(after[0].framing.0, vec![Transform::IDENTITY]);
        assert_eq!(after[0].framing.1.blur, 0.0);
        let back = Timeline::from_otio(&timeline.to_otio()).unwrap();
        let second = back.tracks().next().unwrap().clips().nth(1).unwrap().1;
        assert_eq!(second.transition_in, Some(push));
    }

    #[test]
    fn transitions_named_by_older_files_come_in_as_they_did() {
        let mut timeline = Timeline::new("older", OUTER_RATE);
        place(&mut timeline, 0, 0, part("a", file("a.mp4", OUTER_RATE, 900), 0, 30));
        let b = place(&mut timeline, 0, 30, part("b", file("b.mp4", OUTER_RATE, 900), 0, 30));
        let way = crate::Transition {
            recipe: crate::Recipe::DISSOLVE,
            duration: 9,
            overlap: false,
        };
        timeline.apply(&Edit::SetTransition { clip: b, edge: crate::Edge::Start, transition: Some(way) }).unwrap();
        // Older files named the way in where its recipe is kept now.
        fn name_it(value: &mut serde_json::Value) {
            match value {
                serde_json::Value::Object(object) => {
                    if object.remove("recipe").is_some() {
                        object.insert("kind".to_string(), "wipe_right".into());
                    }
                    object.values_mut().for_each(name_it);
                }
                serde_json::Value::Array(values) => values.iter_mut().for_each(name_it),
                _ => {}
            }
        }
        let mut older: serde_json::Value = serde_json::from_str(&timeline.to_otio()).unwrap();
        name_it(&mut older);
        let back = Timeline::from_otio(&older.to_string()).unwrap();
        let second = back.tracks().next().unwrap().clips().nth(1).unwrap().1;
        let wipe = crate::Recipe::from_old_key("wipe_right").unwrap();
        assert_eq!(second.transition_in.map(|way| way.recipe), Some(wipe));
        assert_eq!(wipe.name(), "Wipe from right");
    }

    #[test]
    fn a_clip_comes_in_over_the_one_before_by_its_transition() {
        let mut timeline = Timeline::new("ways in", OUTER_RATE);
        let a = place(&mut timeline, 0, 0, part("a", file("a.mp4", OUTER_RATE, 900), 0, 30));
        let b = place(&mut timeline, 0, 30, part("b", file("b.mp4", OUTER_RATE, 900), 0, 30));
        let wipe = crate::Transition {
            recipe: crate::Recipe::from_old_key("wipe_left").unwrap(),
            duration: 9,
            overlap: false,
        };
        let set = Edit::SetTransition {
            clip: b,
            edge: crate::Edge::Start,
            transition: Some(wipe),
        };
        timeline.apply(&set).unwrap();
        // During it, the clip before goes on beneath, past its end; the new one is wiped in.
        let shots = timeline.shots_at(32);
        assert_eq!(shots.len(), 2);
        assert_eq!((shots[0].key.clone(), shots[0].media_frame), (vec![a], 32));
        assert!(shots[0].reveal.is_full());
        assert_eq!(shots[1].key, vec![b]);
        // Three frames of ten in: the edge is three tenths of the way across.
        let seen = |x| shots[1].reveal.seen([x, 0.0], 16.0 / 9.0);
        assert_eq!((seen(-0.45), seen(-0.35)), (1.0, 0.0));
        // After it, the new clip alone.
        assert_eq!(timeline.shots_at(39).len(), 1);
        assert_eq!(timeline.next_picture_change(30), Some(39));
        // Kept in the file as a transition between the two.
        let text = timeline.to_otio();
        assert!(text.contains("Transition.1"), "{text}");
        let back = Timeline::from_otio(&text).unwrap();
        let second = back.tracks().next().unwrap().clips().nth(1).unwrap().1;
        assert_eq!(second.transition_in, Some(wipe));
        // Cut in two, the second half follows straight on.
        timeline.apply(&Edit::Split { track: 0, at: 45 }).unwrap();
        assert_eq!(timeline.shots_at(45).len(), 1);
        // Longer than the clip is refused.
        let too_long = Edit::SetTransition {
            clip: b,
            edge: crate::Edge::Start,
            transition: Some(crate::Transition { duration: 99, ..wipe }),
        };
        assert!(timeline.apply(&too_long).is_err());
        // With a gap before, it comes in over nothing: one picture, being revealed.
        let mut alone = Timeline::new("alone", OUTER_RATE);
        let c = place(&mut alone, 0, 10, part("c", file("c.mp4", OUTER_RATE, 900), 0, 30));
        let fade = crate::Transition {
            recipe: crate::Recipe::DISSOLVE,
            duration: 3,
            overlap: false,
        };
        alone.apply(&Edit::SetTransition { clip: c, edge: crate::Edge::Start, transition: Some(fade) }).unwrap();
        let shots = alone.shots_at(10);
        assert_eq!(shots.len(), 1);
        assert_eq!(shots[0].reveal.fade, 0.25);
    }

    /// A track with a clip from 10 to 40 by itself, and its way out set.
    fn leaving(recipe: crate::Recipe, duration: i64) -> (Timeline, ClipId) {
        let mut timeline = Timeline::new("ways out", OUTER_RATE);
        let clip = place(&mut timeline, 0, 10, part("a", file("a.mp4", OUTER_RATE, 900), 100, 30));
        set_way(&mut timeline, clip, crate::Edge::End, recipe, duration);
        (timeline, clip)
    }

    fn set_way(timeline: &mut Timeline, clip: ClipId, edge: crate::Edge, recipe: crate::Recipe, duration: i64) {
        let way = crate::Transition { recipe, duration, overlap: false };
        timeline.apply(&Edit::SetTransition { clip, edge, transition: Some(way) }).unwrap();
    }

    /// How long the way out of the clip starting on `start` is, as it is seen.
    fn seen_out(timeline: &Timeline, start: i64) -> Option<i64> {
        let ways = timeline.tracks().next().unwrap().ways().find(|(at, ..)| *at == start);
        ways.unwrap().3.map(|way| way.duration)
    }

    #[test]
    fn every_way_out_is_the_way_in_backwards() {
        for preset in crate::presets() {
            let (out, _) = leaving(preset.recipe, 8);
            let (mut into, clip) = leaving(preset.recipe, 8);
            into.apply(&Edit::SetTransition { clip, edge: crate::Edge::End, transition: None }).unwrap();
            set_way(&mut into, clip, crate::Edge::Start, preset.recipe, 8);
            for step in 0..30 {
                let (going, coming) = (&out.shots_at(39 - step)[0], &into.shots_at(10 + step)[0]);
                assert_eq!((&going.reveal, &going.framing), (&coming.reveal, &coming.framing), "{} {step}", preset.name);
            }
            assert!(out.shots_at(31)[0].reveal.is_full() && out.shots_at(40).is_empty());
        }
        let (fade, _) = leaving(crate::Recipe::DISSOLVE, 9);
        assert!((fade.shots_at(39)[0].reveal.fade - 0.1).abs() < 1e-5);
        assert!(fade.picture_edges().contains(&31));
    }

    #[test]
    fn a_way_out_gives_way_to_the_next_clips_way_in_and_shares_the_room() {
        let (mut timeline, clip) = leaving(crate::Recipe::DISSOLVE, 9);
        let next = place(&mut timeline, 0, 40, part("b", file("b.mp4", OUTER_RATE, 900), 0, 30));
        // Cut to, it goes all the same.
        assert_eq!(seen_out(&timeline, 10), Some(9));
        set_way(&mut timeline, next, crate::Edge::Start, crate::Recipe::DISSOLVE, 6);
        assert_eq!(seen_out(&timeline, 10), None);
        assert!(timeline.shots_at(39)[0].reveal.is_full());
        // One that is off does not come in.
        let mut off = timeline.clone();
        if let Some(Item::Clip(next)) = Arc::make_mut(&mut off.tracks[0]).items.last_mut() {
            next.enabled = false;
        }
        assert_eq!(seen_out(&off, 10), Some(9));
        // Pulled apart, it is back.
        timeline.apply(&Edit::Move { clip: next, track: 0, at: 60, mode: Placement::Overwrite, ripple: false }).unwrap();
        assert_eq!(seen_out(&timeline, 10), Some(9));

        // Longer together than the clip: shared, and every frame has one of the two.
        set_way(&mut timeline, clip, crate::Edge::Start, crate::Recipe::DISSOLVE, 30);
        set_way(&mut timeline, clip, crate::Edge::End, crate::Recipe::DISSOLVE, 30);
        let ways = timeline.tracks().next().unwrap().ways().next().unwrap();
        assert_eq!((ways.2.unwrap().duration, ways.3.unwrap().duration), (15, 15));
        let fades: Vec<f32> = (10..40).map(|frame| timeline.shots_at(frame)[0].reveal.fade).collect();
        assert!(fades[..15].is_sorted() && fades[15..].iter().rev().is_sorted());
        assert!(fades.iter().all(|fade| *fade > 0.0 && *fade < 1.0));
    }

    #[test]
    fn a_way_out_stays_with_the_end_and_is_kept_in_the_file() {
        let (timeline, clip) = leaving(crate::Recipe::DISSOLVE, 20);
        let outs = |timeline: &Timeline| -> Vec<Option<i64>> {
            timeline.tracks().next().unwrap().clips().map(|(_, clip)| clip.transition_out.map(|way| way.duration)).collect()
        };
        let after = |edit: Edit| {
            let mut timeline = timeline.clone();
            timeline.apply(&edit).unwrap();
            timeline
        };
        assert_eq!(outs(&after(Edit::Split { track: 0, at: 25 })), [None, Some(20)]);
        assert_eq!(seen_out(&after(Edit::Split { track: 0, at: 25 }), 25), Some(15));
        assert_eq!(outs(&after(Edit::SetSpeed { clip, speed: 2.0 })), [Some(15)]);
        let cut = |from, to| after(Edit::RemoveTime { ranges: vec![(from, to)], keep: Vec::new(), fit: crate::Fit::Cut });
        assert_eq!(outs(&cut(15, 30)), [None, Some(10)]);
        // Its end was taken out.
        assert_eq!(outs(&cut(30, 50)), [None]);

        // In the clip's own data, not as a transition on the track.
        let text = timeline.to_otio();
        assert!(!text.contains("Transition.1"));
        let back = Timeline::from_otio(&text).unwrap();
        assert_eq!(back.clip(back.tracks().next().unwrap().clips().next().unwrap().1.id).unwrap().1.transition_out,
            timeline.clip(clip).unwrap().1.transition_out);
        // Taken off, it does not come back by what was kept of the file.
        let mut back = back;
        let id = back.tracks().next().unwrap().clips().next().unwrap().1.id;
        back.apply(&Edit::SetTransition { clip: id, edge: crate::Edge::End, transition: None }).unwrap();
        assert!(!back.to_otio().contains("transition_out"));
    }

    #[test]
    fn ways_out_are_seen_through_a_compound_clip_and_it_has_its_own() {
        let (mut timeline, clip) = leaving(crate::Recipe::DISSOLVE, 9);
        let alone: Vec<f32> = (10..40).map(|frame| timeline.shots_at(frame)[0].reveal.fade).collect();
        let inside = Arc::new(Media::inside(timeline.compound(&[clip], "inside").unwrap()));
        timeline.apply(&Edit::Compound { clips: vec![clip], media: inside }).unwrap();
        let faded = |timeline: &Timeline| -> Vec<f32> {
            (10..40).map(|frame| timeline.shots_at(frame)[0].reveal.fade).collect()
        };
        assert_eq!(faded(&timeline), alone);
        let compound = timeline.tracks().next().unwrap().clips().next().unwrap().1.id;
        set_way(&mut timeline, compound, crate::Edge::End, crate::Recipe::DISSOLVE, 20);
        let back = Timeline::from_otio(&timeline.to_otio()).unwrap();
        let kept = back.tracks().next().unwrap().clips().next().unwrap().1.transition_out;
        assert_eq!(kept.map(|way| way.duration), Some(20));
    }

    #[test]
    fn sound_comes_from_inside_nested_projects() {
        let folder = Folder::new("sounds");
        save_inner(&folder);
        let (mut outer, nest) = outer(&folder);
        let sounds = outer.sounds(SAMPLE_RATE);
        let placed: Vec<(&str, i64, i64, i64, f32)> = sounds
            .iter()
            .map(|sound| {
                let at = (sound.begins, sound.ends, sound.media_sample);
                (sound.name.as_str(), at.0, at.1, at.2, sound.gain)
            })
            .collect();
        assert_eq!(
            placed,
            [
                ("x", 0, 48_000, 0, 1.0),
                // Clips heard through the nested one are cut to it and take its volume.
                ("a", 48_000, 96_000, 48_000, 0.5),
                ("b", 96_000, 144_000, 0, 0.5),
            ]
        );
        assert_eq!(sounds[1].key[0], nest);

        let mute = Edit::SetMuted {
            track: 0,
            muted: true,
        };
        outer.apply(&mute).unwrap();
        assert!(outer.sounds(SAMPLE_RATE).is_empty());
    }

    #[test]
    fn changes_to_a_nested_project_show_where_it_is_used() {
        let folder = Folder::new("linked");
        save_inner(&folder);
        let (outer, nest) = outer(&folder);
        let outer_path = folder.0.join("outer.otio");
        outer.save(&outer_path).unwrap();

        // The inner project loses its second clip, so the outer one now runs past its end.
        let inner_path = folder.0.join("parts/inner.otio");
        let mut inner = Timeline::load(&inner_path).unwrap();
        let second = inner.track(0).unwrap().clips().nth(1).unwrap().1.id;
        let remove = Edit::Remove {
            clip: second,
            ripple: true,
        };
        inner.apply(&remove).unwrap();
        inner.save(&inner_path).unwrap();

        let outer = Timeline::load(&outer_path).unwrap();
        let (_, clip, _) = outer.clip(nest).unwrap();
        assert_eq!(clip.media.available.unwrap().duration, 120);
        assert!(outer.shot_at(59).is_some());
        // Past the inner project's end there is nothing to see or hear.
        assert_eq!(outer.shot_at(60), None);
        let last = outer.sounds(SAMPLE_RATE).last().unwrap().clone();
        assert_eq!((last.name.as_str(), last.ends), ("a", 96_000));
    }

    #[test]
    fn a_saved_nested_project_is_taken_up_by_every_state_of_the_film() {
        let folder = Folder::new("adopt");
        save_inner(&folder);
        let (outer, nest) = outer(&folder);
        let mut history = crate::History::new(outer);
        let split = Edit::Split { track: 0, at: 45 };
        history.apply(&split).unwrap();

        // The inner project is edited and saved, as stepping inside and back out does.
        let inner_path = folder.0.join("parts/inner.otio");
        let mut inner = Timeline::load(&inner_path).unwrap();
        let first = inner.track(0).unwrap().clips().next().unwrap().1.id;
        let shorter = Edit::Trim {
            clip: first,
            edge: crate::Edge::End,
            frames: -60,
            ripple: true,
        };
        inner.apply(&shorter).unwrap();
        inner.save(&inner_path).unwrap();

        let projects = Projects::load(history.timeline(), &folder.0).unwrap();
        history.adopt_projects(&projects, &folder.0);
        // At film frame 31 the inner project is past its first clip's new end: the second one.
        let now = history.timeline().shot_at(31).unwrap();
        assert_eq!(now.clip.name, "b");
        assert!(history.undo());
        assert_eq!(history.timeline().shot_at(31).unwrap().clip.name, "b");
        let (_, clip, _) = history.timeline().clip(nest).unwrap();
        assert_eq!(clip.media.available.unwrap().duration, 120);
    }

    #[test]
    fn a_missing_nested_project_plays_as_missing_media() {
        let folder = Folder::new("missing");
        save_inner(&folder);
        let (outer, nest) = outer(&folder);
        let outer_path = folder.0.join("outer.otio");
        outer.save(&outer_path).unwrap();
        fs::remove_file(folder.0.join("parts/inner.otio")).unwrap();

        let outer = Timeline::load(&outer_path).unwrap();
        let (_, clip, _) = outer.clip(nest).unwrap();
        assert!(clip.media.is_project() && clip.media.project.is_none());
        let shot = outer.shot_at(30).unwrap();
        assert_eq!(shot.file(Some(&folder.0)), None);
        assert_eq!(outer.sounds(SAMPLE_RATE).len(), 1);
    }

    #[test]
    fn a_project_cannot_hold_itself() {
        let folder = Folder::new("loop");
        // first.otio uses second.otio, which uses first.otio.
        let reference = |path: &str| part(path, file(path, OUTER_RATE, 30), 0, 30);
        let mut first = Timeline::new("first", OUTER_RATE);
        place(&mut first, 0, 0, reference("second.otio"));
        first.save(&folder.0.join("first.otio")).unwrap();
        let mut second = Timeline::new("second", OUTER_RATE);
        place(&mut second, 0, 0, reference("first.otio"));
        second.save(&folder.0.join("second.otio")).unwrap();

        let error = Timeline::load(&folder.0.join("first.otio")).unwrap_err();
        assert!(
            error.to_string().contains("first.otio uses second.otio uses first.otio"),
            "{error}"
        );

        // What the app asks before putting a project into another.
        let inner_path = folder.0.join("parts/inner.otio");
        save_inner(&folder);
        let inner = Nested::load(&inner_path).unwrap();
        assert!(inner.holds(&inner_path));
        assert!(!inner.holds(&folder.0.join("first.otio")));
        let (outer, _) = outer(&folder);
        outer.save(&folder.0.join("outer.otio")).unwrap();
        let outer = Nested::load(&folder.0.join("outer.otio")).unwrap();
        assert!(outer.holds(&inner_path));
    }

    #[test]
    fn a_project_used_twice_is_loaded_once() {
        let folder = Folder::new("twice");
        save_inner(&folder);
        let (mut outer, nest) = outer(&folder);
        let (_, clip, _) = outer.clip(nest).unwrap();
        let again = part("again", clip.media.clone(), 0, 30);
        place(&mut outer, 0, 90, again);
        outer.save(&folder.0.join("outer.otio")).unwrap();

        let outer = Timeline::load(&folder.0.join("outer.otio")).unwrap();
        let projects: Vec<&Arc<Nested>> = outer
            .track(0)
            .unwrap()
            .clips()
            .filter_map(|(_, clip)| clip.media.project.as_ref())
            .collect();
        assert_eq!(projects.len(), 2);
        assert!(Arc::ptr_eq(projects[0], projects[1]));
    }

    /// What the timeline shows and plays, frame by frame and sound by sound, as text.
    fn what_plays(timeline: &Timeline) -> (Vec<String>, Vec<String>) {
        let pictures = (0..timeline.duration())
            .map(|frame| match timeline.shot_at(frame) {
                Some(shot) => format!("{}@{}", shot.clip.name, shot.media_frame),
                None => "-".to_string(),
            })
            .collect();
        let mut sounds: Vec<String> = timeline
            .sounds(SAMPLE_RATE)
            .iter()
            .map(|sound| {
                let at = (sound.begins, sound.ends, sound.media_sample);
                format!("{} {}..{} from {} x{}", sound.name, at.0, at.1, at.2, sound.gain)
            })
            .collect();
        // Mixed together, so the order they are found in does not matter.
        sounds.sort();
        (pictures, sounds)
    }

    /// A film at 30 fps: on the main track `x` 0..30 and `y` 30..60, then `z` 60..90; above
    /// them an overlay `o` at 40..50 at half volume. Returns the ids of x, y, z and o.
    fn film() -> (Timeline, [ClipId; 4]) {
        let mut film = Timeline::new("film", OUTER_RATE);
        let x = place(&mut film, 0, 0, part("x", file("x.mp4", OUTER_RATE, 300), 0, 30));
        let y = place(&mut film, 0, 30, part("y", file("y.mp4", OUTER_RATE, 300), 100, 30));
        let z = place(&mut film, 0, 60, part("z", file("z.mp4", OUTER_RATE, 300), 0, 30));
        let overlay = Edit::AddTrack {
            index: 1,
            kind: TrackKind::Video,
            name: "Overlay".to_string(),
        };
        film.apply(&overlay).unwrap();
        let o = place(&mut film, 1, 40, part("o", file("o.mp4", OUTER_RATE, 300), 5, 10));
        film.apply(&Edit::SetVolume { clip: o, volume: 0.5 }).unwrap();
        (film, [x, y, z, o])
    }

    #[test]
    fn a_compound_clip_plays_what_its_clips_played() {
        let (mut film, [_, y, z, o]) = film();
        let before = what_plays(&film);
        let chosen = [y, o];
        let inner = film.compound(&chosen, "Compound 1").unwrap();
        assert_eq!(inner.tracks().len(), 2);
        let media = Arc::new(Media::inside(inner));
        let compound = Edit::Compound {
            clips: chosen.to_vec(),
            media,
        };
        let id = film.apply(&compound).unwrap().unwrap();

        // One clip in place of two, on the main track, from y's start to y's end.
        let (track, clip, start) = film.clip(id).unwrap();
        assert_eq!((track, start, clip.duration), (0, 30, 30));
        assert_eq!(clip.name, "Compound 1");
        assert!(clip.media.is_inside() && clip.media.is_project());
        assert!(film.clip(y).is_none() && film.clip(o).is_none());
        assert!(film.track(1).unwrap().items().is_empty());
        assert_eq!(what_plays(&film), before);
        assert_eq!(film.next_picture_change(30), Some(40));
        assert_eq!(film.next_picture_change(40), Some(50));

        // Kept in the film's own file, and read back the same.
        let text = film.to_otio();
        assert!(text.contains("\"Stack.1\""), "{text}");
        let read = Timeline::from_otio(&text).unwrap();
        // Read back, clips are numbered afresh; all else is as it was.
        assert_eq!(read.to_otio(), text);
        assert_eq!(what_plays(&read), before);
        // The compound clip still sits before z.
        assert!(film.clip(z).is_some());
    }

    #[test]
    fn a_compound_clip_needs_room_on_its_track() {
        let (film, [x, _, z, _]) = film();
        // x and z, but not y between them on the same track.
        let refused = film.compound(&[x, z], "c");
        assert!(matches!(refused, Err(EditError::InTheWay(_))), "{refused:?}");
        assert_eq!(film.compound(&[], "c"), Err(EditError::NoClips));
    }

    #[test]
    fn edits_inside_a_compound_clip_are_one_undo_step() {
        let (film, [x, y, ..]) = film();
        let mut history = crate::History::new(film);
        let inner = history.timeline().compound(&[x, y], "c").unwrap();
        let compound = Edit::Compound {
            clips: vec![x, y],
            media: Arc::new(Media::inside(inner)),
        };
        let id = history.apply(&compound).unwrap().unwrap();
        let made = history.timeline().clone();

        // Stepping inside, taking the first clip out, and back out again.
        let (_, clip, _) = made.clip(id).unwrap();
        let mut inside = clip.media.project.as_ref().unwrap().timeline.clone();
        let first = inside.track(0).unwrap().clips().next().unwrap().1.id;
        inside.apply(&Edit::Remove { clip: first, ripple: true }).unwrap();
        let edited = Edit::SetMedia {
            clip: id,
            media: Arc::new(Media::inside(inside)),
        };
        history.apply(&edited).unwrap();
        // Where x was, y plays; the compound clip keeps its length, so its end shows nothing
        // (but the overlay, at 40..50, which is not in it).
        let shot = history.timeline().shot_at(0).unwrap();
        assert_eq!((shot.clip.name.as_str(), shot.media_frame), ("y", 100));
        assert_eq!(history.timeline().shot_at(35), None);
        assert_eq!(history.undo_label(), Some("Edit inside"));
        assert!(history.undo());
        assert_eq!(history.timeline(), &made);
        assert!(history.undo());
        assert!(history.timeline().clip(x).is_some());
    }

    #[test]
    fn a_project_edited_and_undone_is_the_same_as_before() {
        let (film, [x, ..]) = film();
        let mut history = crate::History::new(film.clone());
        assert!(history.timeline().same_as(&film));
        history.apply(&Edit::Remove { clip: x, ripple: false }).unwrap();
        assert!(!history.timeline().same_as(&film));
        assert!(history.undo());
        assert!(history.timeline().same_as(&film));
        // The same edit made again makes an equal project, with tracks of its own.
        history.redo();
        let mut again = film.clone();
        again.apply(&Edit::Remove { clip: x, ripple: false }).unwrap();
        assert!(history.timeline().same_as(&again));
        let mut renamed = film.clone();
        renamed.name = "other".to_string();
        assert!(!renamed.same_as(&film));
        // Media put back as it was, as stepping out of a compound clip with nothing changed
        // does, leaves it the same.
        let (_, clip, _) = film.clip(x).unwrap();
        let media = Arc::new((*clip.media).clone());
        let mut swapped = film.clone();
        swapped.apply(&Edit::SetMedia { clip: x, media }).unwrap();
        assert!(swapped.same_as(&film));
    }

    #[test]
    fn linked_projects_inside_a_compound_clip_are_loaded_and_taken_up() {
        let folder = Folder::new("inside");
        save_inner(&folder);
        let (outer, nest) = outer(&folder);
        // The linked project and the clip before it become a compound clip in the file.
        let first = outer.track(0).unwrap().clips().next().unwrap().1.id;
        let inner = outer.compound(&[first, nest], "both").unwrap();
        let mut film = outer.clone();
        let compound = Edit::Compound {
            clips: vec![first, nest],
            media: Arc::new(Media::inside(inner)),
        };
        film.apply(&compound).unwrap();
        let before = what_plays(&outer);
        assert_eq!(what_plays(&film), before);
        let path = folder.0.join("outer.otio");
        film.save(&path).unwrap();
        let film = Timeline::load(&path).unwrap();
        assert_eq!(what_plays(&film), before);

        // The linked project changes: the compound clip shows the change once taken up.
        let inner_path = folder.0.join("parts/inner.otio");
        let mut inner = Timeline::load(&inner_path).unwrap();
        let a = inner.track(0).unwrap().clips().next().unwrap().1.id;
        inner.apply(&Edit::Remove { clip: a, ripple: true }).unwrap();
        inner.save(&inner_path).unwrap();
        let mut history = crate::History::new(film);
        let shot = history.timeline().shot_at(30).unwrap();
        assert_eq!((shot.clip.name.as_str(), shot.media_frame), ("a", 60));
        let projects = Projects::load(history.timeline(), &folder.0).unwrap();
        history.adopt_projects(&projects, &folder.0);
        // The film plays the inner project from its second second on, which is now past its
        // end: b alone, a second long, is left.
        assert_eq!(history.timeline().shot_at(30), None);
        let (_, compound) = history.timeline().track(0).unwrap().clips().next().unwrap();
        let inside = &compound.media.project.as_ref().unwrap().timeline;
        let (_, linked) = inside.track(0).unwrap().clips().nth(1).unwrap();
        assert_eq!(linked.media.available.unwrap().duration, 60);
        // A project kept inside still cannot hold the one it is in.
        let holder = Nested::load(&path).unwrap();
        assert!(holder.holds(&inner_path));
    }

    #[test]
    fn relative_paths_are_made_absolute_for_a_file_elsewhere() {
        let (mut film, [x, y, ..]) = film();
        let inner = film.compound(&[x], "c").unwrap();
        film.apply(&Edit::Compound {
            clips: vec![x],
            media: Arc::new(Media::inside(inner)),
        })
        .unwrap();
        let home = std::env::temp_dir();
        film.make_paths_absolute(&home);
        let (_, clip, _) = film.clip(y).unwrap();
        assert_eq!(clip.media.path(), Some(home.join("y.mp4")));
        let shot = film.shot_at(0).unwrap();
        assert_eq!(shot.file(None), Some(home.join("x.mp4")));
    }
}
