use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::{Range, RangeInclusive};
use std::path::Path;
use std::sync::Arc;

use crate::Grade;
use crate::model::{
    Asset, CANVAS_SIDES, Clip, ClipId, Dips, Extras, FrameRange, Item, MAX_FRAMES, MOST_VOLUME, Media, PHOTO_SECONDS, PITCHES, Rate, SPEEDS, Soften, Timeline, Track, TrackKind,
    Vocals, VolumeProperty, is_in_folder, new_id, parent_folder, tidy_folder,
};
use crate::along::LeftBehind;
use crate::nest::Projects;
use crate::ripple::Fit;
use crate::animate::{TextAnimation, TextProperty};
use crate::grade::GradeProperty;
use crate::steady::Steady;
use crate::style::{Style, StyleProperty};
use crate::transform::{Keyframes, Transform};
use crate::title::Title;
use crate::transition::{Recipe, Transition};

/// A clip taken off its track to be moved with others, and where it was.
#[derive(Clone, Debug)]
pub struct Lifted {
    pub track: usize,
    pub start: i64,
    pub clip: Clip,
}

/// Puts clips on a track in one go, each to start at the frame given with it, in order. On a
/// magnetic one they go in one after another, at the cut nearest to the first's; on others none
/// may cover a clip there.
fn put_together(
    lane: &mut Track,
    clips: Vec<(i64, Clip)>,
    next_id: &mut u64,
) -> Result<(), EditError> {
    let Some((first, _)) = clips.first() else {
        return Ok(());
    };
    if lane.magnetic {
        let at = lane.borders().min_by_key(|border| (border - first).abs()).unwrap_or(0);
        let length: i64 = clips.iter().map(|(_, clip)| clip.duration).sum();
        check_span(at, length)?;
        let index = lane.cut_at(at, next_id);
        lane.items.splice(index..index, clips.into_iter().map(|(_, clip)| Item::Clip(clip)));
        lane.tidy();
        return Ok(());
    }
    for (start, clip) in &clips {
        check_span(*start, clip.duration)?;
    }
    // All of them in order of where they start, with the gaps between made anew.
    let mut at = 0;
    let mut all: Vec<(i64, Clip, bool)> = Vec::new();
    for item in lane.items.drain(..) {
        let length = item.duration();
        if let Item::Clip(clip) = item {
            all.push((at, clip, false));
        }
        at += length;
    }
    all.extend(clips.into_iter().map(|(start, clip)| (start, clip, true)));
    all.sort_by_key(|(start, ..)| *start);
    let mut end = 0;
    let mut last: Option<(ClipId, bool)> = None;
    for (start, clip, moved) in all {
        if start < end {
            let stays = last.filter(|(_, moved)| !moved).map_or(clip.id, |(id, _)| id);
            return Err(EditError::InTheWay(stays));
        }
        lane.items.push(Item::Gap(start - end));
        end = start + clip.duration;
        last = Some((clip.id, moved));
        lane.items.push(Item::Clip(clip));
    }
    lane.tidy();
    Ok(())
}

/// The most frames two clips can be pushed into each other for a crossfade: something of the
/// first stays before it, besides its own way in, and it is over by the end of the second.
pub fn most_crossed(first: &Clip, second: &Clip) -> i64 {
    let way_in = first.transition_in.map_or(0, |way| way.duration);
    (first.duration - way_in.max(1)).min(second.duration).max(0)
}

/// How many edits can be undone; older ones are forgotten.
const MAX_UNDO_STEPS: usize = 500;

/// A change to a timeline. Every change the user can make is one of these, so everything can be
/// undone the same way.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// Adds an empty track; `index` 0 is the bottom of the stack.
    AddTrack {
        index: usize,
        kind: TrackKind,
        name: String,
    },
    RemoveTrack {
        index: usize,
    },
    /// Moves a track up or down the stack, to be number `to`; those between make room.
    MoveTrack {
        from: usize,
        to: usize,
    },
    /// Puts a new clip on a track, starting at frame `at`.
    Place {
        track: usize,
        at: i64,
        clip: NewClip,
        mode: Placement,
    },
    /// Puts a copy of a clip on a track, starting at frame `at`, as [`Edit::Place`] does: with
    /// all it has (its words, look, speed, keyframes), under an id of its own.
    PlaceCopy {
        track: usize,
        at: i64,
        clip: Box<Clip>,
        mode: Placement,
    },
    /// Cuts the clip playing at frame `at` in two.
    Split {
        track: usize,
        at: i64,
    },
    /// Moves one edge of a clip by `frames`, later when positive. With `ripple` the clips after
    /// it move along and the clip stays where it starts; without, they stay put and the edge
    /// can only move through empty space.
    Trim {
        clip: ClipId,
        edge: Edge,
        frames: i64,
        ripple: bool,
    },
    /// Takes a clip off the timeline. With `ripple` what follows closes up, otherwise a gap is
    /// left.
    Remove {
        clip: ClipId,
        ripple: bool,
    },
    /// Takes a clip out as [`Edit::Remove`] does and puts it at frame `at` of a track as
    /// [`Edit::Place`] does. `at` counts after the clip was taken out.
    Move {
        clip: ClipId,
        track: usize,
        at: i64,
        mode: Placement,
        ripple: bool,
    },
    /// Moves clips together, each `by` frames later (earlier below nought) and `lanes` tracks up,
    /// keeping their places against each other. On a magnetic track those from one track go in
    /// one after another, at the cut nearest to where the first would start. Refused where one
    /// would cover a clip that stays.
    MoveTogether {
        clips: Vec<ClipId>,
        by: i64,
        lanes: i64,
    },
    /// Moves a clip as [`Edit::Move`] does and pushes it into the one it comes to touch, for a
    /// crossfade (see `Transition::overlap`). `at` is where it starts when they only touch;
    /// from there it goes `before` frames into the clip that ends there, or `after` frames
    /// into the one that starts where it ends.
    Cross {
        clip: ClipId,
        track: usize,
        at: i64,
        ripple: bool,
        before: i64,
        after: i64,
    },
    /// Lets what a clip's media leaves see-through be seen through, or makes its pictures
    /// cover whole (see [`Clip::transparency`]).
    SetTransparency {
        clip: ClipId,
        on: bool,
    },
    /// Takes the voice out of a clip's sound, or leaves it alone (see [`Vocals`]).
    SetVocals {
        clip: ClipId,
        vocals: Vocals,
    },
    /// Raises a clip's sound by some semitones, or lowers it, on top of what its speed does.
    SetPitch {
        clip: ClipId,
        pitch: f32,
    },
    /// Sets for how many frames a clip's sound comes up at its start and goes down at its end.
    SetFades {
        clip: ClipId,
        fade_in: i64,
        fade_out: i64,
    },
    /// Turns down moments of a clip that would be too loud once raised, or leaves them.
    /// Takes the shake out of a clip's picture, or no longer.
    SetSteady {
        clip: ClipId,
        steady: Option<Steady>,
    },
    /// Softens the S and P sounds of a voice in a clip.
    SetSoften {
        clip: ClipId,
        soften: Soften,
    },
    SetLimit {
        clip: ClipId,
        on: bool,
    },
    /// Has a clip go along with the one it starts over from now on, or no longer.
    SetAttached {
        clip: ClipId,
        on: bool,
    },
    /// Moves clips to other places on their own tracks, and markers (from, to), to go along with
    /// what was under them: see [`Timeline::left_behind`].
    MoveAlong {
        clips: Vec<(ClipId, i64)>,
        markers: Vec<(i64, i64)>,
    },
    /// Notes how a clip's volume keyframes were made to turn it down under a voice.
    SetDips {
        clip: ClipId,
        dips: Option<Dips>,
    },
    /// Sets how loud a clip's sound plays: 1 as recorded, 0 silent.
    SetVolume {
        clip: ClipId,
        volume: f32,
    },
    /// Silences a track's sound, or lets it be heard again. Its pictures are not affected.
    SetMuted {
        track: usize,
        muted: bool,
    },
    /// Sets how loud a track's sound plays, on top of its clips' own volumes: 1 as it is.
    SetTrackVolume {
        track: usize,
        volume: f32,
    },
    /// Takes a track's pictures out of the film, or shows them again, which also switches on a
    /// track another program switched off. Hiding does not affect its sound.
    SetHidden {
        track: usize,
        hidden: bool,
    },
    /// Places a clip's picture in the frame (see [`Transform`]); the numbers that have
    /// keyframes go by those instead.
    SetTransform {
        clip: ClipId,
        transform: Transform,
    },
    /// Changes a clip's colour and filters (see [`Grade`]); every setting within its range.
    SetGrade {
        clip: ClipId,
        grade: Grade,
    },
    /// Plays a clip's media faster or slower (see [`Clip::speed`]), within [`SPEEDS`]. The
    /// clip gets longer or shorter to play the same stretch of it, as far as the media lasts;
    /// on a magnetic track what follows moves along, elsewhere a longer clip needs the room.
    SetSpeed {
        clip: ClipId,
        speed: f64,
    },
    /// Gives a clip a way in over the one before it, or at its end a way out off what is below
    /// it, or takes it away.
    SetTransition {
        clip: ClipId,
        edge: Edge,
        transition: Option<Transition>,
    },
    /// Gives a clip its shadows and lines, and their keyframes, in place of those it had.
    SetStyle {
        clip: ClipId,
        style: Style,
        keyframes: Keyframes<StyleProperty>,
    },
    /// Gives a clip these keyframes for its volume, in place of those it had.
    SetVolumeKeys {
        clip: ClipId,
        keyframes: Keyframes<VolumeProperty>,
    },
    /// Gives the film this width and height; with None it takes the first clip's.
    SetCanvas {
        size: Option<(u32, u32)>,
    },
    /// Gives a clip these keyframes for its colour's sliders, in place of those it had.
    SetGradeKeys {
        clip: ClipId,
        keyframes: Keyframes<GradeProperty>,
    },
    /// Gives a text clip its animators, and their keyframes, in place of those it had.
    SetAnimation {
        clip: ClipId,
        animation: TextAnimation,
        keyframes: Keyframes<TextProperty>,
    },
    /// Turns the project's light (see `Timeline::light`) to this many degrees.
    SetLight {
        angle: f32,
    },
    /// Gives a clip these keyframes, in place of those it had (see [`Keyframes::is_valid`]).
    SetKeyframes {
        clip: ClipId,
        keyframes: Keyframes,
    },
    /// Makes a track's clips keep together, or go where they are put (see
    /// [`Track::magnetic`]). The clips already on it stay where they are.
    SetMagnetic {
        track: usize,
        magnetic: bool,
    },
    /// Puts a marker at a frame, or names the one there; without a name, takes it away.
    SetMarker {
        frame: i64,
        name: Option<String>,
    },
    MoveMarker {
        from: i64,
        to: i64,
    },
    /// Takes time out of the film on every track but those kept (see the `ripple` module). The
    /// ranges can be many, in any order.
    RemoveTime {
        ranges: Vec<(i64, i64)>,
        keep: Vec<usize>,
        fit: Fit,
    },
    /// Puts empty time in at a frame, on every track but those kept.
    InsertTime {
        at: i64,
        frames: i64,
        keep: Vec<usize>,
    },
    /// Says that a track holds music, or that it does not, or leaves it to how it looks.
    SetMusic {
        track: usize,
        on: Option<bool>,
    },
    /// Says that a track holds subtitles, or that it does not, or leaves it to how it looks.
    SetSubtitles {
        track: usize,
        on: Option<bool>,
    },
    /// Turns clips into one that plays them: a compound clip. `media` is the project made of
    /// them by [`Timeline::compound`], kept inside this one or saved as a file of its own. The
    /// clips are taken off and the compound clip covers the time from the first one's start
    /// to the last one's end, on the lowest track any of them is on.
    Compound {
        clips: Vec<ClipId>,
        media: Arc<Media>,
    },
    /// Gives a clip other media to play, such as the project kept inside it, edited.
    SetMedia {
        clip: ClipId,
        media: Arc<Media>,
    },
    /// Makes clips play another file. All else of them stays: where they are, their length, the
    /// place in the file they start from, speed, keyframes, looks and transitions. Refused
    /// where the new file ends before a clip does. In the project's media the new file is added
    /// or, with `old`, takes the place of that one.
    Replace {
        clips: Vec<ClipId>,
        old: Option<Arc<Media>>,
        with: Asset,
        /// Where in the new file they start instead, as `Clip::source_start` counts.
        start: Option<i64>,
    },
    /// Puts media at hand in the project without placing it; what is there already stays once.
    AddAssets {
        assets: Vec<Asset>,
    },
    /// Takes the media at this place in [`Timeline::assets`] out again. Clips playing it stay.
    RemoveAsset {
        index: usize,
    },
    /// Puts media in a folder of the media panel, made if need be; empty for the top. What only
    /// clips have so far is put at hand there.
    MoveAssets {
        assets: Vec<Asset>,
        folder: String,
    },
    /// Makes a folder in the media panel.
    AddFolder {
        path: String,
    },
    /// Gives a folder another path, with all that is in it: another name, or another place.
    RenameFolder {
        from: String,
        to: String,
    },
    /// Takes a folder away. What is in it goes to the one it was in.
    RemoveFolder {
        path: String,
    },
    /// Runs the timeline at another frame rate; everything on it stays when it was, to the
    /// nearest frame.
    SetRate {
        rate: Rate,
        /// Kept whatever clips come; else the first of them brings its own.
        chosen: bool,
    },
    /// Several edits made as one, to undo as one.
    Many {
        label: &'static str,
        edits: Vec<Edit>,
    },
}

impl Edit {
    /// Whether it puts time in or takes it out on every track it is told to: what stays then is
    /// meant to.
    pub fn is_of_all_tracks(&self) -> bool {
        match self {
            Self::RemoveTime { .. } | Self::InsertTime { .. } | Self::MoveAlong { .. } => true,
            Self::Many { edits, .. } => edits.iter().any(Self::is_of_all_tracks),
            _ => false,
        }
    }

    /// What the edit is called in the undo menu.
    pub fn label(&self) -> &'static str {
        match self {
            Self::AddTrack { .. } => "Add track",
            Self::RemoveTrack { .. } => "Remove track",
            Self::MoveTrack { .. } => "Move track",
            Self::Place { .. } => "Add clip",
            Self::PlaceCopy { .. } => "Paste",
            Self::Split { .. } => "Split",
            Self::Trim { .. } => "Trim",
            Self::Remove { .. } => "Delete",
            Self::Move { .. } => "Move",
            Self::MoveTogether { .. } => "Move clips",
            Self::Cross { .. } => "Crossfade",
            Self::SetVolume { .. } => "Volume",
            Self::SetVocals { .. } => "Vocals",
            Self::SetPitch { .. } => "Pitch",
            Self::SetFades { .. } => "Fades",
            Self::SetSteady { .. } => "Stabilize",
            Self::SetSoften { .. } => "Soften voice",
            Self::SetLimit { .. } => "Limit peaks",
            Self::SetDips { .. } => "Dip under voice",
            Self::SetTransparency { on: true, .. } => "Use transparency",
            Self::SetTransparency { on: false, .. } => "Ignore transparency",
            Self::SetTrackVolume { .. } => "Track volume",
            Self::MoveAlong { .. } => "Move along",
            Self::SetAttached { on: true, .. } => "Attach",
            Self::SetAttached { on: false, .. } => "Detach",
            Self::SetMuted { muted: true, .. } => "Mute",
            Self::SetMuted { muted: false, .. } => "Unmute",
            Self::SetHidden { hidden: true, .. } => "Hide track",
            Self::SetHidden { hidden: false, .. } => "Show track",
            Self::SetTransform { .. } => "Transform",
            Self::SetKeyframes { .. } => "Keyframes",
            Self::SetStyle { .. } => "Shadow and lines",
            Self::SetLight { .. } => "Light",
            Self::SetAnimation { .. } => "Text animation",
            Self::SetGradeKeys { .. } => "Colour keyframes",
            Self::SetVolumeKeys { .. } => "Volume keyframes",
            Self::SetCanvas { .. } => "Canvas",
            Self::SetTransition { .. } => "Transition",
            Self::SetSpeed { .. } => "Speed",
            Self::SetGrade { .. } => "Colour",
            Self::SetMagnetic { magnetic: true, .. } => "Magnetic track",
            Self::SetMagnetic { magnetic: false, .. } => "Free track",
            Self::SetSubtitles { .. } => "Subtitles",
            Self::SetMusic { .. } => "Music",
            Self::RemoveTime { .. } => "Take out time",
            Self::InsertTime { .. } => "Add time",
            Self::SetMarker { name: Some(_), .. } => "Marker",
            Self::SetMarker { name: None, .. } => "Remove marker",
            Self::MoveMarker { .. } => "Move marker",
            Self::Compound { .. } => "Compound clip",
            Self::SetMedia { .. } => "Edit inside",
            Self::Replace { .. } => "Replace file",
            Self::AddAssets { .. } => "Import",
            Self::RemoveAsset { .. } => "Remove from media",
            Self::MoveAssets { .. } => "Move media",
            Self::AddFolder { .. } => "New folder",
            Self::RenameFolder { .. } => "Rename folder",
            Self::RemoveFolder { .. } => "Remove folder",
            Self::SetRate { .. } => "Frame rate",
            Self::Many { label, .. } => label,
        }
    }
}

/// A clip that is not on the timeline yet.
#[derive(Clone, Debug, PartialEq)]
pub struct NewClip {
    pub name: String,
    pub media: Arc<Media>,
    /// Where in the media it begins: timeline frames after the media's first frame.
    pub source_start: i64,
    /// Length in timeline frames.
    pub duration: i64,
}

impl NewClip {
    /// All of `media`, on a timeline running at `timeline_rate`; of a photo, [`PHOTO_SECONDS`].
    /// None when the media's length is unknown or less than one timeline frame.
    pub fn whole(name: impl Into<String>, media: Arc<Media>, timeline_rate: Rate) -> Option<Self> {
        let duration = if media.is_photo() {
            ((PHOTO_SECONDS * timeline_rate.as_f64()).round() as i64).max(1)
        } else {
            media.rate.rescale(media.available?.duration, timeline_rate)
        };
        (duration > 0).then(|| Self {
            name: name.into(),
            media,
            source_start: 0,
            duration,
        })
    }

    /// All of an asset, on a timeline running at `timeline_rate`, named after its file. None
    /// when its length is unknown or less than one frame.
    pub fn from_asset(asset: &Asset, timeline_rate: Rate) -> Option<Self> {
        let media = &asset.media;
        let name = match media.path() {
            Some(path) => path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            None => media.name.clone(),
        };
        let media = match media.available {
            // Sound has no frames of its own: counted at this timeline's rate, up to its end.
            Some(available) if asset.sound && media.rate != timeline_rate => Arc::new(Media {
                rate: timeline_rate,
                available: Some(FrameRange {
                    start: 0,
                    duration: media.rate.rescale_up(available.duration, timeline_rate),
                }),
                ..Media::clone(media)
            }),
            _ => media.clone(),
        };
        Self::whole(name, media, timeline_rate)
    }

    /// A text clip `duration` timeline frames long, on a timeline running at `timeline_rate`.
    pub fn title(title: Title, duration: i64, timeline_rate: Rate) -> Self {
        Self {
            name: title.label(),
            media: Arc::new(Media::from_title(title, timeline_rate)),
            source_start: 0,
            duration: duration.max(1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Everything from that frame on moves later to make room.
    Insert,
    /// Whatever was in the way is cut away.
    Overwrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// Why an edit was refused. The timeline is unchanged.
#[derive(Clone, Debug, PartialEq)]
pub enum EditError {
    NoSuchTrack(usize),
    NoSuchClip(ClipId),
    /// A frame or length outside what a timeline can hold.
    OutOfBounds,
    /// No clip plays at the frame to split at, or one begins exactly there.
    NothingToSplit,
    /// There is no imported media at that place in the list.
    NoSuchAsset(usize),
    NoSuchFolder,
    /// A folder is there already, by that name whatever its capitals, or it would go in itself.
    FolderTaken,
    /// The frame rate cannot change once there are clips.
    /// The edge cannot move that far; these are the amounts it can move.
    TrimTooFar { allowed: RangeInclusive<i64> },
    /// An edit of chosen clips was given none.
    NoClips,
    /// The file to put in ends before a clip does: by how many frames at most, and for how many
    /// clips.
    TooShort { frames: i64, clips: usize },
    /// The file to put in has sound alone, and a clip is on a video track.
    NoPictures,
    /// This clip stands where the compound clip would go, and is not one of its clips.
    InTheWay(ClipId),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchTrack(index) => write!(f, "there is no track {index}"),
            Self::NoSuchClip(_) => f.write_str("the clip is no longer on the timeline"),
            Self::OutOfBounds => f.write_str("that is outside the timeline"),
            Self::NoSuchAsset(_) => f.write_str("that media is no longer in the project"),
            Self::NoSuchFolder => f.write_str("that folder is no longer in the project"),
            Self::FolderTaken => f.write_str("there is a folder with that name already"),
            Self::NothingToSplit => f.write_str("there is no clip to split there"),
            Self::TrimTooFar { allowed } => write!(
                f,
                "the edge can move between {} and {} frames",
                allowed.start(),
                allowed.end()
            ),
            Self::NoClips => f.write_str("no clips are selected"),
            Self::TooShort { frames, clips: 1 } => {
                write!(f, "that file is {frames} frames too short for the clip: trim the clip first")
            }
            Self::TooShort { frames, clips } => write!(
                f,
                "that file is too short for {clips} of the clips, by up to {frames} frames: trim them first"
            ),
            Self::NoPictures => f.write_str("that file has only sound, and the clip is on a video track"),
            Self::InTheWay(_) => f.write_str("another clip is in the way on that track"),
        }
    }
}

impl std::error::Error for EditError {}

impl Timeline {
    /// Makes the change, or refuses and leaves the timeline as it was. Returns the clip the
    /// edit created, if it created one: the placed clip, or the second half of a split. Clips that are
    /// attached go along with those they are over.
    pub fn apply(&mut self, edit: &Edit) -> Result<Option<ClipId>, EditError> {
        // Tracks are shared between copies, so working on a copy costs little and a refused
        // edit cannot leave half its work behind.
        let mut edited = self.clone();
        let created = edited.perform(edit)?;
        if !edit.is_of_all_tracks() {
            edited.follow(self);
        }
        *self = edited;
        Ok(created)
    }

    fn perform(&mut self, edit: &Edit) -> Result<Option<ClipId>, EditError> {
        match edit {
            Edit::AddTrack { index, kind, name } => {
                if *index > self.tracks.len() {
                    return Err(EditError::NoSuchTrack(*index));
                }
                self.tracks
                    .insert(*index, Arc::new(Track::new(*kind, name.clone())));
                Ok(None)
            }
            Edit::RemoveTrack { index } => {
                if *index >= self.tracks.len() {
                    return Err(EditError::NoSuchTrack(*index));
                }
                self.tracks.remove(*index);
                Ok(None)
            }
            Edit::MoveTrack { from, to } => {
                if let Some(missing) = [*from, *to].into_iter().find(|index| *index >= self.tracks.len()) {
                    return Err(EditError::NoSuchTrack(missing));
                }
                let track = self.tracks.remove(*from);
                self.tracks.insert(*to, track);
                Ok(None)
            }
            Edit::Place {
                track,
                at,
                clip,
                mode,
            } => {
                check_span(*at, clip.duration)?;
                let clip = Clip {
                    id: new_id(&mut self.next_id),
                    name: clip.name.clone(),
                    media: clip.media.clone(),
                    source_start: clip.source_start,
                    duration: clip.duration,
                    enabled: true,
                    volume: 1.0,
                    volume_keys: Keyframes::default(),
                    transform: Transform::IDENTITY,
                    keyframes: Keyframes::default(),
                    transition_in: None,
                    transition_out: None,
                    speed: 1.0,
                    grade: Grade::NEUTRAL,
                    grade_keys: Keyframes::default(),
                    style: Style::NONE,
                    style_keys: Keyframes::default(),
                    animation: TextAnimation::NONE,
                    animation_keys: Keyframes::default(),
                    transparency: true,
                    vocals: Vocals::Keep,
                    pitch: 0.0,
                    fade_in: 0,
                    fade_out: 0,
                    limit: false,
                    soften: Soften::default(),
                    attached: false,
                    dips: None,
                    steady: None,
                    extras: Extras::default(),
                };
                let id = clip.id;
                self.place(*track, *at, clip, *mode)?;
                Ok(Some(id))
            }
            Edit::PlaceCopy {
                track,
                at,
                clip,
                mode,
            } => {
                check_span(*at, clip.duration)?;
                let mut clip = Clip::clone(clip);
                clip.id = new_id(&mut self.next_id);
                let id = clip.id;
                self.place(*track, *at, clip, *mode)?;
                Ok(Some(id))
            }
            Edit::Split { track, at } => {
                let next_id = &mut self.next_id;
                let track = self
                    .tracks
                    .get_mut(*track)
                    .ok_or(EditError::NoSuchTrack(*track))?;
                let (index, start) = track
                    .placed()
                    .enumerate()
                    .find(|(_, (start, item))| (*start..*start + item.duration()).contains(at))
                    .map(|(index, (start, _))| (index, start))
                    .ok_or(EditError::NothingToSplit)?;
                if start == *at || matches!(track.items[index], Item::Gap(_)) {
                    return Err(EditError::NothingToSplit);
                }
                let track = Arc::make_mut(track);
                let rest = track.items[index].split_off(*at - start, next_id);
                let created = match &rest {
                    Item::Clip(clip) => Some(clip.id),
                    Item::Gap(_) => None,
                };
                track.items.insert(index + 1, rest);
                Ok(created)
            }
            Edit::Trim {
                clip,
                edge,
                frames,
                ripple,
            } => {
                let allowed = self
                    .trim_range(*clip, *edge, *ripple)
                    .ok_or(EditError::NoSuchClip(*clip))?;
                if !allowed.contains(frames) {
                    return Err(EditError::TrimTooFar { allowed });
                }
                let (track, index) = self.locate(*clip)?;
                Arc::make_mut(&mut self.tracks[track]).trim(index, *edge, *frames, *ripple);
                Ok(None)
            }
            Edit::Remove { clip, ripple } => {
                self.lift(*clip, *ripple)?;
                Ok(None)
            }
            Edit::Move {
                clip,
                track,
                at,
                mode,
                ripple,
            } => {
                if *track >= self.tracks.len() {
                    return Err(EditError::NoSuchTrack(*track));
                }
                let moved = self.lift(*clip, *ripple)?;
                check_span(*at, moved.duration)?;
                self.place(*track, *at, moved, *mode)?;
                Ok(None)
            }
            Edit::MoveTogether { clips, by, lanes } => {
                // Those from each track go to one track, in order.
                let mut lifted = self.lift_all(clips)?.into_iter().peekable();
                while let Some(first) = lifted.next() {
                    let from = first.track;
                    let mut group = vec![(first.start + by, first.clip)];
                    while let Some(next) = lifted.next_if(|next| next.track == from) {
                        group.push((next.start + by, next.clip));
                    }
                    let to = usize::try_from(from as i64 + lanes).unwrap_or(usize::MAX);
                    let kind = self.tracks[from].kind;
                    let lane = self.tracks.get_mut(to).ok_or(EditError::NoSuchTrack(to))?;
                    if lane.kind != kind {
                        return Err(EditError::OutOfBounds);
                    }
                    put_together(Arc::make_mut(lane), group, &mut self.next_id)?;
                }
                Ok(None)
            }
            Edit::Cross { clip, track, at, ripple, before, after } => {
                self.cross(*clip, *track, *at, *ripple, (*before, *after))?;
                Ok(None)
            }
            Edit::SetVolume { clip, volume } => {
                if !volume.is_finite() || *volume < 0.0 {
                    return Err(EditError::OutOfBounds);
                }
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    clip.volume = *volume;
                }
                Ok(None)
            }
            Edit::SetVocals { clip, vocals } => {
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    clip.vocals = *vocals;
                }
                Ok(None)
            }
            Edit::SetPitch { clip, pitch } => {
                if !PITCHES.contains(pitch) {
                    return Err(EditError::OutOfBounds);
                }
                self.alter(*clip, |clip| clip.pitch = *pitch)
            }
            Edit::SetFades { clip, fade_in, fade_out } => {
                if !(0..=MAX_FRAMES).contains(fade_in) || !(0..=MAX_FRAMES).contains(fade_out) {
                    return Err(EditError::OutOfBounds);
                }
                self.alter(*clip, |clip| (clip.fade_in, clip.fade_out) = (*fade_in, *fade_out))
            }
            Edit::SetDips { clip, dips } => self.alter(*clip, |clip| clip.dips = dips.clone()),
            Edit::SetSteady { clip, steady } => self.alter(*clip, |clip| clip.steady = steady.clone()),
            Edit::SetSoften { clip, soften } => {
                if !soften.is_valid() {
                    return Err(EditError::OutOfBounds);
                }
                self.alter(*clip, |clip| clip.soften = *soften)
            }
            Edit::SetLimit { clip, on } => self.alter(*clip, |clip| clip.limit = *on),
            Edit::SetTransparency { clip, on } => {
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    clip.transparency = *on;
                }
                Ok(None)
            }
            Edit::SetAttached { clip, on } => self.alter(*clip, |clip| clip.attached = *on),
            Edit::MoveAlong { clips, markers } => self.move_along(clips, markers).map(|()| None),
            Edit::SetTrackVolume { track, volume } => {
                let track = self.tracks.get_mut(*track).ok_or(EditError::NoSuchTrack(*track))?;
                if !(0.0..=MOST_VOLUME).contains(volume) {
                    return Err(EditError::OutOfBounds);
                }
                Arc::make_mut(track).volume = *volume;
                Ok(None)
            }
            Edit::SetMuted { track, muted } => {
                let track = self
                    .tracks
                    .get_mut(*track)
                    .ok_or(EditError::NoSuchTrack(*track))?;
                Arc::make_mut(track).muted = *muted;
                Ok(None)
            }
            Edit::SetTransform { clip, transform } => {
                if !transform.is_valid() {
                    return Err(EditError::OutOfBounds);
                }
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    clip.transform = *transform;
                }
                Ok(None)
            }
            Edit::SetGrade { clip, grade } => {
                if !grade.is_valid() {
                    return Err(EditError::OutOfBounds);
                }
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    clip.grade = *grade;
                }
                Ok(None)
            }
            Edit::SetSpeed { clip, speed } => {
                if !SPEEDS.contains(speed) {
                    return Err(EditError::OutOfBounds);
                }
                let (track, index) = self.locate(*clip)?;
                let magnetic = self.tracks[track].magnetic;
                let rate = self.rate;
                let id = *clip;
                let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index]
                else {
                    return Err(EditError::NoSuchClip(id));
                };
                // The same stretch of media, played at the new speed, as far as the media goes.
                let wanted = (clip.duration as f64 * clip.speed / speed).round().max(1.0) as i64;
                let length = clip
                    .longest_at(*speed, rate)
                    .map_or(wanted, |longest| wanted.min(longest));
                let change = length - clip.duration;
                clip.speed = *speed;
                for way in [&mut clip.transition_in, &mut clip.transition_out].into_iter().flatten() {
                    way.duration = way.duration.min(length);
                }
                let allowed = self
                    .trim_range(id, Edge::End, magnetic)
                    .ok_or(EditError::NoSuchClip(id))?;
                if !allowed.contains(&change) {
                    let next = self.tracks[track].items[index + 1..]
                        .iter()
                        .find_map(|item| match item {
                            Item::Clip(clip) => Some(clip.id),
                            Item::Gap(_) => None,
                        });
                    return Err(next.map_or(EditError::OutOfBounds, EditError::InTheWay));
                }
                Arc::make_mut(&mut self.tracks[track]).trim(index, Edge::End, change, magnetic);
                Ok(None)
            }
            Edit::SetTransition { clip, edge, transition } => {
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    let most = clip.duration;
                    if transition.is_some_and(|way| {
                        way.duration < 1 || way.duration > most || !way.recipe.is_valid()
                    }) {
                        return Err(EditError::OutOfBounds);
                    }
                    match edge {
                        Edge::Start => clip.transition_in = *transition,
                        // Crossing into a clip is that clip's way in.
                        Edge::End => {
                            clip.transition_out = transition.map(|way| Transition { overlap: false, ..way });
                        }
                    }
                }
                Ok(None)
            }
            Edit::SetStyle {
                clip,
                style,
                keyframes,
            } => {
                if !style.is_valid() || !keyframes.is_valid() {
                    return Err(EditError::OutOfBounds);
                }
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    clip.style = *style;
                    clip.style_keys = keyframes.clone();
                }
                Ok(None)
            }
            Edit::SetAnimation {
                clip,
                animation,
                keyframes,
            } => {
                if !animation.is_valid() || !keyframes.is_valid() {
                    return Err(EditError::OutOfBounds);
                }
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    clip.animation = *animation;
                    clip.animation_keys = keyframes.clone();
                }
                Ok(None)
            }
            Edit::SetGradeKeys { clip, keyframes } => {
                if !keyframes.is_valid() {
                    return Err(EditError::OutOfBounds);
                }
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    clip.grade_keys = keyframes.clone();
                }
                Ok(None)
            }
            Edit::SetVolumeKeys { clip, keyframes } => {
                if !keyframes.is_valid() {
                    return Err(EditError::OutOfBounds);
                }
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    clip.volume_keys = keyframes.clone();
                }
                Ok(None)
            }
            Edit::SetCanvas { size } => {
                // Even, as films' sides are.
                let size = size.map(|(width, height)| (width & !1, height & !1));
                if size.is_some_and(|(width, height)| !CANVAS_SIDES.contains(&width) || !CANVAS_SIDES.contains(&height)) {
                    return Err(EditError::OutOfBounds);
                }
                self.canvas = size;
                Ok(None)
            }
            Edit::AddAssets { assets } => {
                for asset in assets {
                    if !self.assets.iter().any(|kept| kept.is_same(&asset.media)) {
                        self.add_folder(&asset.folder);
                        self.assets.push(asset.clone());
                    }
                }
                Ok(None)
            }
            Edit::RemoveAsset { index } => {
                if *index >= self.assets.len() {
                    return Err(EditError::NoSuchAsset(*index));
                }
                self.assets.remove(*index);
                Ok(None)
            }
            Edit::MoveAssets { assets, folder } => {
                let folder = tidy_folder(folder);
                self.add_folder(&folder);
                for asset in assets {
                    match self.assets.iter_mut().find(|kept| kept.is_same(&asset.media)) {
                        Some(kept) => kept.folder = folder.clone(),
                        None => self.assets.push(Asset { folder: folder.clone(), ..asset.clone() }),
                    }
                }
                Ok(None)
            }
            Edit::AddFolder { path } => {
                let path = tidy_folder(path);
                if path.is_empty() || self.folder_like(&path).is_some() {
                    return Err(EditError::FolderTaken);
                }
                self.add_folder(&path);
                Ok(None)
            }
            Edit::RenameFolder { from, to } => {
                let to = tidy_folder(to);
                if !self.folders.contains(from) {
                    return Err(EditError::NoSuchFolder);
                }
                // Changing only its capitals finds the folder itself.
                let taken = self.folder_like(&to).is_some_and(|found| found != from);
                if to.is_empty() || taken || (to != *from && is_in_folder(&to, from)) {
                    return Err(EditError::FolderTaken);
                }
                self.move_folder(from, &to);
                Ok(None)
            }
            Edit::RemoveFolder { path } => {
                if !self.folders.contains(path) {
                    return Err(EditError::NoSuchFolder);
                }
                self.folders.retain(|folder| folder != path);
                self.move_folder(path, parent_folder(path));
                Ok(None)
            }
            Edit::SetRate { rate, chosen } => {
                self.set_rate(*rate, *chosen)?;
                Ok(None)
            }
            Edit::SetLight { angle } => {
                if !angle.is_finite() {
                    return Err(EditError::OutOfBounds);
                }
                self.light = (angle + 180.0).rem_euclid(360.0) - 180.0;
                Ok(None)
            }
            Edit::SetKeyframes { clip, keyframes } => {
                if !keyframes.is_valid() {
                    return Err(EditError::OutOfBounds);
                }
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    clip.keyframes = keyframes.clone();
                }
                Ok(None)
            }
            Edit::SetHidden { track, hidden } => {
                let track = self
                    .tracks
                    .get_mut(*track)
                    .ok_or(EditError::NoSuchTrack(*track))?;
                let track = Arc::make_mut(track);
                track.hidden = *hidden;
                track.enabled |= !*hidden;
                Ok(None)
            }
            Edit::SetMagnetic { track, magnetic } => {
                let track = self
                    .tracks
                    .get_mut(*track)
                    .ok_or(EditError::NoSuchTrack(*track))?;
                Arc::make_mut(track).magnetic = *magnetic;
                Ok(None)
            }
            Edit::SetMusic { track, on } => {
                let track = self.tracks.get_mut(*track).ok_or(EditError::NoSuchTrack(*track))?;
                Arc::make_mut(track).music = *on;
                Ok(None)
            }
            Edit::RemoveTime { ranges, keep, fit } => self.remove_time(ranges, keep, *fit).map(|()| None),
            Edit::InsertTime { at, frames, keep } => self.insert_time(*at, *frames, keep).map(|()| None),
            Edit::SetMarker { frame, name } => {
                if !(0..=MAX_FRAMES).contains(frame) {
                    return Err(EditError::OutOfBounds);
                }
                self.set_marker(*frame, name.as_deref());
                Ok(None)
            }
            Edit::MoveMarker { from, to } => {
                if !(0..=MAX_FRAMES).contains(to) {
                    return Err(EditError::OutOfBounds);
                }
                // One already there makes way.
                if from != to {
                    self.set_marker(*to, None);
                }
                self.move_markers(|frame| Some(if frame == *from { *to } else { frame }));
                Ok(None)
            }
            Edit::SetSubtitles { track, on } => {
                let track = self.tracks.get_mut(*track).ok_or(EditError::NoSuchTrack(*track))?;
                Arc::make_mut(track).subtitles = *on;
                Ok(None)
            }
            Edit::Compound { clips, media } => {
                let (track, start, duration) = self.compound_place(clips)?;
                let mut taken = Vec::new();
                for id in clips {
                    if !taken.contains(id) {
                        self.take(*id, false)?;
                        taken.push(*id);
                    }
                }
                let name = media
                    .project
                    .as_ref()
                    .map_or_else(|| media.name.clone(), |nested| nested.timeline.name.clone());
                let clip = Clip {
                    id: new_id(&mut self.next_id),
                    name,
                    media: media.clone(),
                    source_start: 0,
                    duration,
                    enabled: true,
                    volume: 1.0,
                    volume_keys: Keyframes::default(),
                    transform: Transform::IDENTITY,
                    keyframes: Keyframes::default(),
                    transition_in: None,
                    transition_out: None,
                    speed: 1.0,
                    grade: Grade::NEUTRAL,
                    grade_keys: Keyframes::default(),
                    style: Style::NONE,
                    style_keys: Keyframes::default(),
                    animation: TextAnimation::NONE,
                    animation_keys: Keyframes::default(),
                    transparency: true,
                    vocals: Vocals::Keep,
                    pitch: 0.0,
                    fade_in: 0,
                    fade_out: 0,
                    limit: false,
                    soften: Soften::default(),
                    attached: false,
                    dips: None,
                    steady: None,
                    extras: Extras::default(),
                };
                let id = clip.id;
                self.place(track, start, clip, Placement::Overwrite)?;
                Ok(Some(id))
            }
            Edit::SetMedia { clip, media } => {
                let (track, index) = self.locate(*clip)?;
                if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                    clip.media = media.clone();
                }
                Ok(None)
            }
            Edit::Replace { clips, old, with, start } => {
                self.replace(clips, old.as_ref(), with, *start)?;
                Ok(None)
            }
            Edit::Many { edits, .. } => {
                let mut created = None;
                for edit in edits {
                    created = self.perform(edit)?.or(created);
                }
                Ok(created)
            }
        }
    }

    /// Changes a clip where it is.
    fn alter(&mut self, id: ClipId, change: impl FnOnce(&mut Clip)) -> Result<Option<ClipId>, EditError> {
        let (track, index) = self.locate(id)?;
        if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
            change(clip);
        }
        Ok(None)
    }

    /// What is softened away in the sound of `clips`, and nothing else: to listen to.
    pub fn softened_away(&self, clips: &[ClipId]) -> Self {
        let mut timeline = self.clone();
        for track in &mut timeline.tracks {
            for item in &mut Arc::make_mut(track).items {
                if let Item::Clip(clip) = item {
                    let heard = clips.contains(&clip.id);
                    clip.enabled &= heard;
                    clip.soften.taken = heard;
                }
            }
        }
        timeline
    }

    /// The clips that play `media`, whatever part of it.
    pub fn clips_of(&self, media: &Media) -> Vec<ClipId> {
        self.tracks()
            .flat_map(|track| track.clips())
            .filter(|(_, clip)| clip.media.is_same(media))
            .map(|(_, clip)| clip.id)
            .collect()
    }

    /// See [`Edit::Replace`].
    fn replace(&mut self, clips: &[ClipId], old: Option<&Arc<Media>>, with: &Asset, start: Option<i64>) -> Result<(), EditError> {
        let rate = self.rate;
        let new = NewClip::from_asset(with, rate).ok_or(EditError::OutOfBounds)?;
        let mut short = Vec::new();
        for id in clips {
            let (track, index) = self.locate(*id)?;
            let track = Arc::make_mut(&mut self.tracks[track]);
            if with.sound && track.kind == TrackKind::Video {
                return Err(EditError::NoPictures);
            }
            let Item::Clip(clip) = &mut track.items[index] else {
                return Err(EditError::NoSuchClip(*id));
            };
            // A name of its own is kept; the file's makes way for the new file's.
            let file = clip.media.path();
            if file.is_none_or(|file| file.file_stem().is_some_and(|stem| stem.to_string_lossy() == clip.name)) {
                clip.name = new.name.clone();
            }
            if !clip.media.is_same(&new.media) {
                // Another camera, shaking its own way.
                clip.steady = None;
            }
            clip.media = new.media.clone();
            if let Some(start) = start {
                if start < 0 {
                    return Err(EditError::OutOfBounds);
                }
                clip.start_from(start);
            }
            if new.media.is_photo() {
                continue;
            }
            // In place of a photo made longer at its start, which a film has nothing before.
            if clip.source_start < 0 {
                clip.start_from(0);
            }
            let left = (new.duration - clip.source_start) as f64 / clip.speed;
            let longest = if left >= 1.0 {
                clip.longest_at(clip.speed, rate).unwrap_or(clip.duration)
            } else {
                left.floor() as i64
            };
            if clip.duration > longest {
                short.push(clip.duration - longest);
            }
        }
        if let Some(frames) = short.iter().max() {
            return Err(EditError::TooShort { frames: *frames, clips: short.len() });
        }
        let known = self.assets.iter().position(|asset| asset.is_same(&with.media));
        let place = old.and_then(|old| self.assets.iter().position(|asset| asset.is_same(old)));
        match (place, known) {
            // The new file was at hand elsewhere: once is enough.
            (Some(place), Some(known)) if place != known => drop(self.assets.remove(place)),
            (Some(place), _) => {
                self.assets[place] = Asset { folder: self.assets[place].folder.clone(), ..with.clone() };
            }
            (None, Some(known)) => {
                self.assets[known] = Asset { folder: self.assets[known].folder.clone(), ..with.clone() };
            }
            (None, None) => {
                self.add_folder(&with.folder);
                self.assets.push(with.clone());
            }
        }
        Ok(())
    }

    /// Where a compound clip of `clips` goes: the lowest track they are on, and the frames from
    /// the first one's start to the last one's end. Refused when another clip stands there.
    fn compound_place(&self, clips: &[ClipId]) -> Result<(usize, i64, i64), EditError> {
        let mut place: Option<(usize, i64, i64)> = None;
        for id in clips {
            let (track, clip, start) = self.clip(*id).ok_or(EditError::NoSuchClip(*id))?;
            let end = start + clip.duration;
            place = Some(match place {
                None => (track, start, end),
                Some((lowest, first, last)) => (lowest.min(track), first.min(start), last.max(end)),
            });
        }
        let (track, start, end) = place.ok_or(EditError::NoClips)?;
        let in_the_way = self.tracks[track].clips().find(|(at, clip)| {
            !clips.contains(&clip.id) && *at < end && at + clip.duration > start
        });
        if let Some((_, clip)) = in_the_way {
            return Err(EditError::InTheWay(clip.id));
        }
        Ok((track, start, end - start))
    }

    /// The project a compound clip of `clips` plays, named `name`: the clips as they are, each
    /// on a track of its own like the one it is on, from the first one's start on. Tracks that
    /// would stay empty are left out. See [`Edit::Compound`].
    pub fn compound(
        &self,
        clips: &[ClipId],
        name: impl Into<String>,
    ) -> Result<Timeline, EditError> {
        let (onto, start, _) = self.compound_place(clips)?;
        // The compound clip is heard at the volume of the track it goes on.
        let outer = self.tracks[onto].volume;
        let mut inner = Timeline::new(name, self.rate);
        inner.tracks.clear();
        for track in self.tracks() {
            let chosen: Vec<(i64, &Clip)> = track
                .clips()
                .filter(|(_, clip)| clips.contains(&clip.id))
                .collect();
            if chosen.is_empty() {
                continue;
            }
            let mut copy = Track::new(track.kind, track.name.clone());
            copy.enabled = track.enabled;
            copy.muted = track.muted;
            copy.volume = if outer > 0.0 { (track.volume / outer).min(MOST_VOLUME) } else { track.volume };
            copy.hidden = track.hidden;
            copy.magnetic = track.magnetic;
            copy.subtitles = track.subtitles;
            copy.music = track.music;
            let mut end = 0;
            for (at, clip) in chosen {
                let at = at - start;
                if at > end {
                    copy.items.push(Item::Gap(at - end));
                }
                copy.items.push(Item::Clip(Clip {
                    id: new_id(&mut inner.next_id),
                    ..clip.clone()
                }));
                end = at + clip.duration;
            }
            inner.tracks.push(Arc::new(copy));
        }
        Ok(inner)
    }

    /// The folder with this path, whatever its capitals.
    fn folder_like(&self, path: &str) -> Option<&String> {
        let path = path.to_lowercase();
        self.folders.iter().find(|folder| folder.to_lowercase() == path)
    }

    /// Puts all that is in one folder in another, with the folders in it. Where both hold a
    /// folder of the same name, the two become one.
    fn move_folder(&mut self, from: &str, to: &str) {
        let moved = |path: &str| {
            is_in_folder(path, from).then(|| tidy_folder(&format!("{to}{}", &path[from.len()..])))
        };
        for folder in std::mem::take(&mut self.folders) {
            let folder = moved(&folder).unwrap_or(folder);
            self.add_folder(&folder);
        }
        for asset in &mut self.assets {
            if let Some(folder) = moved(&asset.folder) {
                asset.folder = folder;
            }
        }
    }

    /// The rate the timeline runs at once `asset` is on it: the first clip with pictures that
    /// move decides it, if there are no clips yet but photos and no rate was chosen.
    pub fn rate_with(&self, asset: &Asset) -> Rate {
        let decides = !self.rate_chosen && !asset.sound && !asset.media.is_photo();
        let undecided = || self.tracks().flat_map(Track::clips).all(|(_, clip)| clip.media.is_photo());
        if decides && undecided() { asset.media.rate } else { self.rate }
    }

    /// The main track, which clips go on by themselves: the lowest magnetic video track, so that
    /// it stays the same one with others put under it; else the lowest video track.
    pub fn main_track(&self) -> Option<usize> {
        let video = |track: &Track| track.kind == TrackKind::Video;
        self.tracks()
            .position(|track| video(track) && track.magnetic)
            .or_else(|| self.tracks().position(video))
    }

    /// The track an asset goes on unless told otherwise, with the edit that adds it if need be:
    /// for one with pictures the main track.
    pub fn track_for(&self, asset: &Asset) -> (usize, Option<Edit>) {
        if asset.sound {
            return self.sound_track();
        }
        match self.main_track() {
            Some(index) => (index, None),
            None => {
                let name = "Main".to_string();
                (0, Some(Edit::AddTrack { index: 0, kind: TrackKind::Video, name }))
            }
        }
    }

    /// The edit that puts all of `asset` at frame `at` (at the rate of
    /// [`rate_with`](Self::rate_with)) of a track that takes its kind, or of the one it goes on
    /// by itself. The asset is kept at hand too. None when it has no length.
    pub fn place_asset(
        &self,
        asset: &Asset,
        track: Option<usize>,
        at: i64,
        mode: Placement,
    ) -> Option<Edit> {
        self.place_part(asset, None, track, at, mode)
    }

    /// As [`place_asset`](Self::place_asset), but only `part` of it, in seconds of the file; what
    /// is before and after stays behind the clip's edges. None too when the file is over before
    /// the part begins.
    pub fn place_part(
        &self,
        asset: &Asset,
        part: Option<Range<f64>>,
        track: Option<usize>,
        at: i64,
        mode: Placement,
    ) -> Option<Edit> {
        let rate = self.rate_with(asset);
        let mut clip = NewClip::from_asset(asset, rate)?;
        if let Some(part) = part {
            let frame = |seconds: f64| (seconds * rate.as_f64()).round() as i64;
            let start = frame(part.start).max(0);
            // A photo lasts as long as it is asked to, or as it would by itself.
            let most = match (clip.media.is_photo(), part.end == f64::MAX) {
                (true, true) => start.saturating_add(clip.duration),
                (true, false) => MAX_FRAMES,
                (false, _) => clip.duration,
            };
            let end = frame(part.end).min(most);
            if end <= start {
                return None;
            }
            (clip.source_start, clip.duration) = (start, end - start);
        }
        let mut edits = vec![Edit::AddAssets { assets: vec![asset.clone()] }];
        if rate != self.rate {
            edits.push(Edit::SetRate { rate, chosen: false });
        }
        let track = track.unwrap_or_else(|| {
            let (track, add) = self.track_for(asset);
            edits.extend(add);
            track
        });
        edits.push(Edit::Place { track, at, clip, mode });
        let label = if asset.sound { "Add sound" } else { "Add clip" };
        Some(Edit::Many { label, edits })
    }

    /// The edit that puts all of `asset` after what is on the track it goes on by itself.
    pub fn append_asset(&self, asset: &Asset) -> Option<Edit> {
        let (index, _) = self.track_for(asset);
        let track = self.track(index).filter(|track| track.kind == asset.track_kind());
        let mode = match track {
            Some(track) if track.magnetic => Placement::Insert,
            _ => Placement::Overwrite,
        };
        let end = self.rate.rescale_nearest(track.map_or(0, Track::duration), self.rate_with(asset));
        self.place_asset(asset, None, end, mode)
    }

    /// The edit that puts a shape at frame `at` for `duration` frames: right above the main
    /// track, so that words and what else is laid over the picture stay over it; on a new track
    /// there when that place is taken.
    pub fn add_shape(&self, shape: Title, at: i64, duration: i64) -> Edit {
        let track = self.main_track().map_or(1, |main| main + 1).min(self.tracks.len());
        self.shape_on(track, track, shape, at, duration)
    }

    /// As [`add_shape`](Self::add_shape), but over everything seen: on the top video track, or a
    /// new one over it when it is the main track, hidden, or taken there.
    pub fn add_shape_on_top(&self, shape: Title, at: i64, duration: i64) -> Edit {
        let top = self.tracks().rposition(|track| track.kind == TrackKind::Video);
        let over = top.map_or(0, |top| top + 1);
        let usable = top.filter(|top| Some(*top) != self.main_track() && self.tracks[*top].is_seen());
        self.shape_on(usable.unwrap_or(over), over, shape, at, duration)
    }

    /// The edit that puts a shape on `track` if there is room, else on a new one at `new`.
    fn shape_on(&self, track: usize, new: usize, shape: Title, at: i64, duration: i64) -> Edit {
        let clip = NewClip::title(shape, duration, self.rate);
        let free = self.track(track).is_some_and(|track| {
            track.kind == TrackKind::Video
                && track.clips().all(|(start, clip)| start + clip.duration <= at || start >= at + duration)
        });
        let mut edits = Vec::new();
        let track = if free { track } else { new };
        if !free {
            let name = "Shapes".to_string();
            edits.push(Edit::AddTrack { index: track, kind: TrackKind::Video, name });
        }
        edits.push(Edit::Place { track, at, clip, mode: Placement::Overwrite });
        Edit::Many { label: "Add shape", edits }
    }

    /// The track a file with sound alone goes on unless told otherwise: the lowest audio track,
    /// or a new one on top, with the edit that adds it.
    pub fn sound_track(&self) -> (usize, Option<Edit>) {
        match self.tracks().position(|track| track.kind == TrackKind::Audio) {
            Some(index) => (index, None),
            None => {
                let index = self.tracks().len();
                let name = format!("Audio {}", index + 1);
                (index, Some(Edit::AddTrack { index, kind: TrackKind::Audio, name }))
            }
        }
    }

    /// How far [`Edit::Trim`] can move an edge of a clip, in frames (negative is earlier). The
    /// limits are the media's own beginning and end, a length of one frame, and without
    /// `ripple` the neighbouring clips.
    pub fn trim_range(
        &self,
        clip: ClipId,
        edge: Edge,
        ripple: bool,
    ) -> Option<RangeInclusive<i64>> {
        let (track, index) = self.locate(clip).ok()?;
        let items = &self.tracks[track].items;
        let Item::Clip(clip) = &items[index] else {
            return None;
        };
        // How far a neighbour lets the edge come: all the way through a gap, not at all into a
        // clip.
        let room = |neighbour: Option<&Item>| match neighbour {
            Some(Item::Gap(length)) => *length,
            Some(Item::Clip(_)) => 0,
            None => MAX_FRAMES,
        };
        let shorter = clip.duration - 1;
        Some(match edge {
            Edge::Start => {
                // Each frame earlier takes `speed` frames of the media.
                let media = if clip.media.is_photo() {
                    MAX_FRAMES
                } else {
                    (clip.source_start.max(0) as f64 / clip.speed).floor() as i64
                };
                let before = match index.checked_sub(1) {
                    // The first item starts on frame zero.
                    None => 0,
                    Some(index) => room(items.get(index)),
                };
                let earlier = if ripple { media } else { media.min(before) };
                -earlier..=shorter
            }
            Edge::End => {
                let media = clip.media_left(self.rate).unwrap_or(MAX_FRAMES);
                let after = room(items.get(index + 1));
                let later = if ripple { media } else { media.min(after) };
                -shorter..=later
            }
        })
    }

    /// The clip right after the one at `index` of a track, touching it, and its own index.
    fn touching(&self, track: usize, index: usize) -> Option<&Clip> {
        match self.tracks[track].items.get(index)? {
            Item::Clip(clip) => Some(clip),
            Item::Gap(_) => None,
        }
    }

    /// Takes a clip off its track as `take` does, out of its crossfades first: the clip before
    /// gets back what it gave up to come together with this one, and this one what it gave up
    /// to the next.
    fn lift(&mut self, id: ClipId, ripple: bool) -> Result<Clip, EditError> {
        let (track, index) = self.locate(id)?;
        let rate = self.rate;
        let crossed = |clip: &Clip| {
            clip.transition_in.filter(|way| way.overlap).map(|way| way.duration)
        };
        let before = index.checked_sub(1).and_then(|index| self.touching(track, index));
        let before = before.map(|clip| clip.id);
        let into = self.touching(track, index).and_then(crossed);
        let next = self.touching(track, index + 1).and_then(|next| Some((next.id, crossed(next)?)));
        let mut clip = self.take(id, ripple)?;
        if let Some((next, given)) = next {
            let left = clip.media_left(rate).unwrap_or(given);
            clip.duration += given.min(left);
            let (track, index) = self.locate(next)?;
            if let Item::Clip(next) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                next.transition_in = None;
            }
        }
        if let Some(given) = into {
            clip.transition_in = None;
            if let Some(before) = before
                && let Some(range) = self.trim_range(before, Edge::End, ripple)
            {
                let (track, index) = self.locate(before)?;
                let back = given.min(*range.end());
                Arc::make_mut(&mut self.tracks[track]).trim(index, Edge::End, back, ripple);
            }
        }
        Ok(clip)
    }

    /// Takes clips off their tracks, in order along each, out of their crossfades with clips that
    /// stay as `lift` does; those among themselves are kept.
    fn lift_all(&mut self, ids: &[ClipId]) -> Result<Vec<Lifted>, EditError> {
        if ids.is_empty() {
            return Err(EditError::NoClips);
        }
        let rate = self.rate;
        let goes: HashSet<ClipId> = ids.iter().copied().collect();
        let mut lifted = Vec::new();
        for track in 0..self.tracks.len() {
            let placed: Vec<(i64, ClipId, i64, Option<i64>)> = self.tracks[track]
                .clips()
                .map(|(start, clip)| {
                    let crossed = clip.transition_in.filter(|way| way.overlap).map(|way| way.duration);
                    (start, clip.id, start + clip.duration, crossed)
                })
                .collect();
            if !placed.iter().any(|(_, id, ..)| goes.contains(id)) {
                continue;
            }
            let ripple = self.tracks[track].magnetic;
            let mut given_back = Vec::new();
            // The place among those of the clip each item is.
            let mut index = 0;
            for item in &mut Arc::make_mut(&mut self.tracks[track]).items {
                let Item::Clip(clip) = item else {
                    continue;
                };
                let (start, id, end, crossed) = placed[index];
                let before = index.checked_sub(1).map(|index| placed[index]);
                let before = before.filter(|(.., before_end, _)| *before_end == start);
                let next = placed.get(index + 1).filter(|(next_start, ..)| *next_start == end);
                index += 1;
                let with_before = before.zip(crossed).filter(|((_, before, ..), _)| goes.contains(before) != goes.contains(&id));
                if !goes.contains(&id) {
                    // Come out of its crossfade with one that goes.
                    if with_before.is_some() {
                        clip.transition_in = None;
                    }
                    continue;
                }
                let gap = Item::Gap(if ripple { 0 } else { clip.duration });
                let Item::Clip(mut clip) = std::mem::replace(item, gap) else {
                    continue;
                };
                if let Some(((_, before, ..), given)) = with_before {
                    clip.transition_in = None;
                    given_back.push((before, given));
                }
                if let Some((_, next, _, Some(given))) = next
                    && !goes.contains(next)
                {
                    let left = clip.media_left(rate).unwrap_or(*given);
                    clip.duration += (*given).min(left);
                }
                lifted.push(Lifted { track, start, clip });
            }
            Arc::make_mut(&mut self.tracks[track]).tidy();
            for (before, given) in given_back {
                if let Some(range) = self.trim_range(before, Edge::End, ripple) {
                    let (track, index) = self.locate(before)?;
                    let back = given.min(*range.end());
                    Arc::make_mut(&mut self.tracks[track]).trim(index, Edge::End, back, ripple);
                }
            }
        }
        if lifted.len() != goes.len() {
            let missing = ids.iter().find(|id| !lifted.iter().any(|lifted| lifted.clip.id == **id));
            return Err(EditError::NoSuchClip(*missing.unwrap_or(&ids[0])));
        }
        Ok(lifted)
    }

    /// The timeline without these clips, and the clips, as moving them together starts from.
    pub fn without_all(&self, ids: &[ClipId]) -> Option<(Timeline, Vec<Lifted>)> {
        let mut rest = self.clone();
        let lifted = rest.lift_all(ids).ok()?;
        Some((rest, lifted))
    }

    /// The timeline without a clip, and the clip, as moving it starts from: both out of any
    /// crossfade the clip was in.
    pub fn without(&self, id: ClipId, ripple: bool) -> Option<(Timeline, Clip)> {
        let mut rest = self.clone();
        let clip = rest.lift(id, ripple).ok()?;
        Some((rest, clip))
    }

    /// See [`Edit::Cross`].
    fn cross(
        &mut self,
        id: ClipId,
        track: usize,
        at: i64,
        ripple: bool,
        (before, after): (i64, i64),
    ) -> Result<(), EditError> {
        if track >= self.tracks.len() {
            return Err(EditError::NoSuchTrack(track));
        }
        // Pushed further in or pulled some way out, a crossfade keeps the look it was given.
        let (from, index) = self.locate(id)?;
        let look = |clip: Option<&Clip>| clip.and_then(|clip| Some((clip.id, clip.transition_in?.recipe)));
        let looks = [look(self.touching(from, index)), look(self.touching(from, index + 1))];
        let recipe = |id: ClipId| {
            let kept = looks.into_iter().flatten().find(|(clip, _)| *clip == id);
            kept.map_or(Recipe::DISSOLVE, |(_, recipe)| recipe)
        };
        let mut moved = self.lift(id, ripple)?;
        let magnetic = self.tracks[track].magnetic;
        let mut start = at;
        if before > 0 {
            let last = self.tracks[track]
                .clips()
                .find(|(start, clip)| start + clip.duration == at)
                .map(|(_, clip)| clip)
                .ok_or(EditError::OutOfBounds)?;
            if before > most_crossed(last, &moved) {
                return Err(EditError::OutOfBounds);
            }
            let (track, index) = self.locate(last.id)?;
            Arc::make_mut(&mut self.tracks[track]).trim(index, Edge::End, -before, magnetic);
            start -= before;
            moved.transition_in =
                Some(Transition { recipe: recipe(id), duration: before, overlap: true });
        }
        let mut next = None;
        if after > 0 {
            // Where the one after starts: on a magnetic track, where this one goes in.
            let meets = if magnetic { at } else { at + moved.duration };
            let first = self.tracks[track]
                .clips()
                .find(|(start, _)| *start == meets)
                .map(|(_, clip)| clip)
                .ok_or(EditError::OutOfBounds)?;
            if after > most_crossed(&moved, first) {
                return Err(EditError::OutOfBounds);
            }
            next = Some(first.id);
            moved.duration -= after;
            if !magnetic {
                start += after;
            }
        }
        let mode = if magnetic { Placement::Insert } else { Placement::Overwrite };
        check_span(start, moved.duration)?;
        self.place(track, start, moved, mode)?;
        if let Some(next) = next {
            let (track, index) = self.locate(next)?;
            if let Item::Clip(clip) = &mut Arc::make_mut(&mut self.tracks[track]).items[index] {
                clip.transition_in =
                    Some(Transition { recipe: recipe(next), duration: after, overlap: true });
            }
        }
        Ok(())
    }

    /// Track and item index of a clip.
    fn locate(&self, clip: ClipId) -> Result<(usize, usize), EditError> {
        self.tracks
            .iter()
            .enumerate()
            .find_map(|(track, items)| items.locate(clip).map(|(index, _)| (track, index)))
            .ok_or(EditError::NoSuchClip(clip))
    }

    fn take(&mut self, clip: ClipId, ripple: bool) -> Result<Clip, EditError> {
        let (track, index) = self.locate(clip)?;
        let track = Arc::make_mut(&mut self.tracks[track]);
        let gap = Item::Gap(if ripple { 0 } else { track.items[index].duration() });
        let Item::Clip(taken) = std::mem::replace(&mut track.items[index], gap) else {
            return Err(EditError::NoSuchClip(clip));
        };
        track.tidy();
        Ok(taken)
    }

    fn place(
        &mut self,
        track: usize,
        at: i64,
        clip: Clip,
        mode: Placement,
    ) -> Result<(), EditError> {
        let next_id = &mut self.next_id;
        let track = self
            .tracks
            .get_mut(track)
            .ok_or(EditError::NoSuchTrack(track))?;
        let track = Arc::make_mut(track);
        let index = track.cut_at(at, next_id);
        if mode == Placement::Overwrite {
            let end = track.cut_at(at + clip.duration, next_id);
            track.items.drain(index..end);
        }
        track.items.insert(index, Item::Clip(clip));
        track.tidy();
        Ok(())
    }
}

fn check_span(at: i64, duration: i64) -> Result<(), EditError> {
    if (0..=MAX_FRAMES).contains(&at) && (1..=MAX_FRAMES).contains(&duration) {
        Ok(())
    } else {
        Err(EditError::OutOfBounds)
    }
}

impl Track {
    /// Moves an edge of the clip at `index` by `frames`; the caller has checked there is room.
    fn trim(&mut self, index: usize, edge: Edge, frames: i64, ripple: bool) {
        let Item::Clip(clip) = &mut self.items[index] else {
            return;
        };
        match edge {
            Edge::Start => {
                clip.source_start = clip.source_at(frames);
                clip.duration -= frames;
                // Without ripple the clip's end stays where it is, so the space before it makes
                // up the difference.
                if !ripple && frames > 0 {
                    self.items.insert(index, Item::Gap(frames));
                } else if !ripple && index > 0 {
                    if let Item::Gap(before) = &mut self.items[index - 1] {
                        *before += frames;
                    }
                }
            }
            Edge::End => {
                clip.duration += frames;
                if !ripple && index + 1 < self.items.len() {
                    if frames < 0 {
                        self.items.insert(index + 1, Item::Gap(-frames));
                    } else if let Item::Gap(after) = &mut self.items[index + 1] {
                        *after -= frames;
                    }
                }
            }
        }
        self.tidy();
    }
}

/// A timeline together with the edits made to it, for undo and redo.
#[derive(Clone, Debug)]
pub struct History {
    timeline: Timeline,
    /// Earlier states, oldest first, each with the name of the edit that led away from it.
    undo: Vec<(&'static str, Timeline)>,
    /// States that were undone, the next one to redo last.
    redo: Vec<(&'static str, Timeline)>,
}

impl History {
    pub fn new(timeline: Timeline) -> Self {
        Self {
            timeline,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }

    /// Makes an edit that can be undone. See [`Timeline::apply`].
    pub fn apply(&mut self, edit: &Edit) -> Result<Option<ClipId>, EditError> {
        let before = self.timeline.clone();
        let created = self.timeline.apply(edit)?;
        self.undo.push((edit.label(), before));
        if self.undo.len() > MAX_UNDO_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
        Ok(created)
    }

    /// Makes an edit that carries on the last one, such as one more letter typed: undoing
    /// takes both back at once. Without a last edit it is one of its own.
    pub fn apply_onto_last(&mut self, edit: &Edit) -> Result<Option<ClipId>, EditError> {
        if self.undo.is_empty() {
            return self.apply(edit);
        }
        let created = self.timeline.apply(edit)?;
        self.redo.clear();
        Ok(created)
    }

    /// Puts freshly loaded copies of the projects it uses into every state, the undone ones too,
    /// so that going back and forth never brings an old copy back. Not an edit: nothing is
    /// added to undo.
    pub fn adopt_projects(&mut self, projects: &Projects, folder: &Path) {
        let mut canonical = HashMap::new();
        let states = self.undo.iter_mut().chain(self.redo.iter_mut());
        for timeline in std::iter::once(&mut self.timeline).chain(states.map(|(_, state)| state)) {
            timeline.adopt_projects_with(projects, folder, &mut canonical);
        }
    }

    /// Makes the relative paths in every state full ones, as `Timeline::anchored` does. Not an
    /// edit: nothing is added to undo.
    pub fn anchor(&mut self, folder: &Path) {
        let mut done = HashMap::new();
        let states = self.undo.iter_mut().chain(self.redo.iter_mut()).map(|(_, state)| state);
        for timeline in std::iter::once(&mut self.timeline).chain(states) {
            timeline.anchor(folder, &mut done);
        }
    }

    /// What the last edit left behind: see [`Timeline::left_behind`].
    pub fn left_behind(&self) -> Option<LeftBehind> {
        self.timeline.left_behind(&self.undo.last()?.1)
    }

    /// Name of the edit [`undo`](Self::undo) would take back.
    pub fn undo_label(&self) -> Option<&'static str> {
        self.undo.last().map(|(label, _)| *label)
    }

    /// Name of the edit [`redo`](Self::redo) would make again.
    pub fn redo_label(&self) -> Option<&'static str> {
        self.redo.last().map(|(label, _)| *label)
    }

    /// Takes the last edit back. False when there is none.
    pub fn undo(&mut self) -> bool {
        let Some((label, earlier)) = self.undo.pop() else {
            return false;
        };
        let undone = std::mem::replace(&mut self.timeline, earlier);
        self.redo.push((label, undone));
        true
    }

    /// Makes the edit that was last undone again. False when there is none.
    pub fn redo(&mut self) -> bool {
        let Some((label, later)) = self.redo.pop() else {
            return false;
        };
        let before = std::mem::replace(&mut self.timeline, later);
        self.undo.push((label, before));
        true
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const RATE: Rate = Rate::new(30, 1);

    fn media(frames: i64) -> Arc<Media> {
        Arc::new(Media::from_path(Path::new("/clips/a.mp4"), RATE, frames))
    }

    fn clip(source_start: i64, duration: i64) -> NewClip {
        NewClip {
            name: "a".to_string(),
            media: media(1000),
            source_start,
            duration,
        }
    }

    fn place(timeline: &mut Timeline, at: i64, new: NewClip, mode: Placement) -> ClipId {
        let edit = Edit::Place {
            track: 0,
            at,
            clip: new,
            mode,
        };
        timeline.apply(&edit).unwrap().unwrap()
    }

    /// A track as text: `c` plus source start and length for clips, `g` plus length for gaps.
    fn layout(timeline: &Timeline, track: usize) -> String {
        let items = timeline.track(track).unwrap().items();
        let described: Vec<String> = items
            .iter()
            .map(|item| match item {
                Item::Clip(clip) => format!("c{}+{}", clip.source_start, clip.duration),
                Item::Gap(duration) => format!("g{duration}"),
            })
            .collect();
        described.join(" ")
    }

    fn file_of(path: &str, frames: i64, sound: bool) -> Asset {
        Asset::new(Arc::new(Media::from_path(Path::new(path), RATE, frames)), sound)
    }

    #[test]
    fn a_clip_plays_another_file_and_keeps_all_else() {
        let mut timeline = Timeline::new("test", RATE);
        let first = place(&mut timeline, 0, clip(10, 40), Placement::Insert);
        let second = place(&mut timeline, 40, clip(100, 60), Placement::Insert);
        timeline.apply(&Edit::SetVolume { clip: first, volume: 0.5 }).unwrap();
        timeline.apply(&Edit::SetSpeed { clip: first, speed: 2.0 }).unwrap();
        let before = timeline.clip(first).unwrap().1.clone();
        let with = file_of("/clips/b.mp4", 50, false);
        let mut history = History::new(timeline);
        history.apply(&Edit::Replace { clips: vec![first], old: None, with: with.clone(), start: None }).unwrap();
        let after = history.timeline().clip(first).unwrap().1.clone();
        assert_eq!(after, Clip { name: "b".to_string(), media: with.media.clone(), ..before });
        assert_eq!(layout(history.timeline(), 0), "c10+20 c100+60");
        assert_eq!(history.timeline().clip(second).unwrap().1.name, "a");
        assert_eq!(history.timeline().assets(), [with]);
        assert!(history.undo());
        assert!(history.timeline().assets().is_empty());
        assert_eq!(history.timeline().clips_of(&media(1000)), [first, second]);
    }

    #[test]
    fn a_file_is_replaced_wherever_it_plays_and_in_the_media() {
        let mut timeline = Timeline::new("test", RATE);
        let first = place(&mut timeline, 0, clip(0, 40), Placement::Insert);
        let second = place(&mut timeline, 40, NewClip { name: "mine".to_string(), ..clip(20, 60) }, Placement::Insert);
        let old = Asset { folder: "Shots".to_string(), ..file_of("/clips/a.mp4", 1000, false) };
        let other = file_of("/clips/c.mp4", 10, false);
        timeline.apply(&Edit::AddAssets { assets: vec![old.clone(), other.clone()] }).unwrap();
        let clips = timeline.clips_of(&old.media);
        let with = file_of("/clips/b.mp4", 80, false);
        let edit = Edit::Replace { clips: clips.clone(), old: Some(old.media.clone()), with: with.clone(), start: None };
        timeline.apply(&edit).unwrap();
        assert_eq!(timeline.clips_of(&with.media), [first, second]);
        // In the folder the old one was in, and a clip's own name is kept.
        assert_eq!(timeline.assets(), [Asset { folder: "Shots".to_string(), ..with.clone() }, other.clone()]);
        assert_eq!(timeline.clip(second).unwrap().1.name, "mine");
        // One at hand already is not there twice.
        let longer = Asset { media: file_of("/clips/c.mp4", 100, false).media, ..other };
        timeline.apply(&Edit::Replace { clips, old: Some(with.media), with: longer, start: None }).unwrap();
        assert_eq!(timeline.assets().len(), 1);
    }

    #[test]
    fn relative_paths_are_made_full_in_every_state() {
        let mut timeline = Timeline::new("test", RATE);
        let new = NewClip { media: Arc::new(Media { target: Some("clips/a b.mp4".into()), ..(*media(90)).clone() }), ..clip(0, 40) };
        let first = place(&mut timeline, 0, new, Placement::Insert);
        place(&mut timeline, 40, clip(0, 40), Placement::Insert);
        let inside = Arc::new(Media::inside(timeline.compound(&[first], "inside").unwrap()));
        let mut history = History::new(timeline);
        history.apply(&Edit::Compound { clips: vec![first], media: inside }).unwrap();
        let folder = Path::new(if cfg!(windows) { "C:/films" } else { "/films" });
        history.anchor(folder);
        let path = |timeline: &Timeline| timeline.tracks().next().unwrap().clips().next().unwrap().1.media.path().unwrap();
        let nested = history.timeline().tracks().next().unwrap().clips().next().unwrap().1.media.project.clone();
        assert_eq!(path(&nested.unwrap().timeline), folder.join("clips/a b.mp4"));
        assert_eq!(history.timeline().clips_of(&media(1000)).len(), 1);
        history.undo();
        assert_eq!(path(history.timeline()), folder.join("clips/a b.mp4"));
    }

    #[test]
    fn a_part_of_a_file_goes_in_and_a_file_put_in_can_start_elsewhere() {
        let mut timeline = Timeline::new("test", Rate::new(25, 1));
        let file = file_of("/a.mp4", 250, false);
        let edit = timeline.place_part(&file, Some(2.0..4.0), None, 0, Placement::Insert).unwrap();
        let id = timeline.apply(&edit).unwrap().unwrap();
        let clip = timeline.clip(id).unwrap().1;
        // The first clip gives the project its own 30 frames a second.
        assert_eq!((clip.source_start, clip.duration), (60, 60));
        // Up to the end when it asks for more; nothing past it.
        assert_eq!(timeline.place_part(&file, Some(20.0..30.0), None, 0, Placement::Insert), None);
        let mut keyframes = Keyframes::default();
        keyframes.put(crate::Property::X, 70, 0.5);
        timeline.apply(&Edit::SetKeyframes { clip: id, keyframes }).unwrap();
        let with = file_of("/b.mp4", 100, false);
        let start = Some(10);
        timeline.apply(&Edit::Replace { clips: vec![id], old: None, with: with.clone(), start }).unwrap();
        let clip = timeline.clip(id).unwrap().1;
        // The keyframe is still ten frames into the clip.
        assert_eq!((clip.source_start, clip.keyframes.times()), (10, vec![20]));
        assert!(timeline.apply(&Edit::Replace { clips: vec![id], old: None, with, start: Some(60) }).is_err());
    }

    #[test]
    fn a_file_that_does_not_fit_is_not_put_in() {
        let mut timeline = Timeline::new("test", RATE);
        let first = place(&mut timeline, 0, clip(10, 40), Placement::Insert);
        let second = place(&mut timeline, 40, clip(100, 60), Placement::Insert);
        let before = timeline.clone();
        let mut refused = |clips: Vec<ClipId>, with: Asset| {
            let error = timeline.apply(&Edit::Replace { clips, old: None, with, start: None }).unwrap_err();
            assert!(timeline.same_as(&before));
            error
        };
        let short = |frames, clips| EditError::TooShort { frames, clips };
        assert_eq!(refused(vec![first], file_of("/b.mp4", 49, false)), short(1, 1));
        assert_eq!(refused(vec![first, second], file_of("/b.mp4", 45, false)), short(115, 2));
        assert_eq!(refused(vec![first], file_of("/b.mp3", 900, true)), EditError::NoPictures);
        timeline.apply(&Edit::Replace { clips: vec![first], old: None, with: file_of("/b.mp4", 50, false), start: None }).unwrap();
    }

    fn assert_tidy(timeline: &Timeline) {
        let mut ids = std::collections::HashSet::new();
        for track in timeline.tracks() {
            let items = track.items();
            assert!(!matches!(items.last(), Some(Item::Gap(_))), "{items:?}");
            for pair in items.windows(2) {
                assert!(
                    !matches!(pair, [Item::Gap(_), Item::Gap(_)]),
                    "gaps touch: {items:?}"
                );
            }
            for item in items {
                assert!(item.duration() > 0, "{items:?}");
                if let Item::Clip(clip) = item {
                    assert!(ids.insert(clip.id), "{:?} is on the timeline twice", clip.id);
                }
            }
        }
    }

    #[test]
    fn placing_inserts_or_overwrites() {
        let mut timeline = Timeline::new("test", RATE);
        place(&mut timeline, 0, clip(0, 100), Placement::Insert);
        place(&mut timeline, 150, clip(0, 50), Placement::Overwrite);
        assert_eq!(layout(&timeline, 0), "c0+100 g50 c0+50");

        // Inserting in the middle of a clip cuts it and pushes the rest along.
        place(&mut timeline, 40, clip(500, 10), Placement::Insert);
        assert_eq!(layout(&timeline, 0), "c0+40 c500+10 c40+60 g50 c0+50");

        // Overwriting cuts away what it covers, across several items.
        place(&mut timeline, 30, clip(700, 100), Placement::Overwrite);
        assert_eq!(layout(&timeline, 0), "c0+30 c700+100 g30 c0+50");
        assert_eq!(timeline.duration(), 210);
        assert_tidy(&timeline);
    }

    #[test]
    fn a_pasted_copy_keeps_all_the_clip_has_under_an_id_of_its_own() {
        let mut timeline = Timeline::new("test", RATE);
        let first = place(&mut timeline, 0, clip(200, 100), Placement::Overwrite);
        timeline.apply(&Edit::SetVolume { clip: first, volume: 0.5 }).unwrap();
        timeline.apply(&Edit::SetSpeed { clip: first, speed: 2.0 }).unwrap();
        let (_, original, _) = timeline.clip(first).unwrap();
        let original = original.clone();
        let paste = Edit::PlaceCopy {
            track: 0,
            at: 120,
            clip: Box::new(original.clone()),
            mode: Placement::Overwrite,
        };
        let copy = timeline.apply(&paste).unwrap().unwrap();
        assert_ne!(copy, first);
        let (_, pasted, start) = timeline.clip(copy).unwrap();
        assert_eq!(start, 120);
        assert_eq!(Clip { id: first, ..pasted.clone() }, original);
        assert_tidy(&timeline);
        // Changing the copy leaves the clip it came from as it was.
        timeline.apply(&Edit::SetVolume { clip: copy, volume: 1.0 }).unwrap();
        assert_eq!(timeline.clip(first).unwrap().1.volume, 0.5);
    }

    #[test]
    fn splitting_makes_two_clips_that_play_the_same() {
        let mut timeline = Timeline::new("test", RATE);
        let first = place(&mut timeline, 10, clip(200, 100), Placement::Overwrite);
        let second = timeline
            .apply(&Edit::Split { track: 0, at: 40 })
            .unwrap()
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(layout(&timeline, 0), "g10 c200+30 c230+70");
        let (clip, offset) = timeline.picture_at(45).unwrap();
        assert_eq!((clip.id, clip.media_frame(offset, RATE)), (second, 235));

        for at in [5, 10, 40, 110, 500] {
            assert_eq!(
                timeline.apply(&Edit::Split { track: 0, at }),
                Err(EditError::NothingToSplit),
                "split at {at}"
            );
        }
    }

    #[test]
    fn trimming_without_ripple_leaves_the_neighbours_alone() {
        let mut timeline = Timeline::new("test", RATE);
        let first = place(&mut timeline, 0, clip(50, 100), Placement::Insert);
        let second = place(&mut timeline, 120, clip(0, 100), Placement::Overwrite);
        let trim = |clip, edge, frames| Edit::Trim {
            clip,
            edge,
            frames,
            ripple: false,
        };

        // The first clip starts on frame zero, so its start cannot move earlier; its end can
        // move through the gap but not into the next clip.
        assert_eq!(timeline.trim_range(first, Edge::Start, false), Some(0..=99));
        assert_eq!(timeline.trim_range(first, Edge::End, false), Some(-99..=20));
        assert_eq!(
            timeline.apply(&trim(first, Edge::End, 21)),
            Err(EditError::TrimTooFar { allowed: -99..=20 })
        );

        timeline.apply(&trim(first, Edge::End, 20)).unwrap();
        assert_eq!(layout(&timeline, 0), "c50+120 c0+100");
        timeline.apply(&trim(first, Edge::End, -30)).unwrap();
        assert_eq!(layout(&timeline, 0), "c50+90 g30 c0+100");
        timeline.apply(&trim(first, Edge::Start, 10)).unwrap();
        assert_eq!(layout(&timeline, 0), "g10 c60+80 g30 c0+100");

        // The second clip begins at the media's first frame, so only the gap is left to shrink.
        assert_eq!(timeline.trim_range(second, Edge::Start, false), Some(0..=99));
        timeline.apply(&trim(second, Edge::Start, 25)).unwrap();
        assert_eq!(layout(&timeline, 0), "g10 c60+80 g55 c25+75");
        timeline.apply(&trim(second, Edge::Start, -25)).unwrap();
        assert_eq!(layout(&timeline, 0), "g10 c60+80 g30 c0+100");
        assert_tidy(&timeline);
    }

    #[test]
    fn trimming_with_ripple_moves_what_follows() {
        let mut timeline = Timeline::new("test", RATE);
        let first = place(&mut timeline, 0, clip(50, 100), Placement::Insert);
        place(&mut timeline, 100, clip(0, 100), Placement::Insert);
        let trim = |edge, frames| Edit::Trim {
            clip: first,
            edge,
            frames,
            ripple: true,
        };

        // The media is 1000 frames long and the clip ends on its frame 150.
        assert_eq!(timeline.trim_range(first, Edge::End, true), Some(-99..=850));
        assert_eq!(timeline.trim_range(first, Edge::Start, true), Some(-50..=99));

        timeline.apply(&trim(Edge::End, -40)).unwrap();
        assert_eq!(layout(&timeline, 0), "c50+60 c0+100");
        timeline.apply(&trim(Edge::Start, -50)).unwrap();
        assert_eq!(layout(&timeline, 0), "c0+110 c0+100");
        timeline.apply(&trim(Edge::Start, 109)).unwrap();
        assert_eq!(layout(&timeline, 0), "c109+1 c0+100");
    }

    #[test]
    fn removing_closes_up_or_leaves_a_gap() {
        let mut timeline = Timeline::new("test", RATE);
        let first = place(&mut timeline, 0, clip(0, 10), Placement::Insert);
        let second = place(&mut timeline, 10, clip(0, 20), Placement::Insert);
        let third = place(&mut timeline, 30, clip(0, 30), Placement::Insert);

        let mut lifted = timeline.clone();
        let lift = |clip| Edit::Remove {
            clip,
            ripple: false,
        };
        lifted.apply(&lift(second)).unwrap();
        assert_eq!(layout(&lifted, 0), "c0+10 g20 c0+30");
        lifted.apply(&lift(third)).unwrap();
        assert_eq!(layout(&lifted, 0), "c0+10");
        assert_eq!(
            lifted.apply(&lift(third)),
            Err(EditError::NoSuchClip(third))
        );

        let close = Edit::Remove {
            clip: first,
            ripple: true,
        };
        timeline.apply(&close).unwrap();
        assert_eq!(layout(&timeline, 0), "c0+20 c0+30");
    }

    #[test]
    fn moving_keeps_the_clip_and_its_id() {
        let mut timeline = Timeline::new("test", RATE);
        let first = place(&mut timeline, 0, clip(0, 10), Placement::Insert);
        place(&mut timeline, 10, clip(100, 20), Placement::Insert);
        let add_track = Edit::AddTrack {
            index: 1,
            kind: TrackKind::Video,
            name: "Overlay".to_string(),
        };
        timeline.apply(&add_track).unwrap();

        // Reordering on a magnetic track: the hole closes, the clip goes in after the other.
        let reorder = Edit::Move {
            clip: first,
            track: 0,
            at: 20,
            mode: Placement::Insert,
            ripple: true,
        };
        timeline.apply(&reorder).unwrap();
        assert_eq!(layout(&timeline, 0), "c100+20 c0+10");

        // Up to a free track: a gap stays behind, which is dropped at the end of a track.
        let lift = Edit::Move {
            clip: first,
            track: 1,
            at: 5,
            mode: Placement::Overwrite,
            ripple: false,
        };
        timeline.apply(&lift).unwrap();
        assert_eq!(layout(&timeline, 0), "c100+20");
        assert_eq!(layout(&timeline, 1), "g5 c0+10");
        let (track, clip, start) = timeline.clip(first).unwrap();
        assert_eq!((track, clip.duration, start), (1, 10, 5));

        // The upper track covers the lower one where it has a clip.
        assert_eq!(timeline.picture_at(4).unwrap().0.source_start, 100);
        assert_eq!(timeline.picture_at(5).unwrap().0.id, first);

        let nowhere = Edit::Move {
            clip: first,
            track: 7,
            at: 0,
            mode: Placement::Insert,
            ripple: false,
        };
        let before = timeline.clone();
        assert_eq!(timeline.apply(&nowhere), Err(EditError::NoSuchTrack(7)));
        assert_eq!(timeline, before);
    }

    #[test]
    fn the_next_cut_is_where_the_picture_changes_clips() {
        // Main track: clips at 0..100 and 100..300, then nothing until one at 400..450. Above it
        // a clip covers 150..200.
        let mut timeline = Timeline::new("test", RATE);
        place(&mut timeline, 0, clip(0, 100), Placement::Insert);
        place(&mut timeline, 100, clip(0, 200), Placement::Insert);
        place(&mut timeline, 400, clip(0, 50), Placement::Overwrite);
        let add_track = Edit::AddTrack {
            index: 1,
            kind: TrackKind::Video,
            name: "Overlay".to_string(),
        };
        timeline.apply(&add_track).unwrap();
        let above = Edit::Place {
            track: 1,
            at: 150,
            clip: clip(0, 50),
            mode: Placement::Overwrite,
        };
        timeline.apply(&above).unwrap();

        let cuts: Vec<i64> = std::iter::successors(Some(0), |frame| {
            timeline.next_picture_change(*frame)
        })
        .collect();
        // To the second clip, up to the overlay, back down, into the gap, out of it, the end.
        assert_eq!(cuts, [0, 100, 150, 200, 300, 400, 450]);
        // From inside a clip, and from inside the gap.
        assert_eq!(timeline.next_picture_change(120), Some(150));
        assert_eq!(timeline.next_picture_change(350), Some(400));
        assert_eq!(timeline.next_picture_change(450), None);
    }

    #[test]
    fn free_space_is_found_next_to_the_clips_in_the_way() {
        let mut timeline = Timeline::new("test", RATE);
        place(&mut timeline, 100, clip(0, 50), Placement::Overwrite);
        place(&mut timeline, 170, clip(0, 30), Placement::Overwrite);
        let track = timeline.track(0).unwrap();
        assert_eq!(layout(&timeline, 0), "g100 c0+50 g20 c0+30");
        assert_eq!(track.borders().collect::<Vec<_>>(), [0, 100, 150, 170, 200]);

        // Free as asked, before the start, and far beyond the end.
        assert_eq!(track.free_start(40, 60), 40);
        assert_eq!(track.free_start(-5, 10), 0);
        assert_eq!(track.free_start(900, 10), 900);
        // Overlapping the first clip from the left: right before it is nearest.
        assert_eq!(track.free_start(60, 60), 40);
        // Twenty frames fit exactly between the two clips, thirty do not.
        assert_eq!(track.free_start(145, 20), 150);
        assert_eq!(track.free_start(145, 30), 200);
        assert_eq!(track.free_start(120, 200), 200);
    }

    #[test]
    fn clips_follow_the_medias_own_frame_rate() {
        let sixty = Arc::new(Media::from_path(
            Path::new("/clips/b.mp4"),
            Rate::new(60, 1),
            600,
        ));
        let whole = NewClip::whole("b", sixty, RATE).unwrap();
        assert_eq!(whole.duration, 300);
        let mut timeline = Timeline::new("test", RATE);
        let id = place(&mut timeline, 0, whole, Placement::Insert);
        let (_, clip, _) = timeline.clip(id).unwrap();
        assert_eq!(clip.media_frame(7, RATE), 14);
        assert_eq!(timeline.trim_range(id, Edge::End, true), Some(-299..=0));
    }

    #[test]
    fn undo_and_redo_walk_through_the_edits() {
        let mut history = History::new(Timeline::new("test", RATE));
        let empty = history.timeline().clone();
        let placed = Edit::Place {
            track: 0,
            at: 0,
            clip: clip(0, 100),
            mode: Placement::Insert,
        };
        history.apply(&placed).unwrap();
        let one_clip = history.timeline().clone();
        history.apply(&Edit::Split { track: 0, at: 30 }).unwrap();
        let two_clips = history.timeline().clone();

        // A refused edit is not something to undo.
        assert!(history.apply(&Edit::Split { track: 0, at: 30 }).is_err());
        assert_eq!(history.undo_label(), Some("Split"));

        assert!(history.undo());
        assert_eq!(history.timeline(), &one_clip);
        assert_eq!(history.redo_label(), Some("Split"));
        assert!(history.undo());
        assert_eq!(history.timeline(), &empty);
        assert!(!history.undo());
        assert!(history.redo());
        assert!(history.redo());
        assert_eq!(history.timeline(), &two_clips);
        assert!(!history.redo());

        // A new edit after an undo drops what could have been redone.
        history.undo();
        history.apply(&Edit::Split { track: 0, at: 50 }).unwrap();
        assert_eq!(history.redo_label(), None);
    }

    /// Throws a few thousand arbitrary edits at a timeline: whatever is accepted must leave it
    /// well formed, whatever is refused must leave it untouched, and undoing everything must
    /// lead back to the start.
    #[test]
    fn arbitrary_edits_keep_the_timeline_well_formed() {
        let mut seed = 0x5eed_u64;
        let mut random = move |below: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) % below) as i64
        };
        let mut history = History::new(Timeline::new("test", RATE));
        // The state each accepted edit started from.
        let mut states = Vec::new();
        for _ in 0..4000 {
            let timeline = history.timeline();
            let ids: Vec<ClipId> = timeline
                .tracks()
                .flat_map(|track| track.clips().map(|(_, clip)| clip.id))
                .collect();
            let any_clip = |pick: i64| ids.get(pick as usize % ids.len().max(1)).copied();
            let track = random(timeline.tracks().len() as u64 + 1) as usize;
            let mode = [Placement::Insert, Placement::Overwrite][random(2) as usize];
            let ripple = random(2) == 0;
            let edit = match random(8) {
                0 => Edit::AddTrack {
                    index: track,
                    kind: TrackKind::Video,
                    name: String::new(),
                },
                1 if random(6) == 0 => Edit::RemoveTrack { index: track },
                1 | 2 => Edit::Place {
                    track,
                    at: random(400),
                    clip: clip(random(300), random(120)),
                    mode,
                },
                3 => Edit::Split {
                    track,
                    at: random(400),
                },
                4 | 5 => Edit::Trim {
                    clip: any_clip(random(64)).unwrap_or(ClipId(0)),
                    edge: [Edge::Start, Edge::End][random(2) as usize],
                    frames: random(81) - 40,
                    ripple,
                },
                6 => Edit::Remove {
                    clip: any_clip(random(64)).unwrap_or(ClipId(0)),
                    ripple,
                },
                _ => Edit::Move {
                    clip: any_clip(random(64)).unwrap_or(ClipId(0)),
                    track,
                    at: random(400),
                    mode,
                    ripple,
                },
            };
            let before = history.timeline().clone();
            let frames_before: i64 = clip_frames(&before);
            // Splitting, and moving a clip in between others, neither lose nor invent a frame.
            let keeps_frames = matches!(
                edit,
                Edit::Split { .. }
                    | Edit::Move {
                        mode: Placement::Insert,
                        ..
                    }
            );
            match history.apply(&edit) {
                Ok(_) => {
                    assert_tidy(history.timeline());
                    if keeps_frames {
                        assert_eq!(clip_frames(history.timeline()), frames_before, "{edit:?}");
                    }
                    states.push(before);
                }
                Err(_) => assert_eq!(history.timeline(), &before, "{edit:?}"),
            }
        }
        assert!(states.len() > 1000, "only {} edits were accepted", states.len());
        let mut undone = 0;
        while history.undo() {
            assert_eq!(Some(history.timeline()), states.pop().as_ref());
            undone += 1;
        }
        assert_eq!(undone, MAX_UNDO_STEPS);
    }

    fn clip_frames(timeline: &Timeline) -> i64 {
        timeline
            .tracks()
            .flat_map(|track| track.clips().map(|(_, clip)| clip.duration))
            .sum()
    }

    #[test]
    fn volume_and_mute_change_the_sound_and_nothing_else() {
        let mut history = History::new(Timeline::new("t", RATE));
        let mut placed = history.timeline().clone();
        let id = place(&mut placed, 0, clip(0, 30), Placement::Insert);
        history = History::new(placed);
        let before = layout(history.timeline(), 0);

        let louder = Edit::SetVolume {
            clip: id,
            volume: 1.5,
        };
        history.apply(&louder).unwrap();
        let mute = Edit::SetMuted {
            track: 0,
            muted: true,
        };
        history.apply(&mute).unwrap();
        let timeline = history.timeline();
        assert_eq!(timeline.clip(id).unwrap().1.volume, 1.5);
        assert!(timeline.track(0).unwrap().muted);
        assert_eq!(layout(timeline, 0), before);
        assert_eq!(history.undo_label(), Some("Mute"));

        history.undo();
        assert!(!history.timeline().track(0).unwrap().muted);
        history.undo();
        assert_eq!(history.timeline().clip(id).unwrap().1.volume, 1.0);

        for volume in [-0.5, f32::NAN, f32::INFINITY] {
            let refused = history.apply(&Edit::SetVolume { clip: id, volume });
            assert_eq!(refused, Err(EditError::OutOfBounds));
        }
        let missing = history.apply(&Edit::SetMuted {
            track: 3,
            muted: true,
        });
        assert_eq!(missing, Err(EditError::NoSuchTrack(3)));
    }

    #[test]
    fn a_track_can_be_moved_and_the_main_one_stays_the_main_one() {
        let mut timeline = Timeline::new("t", RATE);
        let add = |index, name: &str| Edit::AddTrack { index, kind: TrackKind::Video, name: name.to_string() };
        timeline.apply(&add(1, "Over")).unwrap();
        timeline.apply(&add(0, "Under")).unwrap();
        let names = |timeline: &Timeline| -> Vec<String> { timeline.tracks().map(|track| track.name.clone()).collect() };
        let main = names(&timeline)[1].clone();
        assert_eq!(timeline.main_track(), Some(1));
        let mut history = History::new(timeline);
        history.apply(&Edit::MoveTrack { from: 0, to: 2 }).unwrap();
        assert_eq!(names(history.timeline()), [main.as_str(), "Over", "Under"]);
        assert_eq!(history.timeline().main_track(), Some(0));
        history.apply(&Edit::MoveTrack { from: 0, to: 1 }).unwrap();
        assert_eq!(names(history.timeline()), ["Over", main.as_str(), "Under"]);
        // Which one is magnetic goes along, into the file too.
        assert_eq!(history.timeline().main_track(), Some(1));
        let back = Timeline::from_otio(&history.timeline().to_otio()).unwrap();
        assert_eq!(back.main_track(), Some(1));
        history.undo();
        assert_eq!(names(history.timeline()), [main.as_str(), "Over", "Under"]);
        assert_eq!(history.apply(&Edit::MoveTrack { from: 0, to: 3 }), Err(EditError::NoSuchTrack(3)));
    }

    #[test]
    fn a_shape_put_on_top_is_over_all_that_is_seen() {
        let mut timeline = Timeline::new("t", RATE);
        place(&mut timeline, 0, clip(0, 300), Placement::Insert);
        let plate = crate::Plate { width: 0.5, height: 0.5, round: [0.0; 4], hides: None };
        // Adds one at `at` and says which track it is on, and of how many.
        let add = |timeline: &mut Timeline, at: i64| {
            let id = timeline.apply(&timeline.add_shape_on_top(Title::shape(plate), at, 90)).unwrap().unwrap();
            assert_eq!(timeline.shots_at(at).last().unwrap().key, [id]);
            (timeline.clip(id).unwrap().0, timeline.tracks().len())
        };
        // Never on the main track; then on the same one while there is room.
        assert_eq!(add(&mut timeline, 0), (1, 2));
        assert_eq!(add(&mut timeline, 100), (1, 2));
        assert_eq!(add(&mut timeline, 50), (2, 3));
        // A hidden track would hide it; an audio track over them all changes nothing.
        timeline.apply(&Edit::SetHidden { track: 2, hidden: true }).unwrap();
        let sound = Edit::AddTrack { index: 3, kind: TrackKind::Audio, name: "Sound".to_string() };
        timeline.apply(&sound).unwrap();
        assert_eq!(add(&mut timeline, 200), (3, 5));
        assert_eq!(timeline.track(4).unwrap().kind, TrackKind::Audio);
    }

    #[test]
    fn hiding_a_track_takes_its_pictures_and_leaves_its_sound() {
        let mut timeline = Timeline::new("t", RATE);
        let add = Edit::AddTrack { index: 1, kind: TrackKind::Video, name: "Over".to_string() };
        timeline.apply(&add).unwrap();
        let below = place(&mut timeline, 0, clip(0, 30), Placement::Insert);
        let over = Edit::Place { track: 1, at: 0, clip: clip(0, 30), mode: Placement::Overwrite };
        let above = timeline.apply(&over).unwrap().unwrap();
        let mut history = History::new(timeline);
        let seen = |timeline: &Timeline| -> Vec<ClipId> {
            timeline.shots_at(5).iter().map(|shot| shot.key[0]).collect()
        };
        let heard = history.timeline().sounds(48_000).len();
        assert_eq!(seen(history.timeline()), [below, above]);

        history.apply(&Edit::SetHidden { track: 1, hidden: true }).unwrap();
        assert_eq!(seen(history.timeline()), [below]);
        assert_eq!(history.timeline().picture_at(5).unwrap().0.id, below);
        assert_eq!(history.timeline().sounds(48_000).len(), heard);
        assert_eq!(history.undo_label(), Some("Hide track"));
        let back = Timeline::from_otio(&history.timeline().to_otio()).unwrap();
        assert!(back.track(1).unwrap().hidden && !back.track(0).unwrap().hidden);

        history.apply(&Edit::SetHidden { track: 1, hidden: false }).unwrap();
        assert_eq!(seen(history.timeline()), [below, above]);
        assert!(!history.timeline().to_otio().contains("hidden"));
        let missing = history.apply(&Edit::SetHidden { track: 9, hidden: true });
        assert_eq!(missing, Err(EditError::NoSuchTrack(9)));
    }

    #[test]
    fn sound_goes_on_the_lowest_audio_track_or_a_new_one() {
        let mut timeline = Timeline::new("Film", Rate::new(30, 1));
        let song = asset("C:/music/song.mp3", Rate::new(30, 1), 61, true);
        timeline.apply(&timeline.append_asset(&song).unwrap()).unwrap();
        timeline.apply(&timeline.append_asset(&song).unwrap()).unwrap();
        assert_eq!(timeline.tracks().len(), 2);
        let track = timeline.track(1).unwrap();
        assert_eq!((track.kind, track.duration()), (TrackKind::Audio, 122));
        assert_eq!(track.clips().next().unwrap().1.name, "song");
        // Placed twice, it is at hand once.
        assert_eq!(timeline.assets().len(), 1);
        // Its end is not cut off at another frame rate.
        let ntsc = NewClip::from_asset(&asset("a.wav", Rate::new(30, 1), 150, true), Rate::new(30000, 1001));
        assert_eq!(ntsc.unwrap().duration, 150);
        let empty = asset("empty.wav", Rate::new(30, 1), 0, true);
        assert!(timeline.append_asset(&empty).is_none());
    }

    #[test]
    fn a_tracks_volume_goes_on_top_of_its_clips() {
        let mut timeline = Timeline::new("Film", RATE);
        timeline.apply(&Edit::AddTrack { index: 1, kind: TrackKind::Audio, name: "Music".into() }).unwrap();
        for (track, name) in [(0, "a.mp4"), (1, "b.wav")] {
            let edit = timeline.place_asset(&asset(name, RATE, 90, track == 1), Some(track), 0, Placement::Overwrite);
            timeline.apply(&edit.unwrap()).unwrap();
        }
        let ids: Vec<ClipId> = timeline.tracks().flat_map(Track::clips).map(|(_, clip)| clip.id).collect();
        timeline.apply(&Edit::SetVolume { clip: ids[1], volume: 0.5 }).unwrap();
        timeline.apply(&Edit::SetTrackVolume { track: 0, volume: 2.0 }).unwrap();
        timeline.apply(&Edit::SetTrackVolume { track: 1, volume: 0.5 }).unwrap();
        let loud = |timeline: &Timeline| {
            let mut gains: Vec<(String, f32)> =
                timeline.sounds(48_000).into_iter().map(|sound| (sound.name.clone(), sound.gain_at(100))).collect();
            gains.sort_by(|one, other| one.0.cmp(&other.0));
            gains
        };
        let wanted = [("a".to_string(), 2.0), ("b".to_string(), 0.25)];
        assert_eq!(loud(&timeline), wanted);
        // Keyed volumes are multiplied too.
        let mut keyed = timeline.clone();
        let mut keys = Keyframes::default();
        keys.put(VolumeProperty, 0, 0.5);
        keyed.apply(&Edit::SetVolumeKeys { clip: ids[1], keyframes: keys }).unwrap();
        assert_eq!(loud(&keyed), wanted);
        let again = Timeline::from_otio(&timeline.to_otio()).unwrap();
        assert_eq!(again.tracks().map(|track| track.volume).collect::<Vec<_>>(), [2.0, 0.5]);
        // Put in one compound clip, on a track twice as loud, they sound as before.
        let media = Arc::new(Media::inside(timeline.compound(&ids, "both").unwrap()));
        timeline.apply(&Edit::Compound { clips: ids, media }).unwrap();
        assert_eq!(loud(&timeline), wanted);
        for volume in [-0.1, f32::NAN, 41.0] {
            assert!(timeline.apply(&Edit::SetTrackVolume { track: 0, volume }).is_err());
        }
    }

    #[test]
    fn a_clip_keeps_how_its_voice_is_softened() {
        let mut timeline = Timeline::new("Film", RATE);
        for name in ["a.wav", "b.wav"] {
            timeline.apply(&timeline.append_asset(&asset(name, RATE, 90, true)).unwrap()).unwrap();
        }
        let ids: Vec<ClipId> = timeline.tracks().flat_map(Track::clips).map(|(_, clip)| clip.id).collect();
        let soften = Soften { s: 0.5, p: 0.25, taken: false };
        timeline.apply(&Edit::SetSoften { clip: ids[0], soften }).unwrap();
        let heard = |timeline: &Timeline| timeline.sounds(48_000).iter().map(|sound| sound.soften).collect::<Vec<_>>();
        assert_eq!(heard(&timeline), [soften, Soften::default()]);
        let away = timeline.softened_away(&ids[..1]);
        assert_eq!(heard(&away), [Soften { taken: true, ..soften }]);
        // Listening to that is never saved.
        let again = Timeline::from_otio(&away.to_otio()).unwrap();
        assert_eq!(heard(&again), [soften]);
        // Through a compound clip the stronger of the two counts.
        let media = Arc::new(Media::inside(timeline.compound(&ids, "both").unwrap()));
        let outer = timeline.apply(&Edit::Compound { clips: ids, media }).unwrap().unwrap();
        timeline.apply(&Edit::SetSoften { clip: outer, soften: Soften { s: 0.25, p: 0.5, taken: false } }).unwrap();
        let (one, other) = (Soften { s: 0.5, p: 0.5, taken: false }, Soften { s: 0.25, p: 0.5, taken: false });
        assert_eq!(heard(&timeline), [one, other]);
        assert_eq!(heard(&Timeline::from_otio(&timeline.to_otio()).unwrap()), [one, other]);
        let wrong = Soften { s: 1.5, ..soften };
        assert!(timeline.apply(&Edit::SetSoften { clip: outer, soften: wrong }).is_err());
    }

    fn photo(path: &str) -> Asset {
        Asset::new(Arc::new(Media::from_photo(Path::new(path), RATE)), false)
    }

    #[test]
    fn a_photo_comes_in_at_five_seconds_and_can_be_any_length() {
        let mut timeline = Timeline::new("Film", RATE);
        timeline.apply(&timeline.append_asset(&photo("a.JPG")).unwrap()).unwrap();
        let clip = |timeline: &Timeline| timeline.tracks().flat_map(Track::clips).next().unwrap().1.clone();
        let id = clip(&timeline).id;
        assert_eq!(clip(&timeline).duration, 150);
        timeline.apply(&Edit::Trim { clip: id, edge: Edge::End, frames: 3000, ripple: true }).unwrap();
        timeline.apply(&Edit::Trim { clip: id, edge: Edge::Start, frames: -600, ripple: true }).unwrap();
        let long = clip(&timeline);
        assert_eq!((long.duration, long.source_start), (3750, -600));
        // It shows its one picture all along.
        assert!([0, 700, 3749].iter().all(|offset| long.media_frame(*offset, RATE) == 0));
        // As long after being saved.
        let again = Timeline::from_otio(&timeline.to_otio()).unwrap();
        assert_eq!(clip(&again).media, long.media);
        assert_eq!((clip(&again).duration, clip(&again).source_start), (3750, -600));
        // A film in its place starts at its beginning.
        let film = asset("b.mp4", RATE, 9000, false);
        timeline.apply(&Edit::Replace { clips: vec![id], old: None, with: film, start: None }).unwrap();
        assert_eq!((clip(&timeline).duration, clip(&timeline).source_start), (3750, 0));
        // And a photo in place of a film fits whatever part that showed.
        timeline.apply(&Edit::Trim { clip: id, edge: Edge::Start, frames: 500, ripple: true }).unwrap();
        timeline.apply(&Edit::Replace { clips: vec![id], old: None, with: photo("a.jpg"), start: None }).unwrap();
        assert_eq!(clip(&timeline).duration, 3250);
        let part = |range| match timeline.place_part(&photo("a.png"), Some(range), None, 0, Placement::Insert) {
            Some(Edit::Many { edits, .. }) => edits.into_iter().find_map(|edit| match edit {
                Edit::Place { clip, .. } => Some(clip.duration),
                _ => None,
            }),
            _ => None,
        };
        assert_eq!((part(0.0..12.0), part(0.0..f64::MAX), part(2.0..f64::MAX)), (Some(360), Some(150), Some(150)));
    }

    #[test]
    fn a_photo_leaves_the_rate_and_shape_to_the_first_film() {
        let mut timeline = Timeline::new("Film", RATE);
        timeline.apply(&timeline.append_asset(&photo("a.jpg")).unwrap()).unwrap();
        assert_eq!((timeline.rate(), timeline.first_clip_rate()), (RATE, None));
        assert_eq!(timeline.first_shot().unwrap().clip.name, "a");
        let sixty = Rate::new(60, 1);
        timeline.apply(&timeline.append_asset(&asset("b.mp4", sixty, 600, false)).unwrap()).unwrap();
        assert_eq!((timeline.rate(), timeline.first_clip_rate()), (sixty, Some(sixty)));
        let spans: Vec<_> = timeline.tracks().flat_map(Track::clips).map(|(at, clip)| (at, clip.duration)).collect();
        assert_eq!(spans, [(0, 300), (300, 600)]);
        assert_eq!(timeline.first_shot().unwrap().clip.name, "b");
        assert_eq!(timeline.sounds(48_000).len(), 1);
    }

    #[test]
    fn a_photo_saved_as_a_film_of_two_frames_is_a_photo_again() {
        let mut timeline = Timeline::new("Film", RATE);
        let old = Arc::new(Media::from_path(Path::new("a.png"), Rate::new(25, 1), 2));
        let clip = NewClip { name: "a".into(), media: old, source_start: 0, duration: 2 };
        timeline.apply(&Edit::Place { track: 0, at: 0, clip, mode: Placement::Insert }).unwrap();
        let again = Timeline::from_otio(&timeline.to_otio()).unwrap();
        let (_, clip) = again.tracks().flat_map(Track::clips).next().unwrap();
        assert_eq!((clip.duration, clip.media.available), (2, None));
        assert!(*again.trim_range(clip.id, Edge::End, true).unwrap().end() > 100_000);
    }

    fn asset(path: &str, rate: Rate, frames: i64, sound: bool) -> Asset {
        Asset::new(Arc::new(Media::from_path(Path::new(path), rate, frames)), sound)
    }

    #[test]
    fn folders_hold_media_and_give_it_up_when_removed() {
        let mut history = History::new(Timeline::new("Film", Rate::new(30, 1)));
        let video = asset("a.mp4", Rate::new(30, 1), 60, false);
        let song = asset("b.mp3", Rate::new(30, 1), 60, true);
        let folder_of = |history: &History, index: usize| history.timeline().assets()[index].folder.clone();
        history.apply(&Edit::AddAssets { assets: vec![video.clone()] }).unwrap();
        // Into a folder in a folder, both made; the song was not at hand before.
        let assets = vec![video, song];
        history.apply(&Edit::MoveAssets { assets, folder: "Shoot/Day 1".to_string() }).unwrap();
        assert_eq!(history.timeline().folders(), ["Shoot", "Shoot/Day 1"]);
        assert_eq!((folder_of(&history, 0), folder_of(&history, 1)), ("Shoot/Day 1".into(), "Shoot/Day 1".into()));
        // No second one by the same name, and none inside itself.
        assert!(history.apply(&Edit::AddFolder { path: "shoot".to_string() }).is_err());
        let rename = |from: &str, to: &str| Edit::RenameFolder { from: from.into(), to: to.into() };
        assert!(history.apply(&rename("Shoot", "Shoot/Inner")).is_err());
        history.apply(&rename("Shoot", "shoot")).unwrap();
        history.apply(&rename("shoot", "Film")).unwrap();
        assert_eq!(history.timeline().folders(), ["Film", "Film/Day 1"]);
        assert_eq!(folder_of(&history, 0), "Film/Day 1");
        // A name that only starts the same is another folder.
        history.apply(&Edit::AddFolder { path: "Film 2".to_string() }).unwrap();
        history.apply(&Edit::RemoveFolder { path: "Film".to_string() }).unwrap();
        assert_eq!(history.timeline().folders(), ["Day 1", "Film 2"]);
        assert_eq!(folder_of(&history, 1), "Day 1");
        history.apply(&Edit::RemoveFolder { path: "Day 1".to_string() }).unwrap();
        assert_eq!(folder_of(&history, 0), "");
        for _ in 0..6 {
            history.undo();
        }
        assert_eq!(folder_of(&history, 0), "");
        assert!(history.timeline().folders().is_empty());
    }

    #[test]
    fn importing_leaves_the_tracks_alone_and_can_be_undone() {
        let mut history = History::new(Timeline::new("Film", Rate::new(30, 1)));
        let assets = vec![
            asset("a.mp4", Rate::new(60, 1), 600, false),
            asset("b.mp3", Rate::new(30, 1), 90, true),
            asset("a.mp4", Rate::new(60, 1), 600, false),
        ];
        history.apply(&Edit::AddAssets { assets }).unwrap();
        assert_eq!(history.timeline().assets().len(), 2);
        assert_eq!(history.timeline().duration(), 0);
        history.apply(&Edit::RemoveAsset { index: 0 }).unwrap();
        assert_eq!(history.timeline().assets().len(), 1);
        assert!(history.apply(&Edit::RemoveAsset { index: 1 }).is_err());
        history.undo();
        history.undo();
        assert!(history.timeline().assets().is_empty());
    }

    #[test]
    fn the_first_video_placed_sets_the_frame_rate() {
        let mut history = History::new(Timeline::new("Film", Rate::new(30, 1)));
        let video = asset("a.mp4", Rate::new(60, 1), 600, false);
        let edit = history.timeline().append_asset(&video).unwrap();
        history.apply(&edit).unwrap();
        assert_eq!(history.timeline().rate(), Rate::new(60, 1));
        assert_eq!(history.timeline().duration(), 600);
        history.undo();
        assert_eq!(history.timeline().rate(), Rate::new(30, 1));
    }

    /// Three clips of 100 frames from the middle of long files, touching, on a track that is
    /// magnetic or not.
    fn touching_clips(magnetic: bool) -> (Timeline, [ClipId; 3]) {
        let mut timeline = Timeline::new("Film", Rate::new(30, 1));
        timeline.apply(&Edit::SetMagnetic { track: 0, magnetic }).unwrap();
        let ids = [0, 100, 200].map(|at| {
            let media = Arc::new(Media::from_path(Path::new("a.mp4"), Rate::new(30, 1), 900));
            let clip = NewClip { name: at.to_string(), media, source_start: 300, duration: 100 };
            let place = Edit::Place { track: 0, at, clip, mode: Placement::Overwrite };
            timeline.apply(&place).unwrap().unwrap()
        });
        (timeline, ids)
    }

    fn spans(timeline: &Timeline) -> Vec<(i64, i64, i64)> {
        let crossed = |clip: &Clip| clip.transition_in.filter(|way| way.overlap).map_or(0, |way| way.duration);
        let clips = timeline.track(0).unwrap().clips();
        clips.map(|(start, clip)| (start, clip.duration, crossed(clip))).collect()
    }

    #[test]
    fn clips_pushed_together_crossfade_and_come_apart_whole() {
        for magnetic in [false, true] {
            let (mut timeline, [_, b, _]) = touching_clips(magnetic);
            let whole = timeline.clone();
            // The middle one, back into the first.
            let cross = |before, after| Edit::Cross {
                clip: b, track: 0, at: 100, ripple: magnetic, before, after,
            };
            timeline.apply(&cross(20, 0)).unwrap();
            let third = if magnetic { 180 } else { 200 };
            assert_eq!(spans(&timeline), [(0, 80, 0), (80, 100, 20), (third, 100, 0)]);
            // Given another look, and pushed further: it keeps the look.
            let recipe = Recipe { blur: 0.5, ..Recipe::DISSOLVE };
            let way = Transition { recipe, duration: 20, overlap: true };
            timeline.apply(&Edit::SetTransition { clip: b, edge: Edge::Start, transition: Some(way) }).unwrap();
            timeline.apply(&cross(30, 0)).unwrap();
            assert_eq!(spans(&timeline)[..2], [(0, 70, 0), (70, 100, 30)]);
            assert_eq!(timeline.clip(b).unwrap().1.transition_in.unwrap().recipe, recipe);
            // Kept in the file.
            let read = Timeline::from_otio(&timeline.to_otio()).unwrap();
            assert_eq!(spans(&read), spans(&timeline));
            // Pulled out again, all is as it was.
            let mode = if magnetic { Placement::Insert } else { Placement::Overwrite };
            let back = Edit::Move { clip: b, track: 0, at: 100, mode, ripple: magnetic };
            timeline.apply(&back).unwrap();
            assert_eq!(spans(&timeline), spans(&whole));
            // On into the third.
            timeline.apply(&cross(0, 25)).unwrap();
            let start = if magnetic { 100 } else { 125 };
            assert_eq!(spans(&timeline)[1..], [(start, 75, 0), (start + 75, 100, 25)]);
            timeline.apply(&back).unwrap();
            assert_eq!(spans(&timeline), spans(&whole));
            // Never all the way through.
            assert!(timeline.apply(&cross(100, 0)).is_err());
            // Deleted, the first has its end back.
            timeline.apply(&cross(20, 0)).unwrap();
            timeline.apply(&Edit::Remove { clip: b, ripple: magnetic }).unwrap();
            assert_eq!(spans(&timeline)[0], (0, 100, 0));
        }
    }

    #[test]
    fn clips_moved_together_keep_their_places() {
        let (mut timeline, [a, b, c]) = touching_clips(false);
        let track = Edit::AddTrack { index: 1, kind: TrackKind::Video, name: "Up".to_string() };
        timeline.apply(&track).unwrap();
        // The last two crossfade, and go together with it.
        let cross = Edit::Cross { clip: c, track: 0, at: 200, ripple: false, before: 20, after: 0 };
        timeline.apply(&cross).unwrap();
        let before = timeline.clone();
        let shift = |clips: &[ClipId], by, lanes| Edit::MoveTogether { clips: clips.to_vec(), by, lanes };
        timeline.apply(&shift(&[c, b], 50, 0)).unwrap();
        assert_eq!(spans(&timeline), [(0, 100, 0), (150, 80, 0), (230, 100, 20)]);
        // Up a track, and back to where they were.
        timeline.apply(&shift(&[b, c], -30, 1)).unwrap();
        assert_eq!(timeline.clip(b).map(|(track, _, start)| (track, start)), Some((1, 120)));
        timeline.apply(&shift(&[b, c], -20, -1)).unwrap();
        assert_eq!(spans(&timeline), spans(&before));
        // Not over one that stays, off the tracks, or before the start.
        assert_eq!(timeline.apply(&shift(&[b, c], -10, 0)), Err(EditError::InTheWay(a)));
        assert!(timeline.apply(&shift(&[b, c], 0, 2)).is_err());
        assert!(timeline.apply(&shift(&[a, b, c], -1, 0)).is_err());
        // Taken from its crossfade, each has all of it back.
        timeline.apply(&shift(&[c], 100, 0)).unwrap();
        assert_eq!(spans(&timeline), [(0, 100, 0), (100, 100, 0), (280, 100, 0)]);
    }

    #[test]
    fn clips_moved_together_on_a_magnetic_track_go_in_together() {
        let (mut timeline, [a, b, c]) = touching_clips(true);
        timeline.apply(&Edit::MoveTogether { clips: vec![a, b], by: 90, lanes: 0 }).unwrap();
        let order: Vec<ClipId> = timeline.track(0).unwrap().clips().map(|(_, clip)| clip.id).collect();
        assert_eq!(order, [c, a, b]);
        assert_eq!(timeline.duration(), 300);
    }
}
