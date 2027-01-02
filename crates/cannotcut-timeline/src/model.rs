use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value};

use crate::Grade;
use crate::nest::Nested;
use crate::title::Title;
use crate::animate::{Pose, TEXT_PROPERTIES, TextAnimation, TextProperty, pose};
use crate::grade::{GRADE_PROPERTIES, GradeProperty};
use crate::steady::Steady;
use crate::style::{Style, StyleProperty};
use crate::transform::{Key, Keyed, Keyframes, Transform, transform_at};
use crate::transition::{Phase, Transition, progress};

/// No timeline is longer than this many frames; keeps frame arithmetic far from overflowing.
pub(crate) const MAX_FRAMES: i64 = 1 << 40;

/// Frames per second as an exact fraction, such as 30000/1001.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    pub num: u32,
    pub den: u32,
}

impl Rate {
    pub const fn new(num: u32, den: u32) -> Self {
        Self { num, den }
    }

    pub fn as_f64(self) -> f64 {
        f64::from(self.num) / f64::from(self.den)
    }

    /// The exact rate a floating-point number from a file stands for. Whole rates and the NTSC
    /// ones (30000/1001 and its kin, however loosely written) are recognised; anything else is
    /// taken to the thousandth.
    pub fn from_f64(rate: f64) -> Option<Self> {
        if !rate.is_finite() || rate < 0.001 || rate > 100_000.0 {
            return None;
        }
        let whole = rate.round();
        if (rate - whole).abs() < 1e-6 {
            return Some(Self::new(whole as u32, 1));
        }
        let ntsc = (rate * 1.001).round();
        if (rate - ntsc / 1.001).abs() < 0.005 {
            return Some(Self::new(ntsc as u32 * 1000, 1001));
        }
        let (num, den) = ((rate * 1000.0).round() as u32, 1000);
        let divisor = gcd(num, den);
        Some(Self::new(num / divisor, den / divisor))
    }

    /// The frame at rate `to` that is showing when frame `frame` at this rate starts.
    pub fn rescale(self, frame: i64, to: Rate) -> i64 {
        self.scaled(frame, to).0
    }

    /// The first frame at rate `to` that starts no earlier than frame `frame` at this rate.
    pub(crate) fn rescale_up(self, frame: i64, to: Rate) -> i64 {
        let (floor, remainder, _) = self.scaled(frame, to);
        floor + i64::from(remainder > 0)
    }

    /// Like [`rescale`](Self::rescale), but to the nearest frame instead of the one showing.
    pub fn rescale_nearest(self, frame: i64, to: Rate) -> i64 {
        let (floor, remainder, divisor) = self.scaled(frame, to);
        floor + i64::from(remainder * 2 >= divisor)
    }

    /// `frame` converted to rate `to`: the quotient, the remainder, and the divisor.
    fn scaled(self, frame: i64, to: Rate) -> (i64, i128, i128) {
        let numerator = i128::from(frame) * i128::from(self.den) * i128::from(to.num);
        let divisor = i128::from(self.num.max(1)) * i128::from(to.den.max(1));
        (
            numerator.div_euclid(divisor) as i64,
            numerator.rem_euclid(divisor),
            divisor,
        )
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a.max(1) } else { gcd(b, a % b) }
}

/// A run of frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRange {
    pub start: i64,
    pub duration: i64,
}

/// The parts of an OpenTimelineIO object cannotcut does not interpret. They are kept, so a file
/// from another tool does not lose them by passing through.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    pub metadata: Map<String, Value>,
    pub effects: Vec<Value>,
    pub markers: Vec<Value>,
}

/// The endings of files that are photos. A GIF is not among them: it may move.
pub const PHOTO_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "jpe", "jfif", "webp", "bmp", "tif", "tiff"];

/// How long a photo put on the timeline lasts at first, in seconds.
pub const PHOTO_SECONDS: f64 = 5.0;

/// A media file that clips play from.
#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    /// Where the file is: a `file://` URL or a path, possibly relative to the project file.
    /// None when the project knows the file is missing, and for a project kept inside the one
    /// that uses it, which is no file.
    pub target: Option<String>,
    /// The file's own frame rate.
    pub rate: Rate,
    /// The frames the file holds, at `rate`, when known. Media with a start timecode begins
    /// above zero.
    pub available: Option<FrameRange>,
    pub name: String,
    pub metadata: Map<String, Value>,
    /// When the media is another project: that project, loaded. A linked one is not saved
    /// with the project using it; it is loaded again from `target`. One kept inside is saved
    /// in the using project's file.
    pub project: Option<Arc<Nested>>,
    /// When the media is words the editor draws, a text clip's: what they are and how they
    /// look. Such media has no file and no end.
    pub title: Option<Title>,
}

impl Media {
    /// A file on disk with `frames` frames at `rate`.
    pub fn from_path(path: &Path, rate: Rate, frames: i64) -> Self {
        Self {
            target: Some(file_url(path)),
            rate,
            available: Some(FrameRange {
                start: 0,
                duration: frames,
            }),
            name: String::new(),
            metadata: Map::new(),
            project: None,
            title: None,
        }
    }

    /// A photo on disk, as media on a timeline at `rate`. It has no end: its clips can be as long
    /// as they like.
    pub fn from_photo(path: &Path, rate: Rate) -> Self {
        Self { available: None, ..Self::from_path(path, rate, 0) }
    }

    /// Whether it is a photo: a file of one picture, by its name, which shows for as long as a
    /// clip of it lasts.
    pub fn is_photo(&self) -> bool {
        self.project.is_none()
            && self.title.is_none()
            && self.path().is_some_and(|path| {
                let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
                PHOTO_EXTENSIONS.contains(&ending.as_str())
            })
    }

    /// Words the editor draws, as media for a text clip on a timeline at `rate`.
    pub fn from_title(title: Title, rate: Rate) -> Self {
        Self {
            target: None,
            rate,
            available: None,
            name: String::new(),
            metadata: Map::new(),
            project: None,
            title: Some(title),
        }
    }

    /// Whether the two are the same file.
    pub fn is_same(&self, other: &Self) -> bool {
        self.target.is_some() && self.target == other.target
    }

    /// The same media showing other words: what a text clip edited plays.
    pub fn with_title(&self, title: Title) -> Self {
        Self {
            title: Some(title),
            ..self.clone()
        }
    }

    /// The `target` that [`from_path`](Self::from_path) gives a file.
    pub fn target_for(path: &Path) -> String {
        file_url(path)
    }

    /// The file's path as written in the project; a relative one is relative to the project
    /// file.
    pub fn path(&self) -> Option<PathBuf> {
        let target = self.target.as_deref()?;
        let Some(rest) = target.strip_prefix("file:") else {
            return Some(PathBuf::from(target));
        };
        let decoded = percent_decode(rest);
        // `file:///C:/clips/a.mp4` is a path with a drive, `file:///home/a.mp4` an absolute one
        // and `file://server/share/a.mp4` one on the network.
        let local = decoded
            .strip_prefix("///")
            .or_else(|| decoded.strip_prefix("//localhost/"));
        let path = match local {
            Some(local) if has_drive(local) => local.to_string(),
            Some(local) => format!("/{local}"),
            None => match decoded.strip_prefix('/') {
                Some(local) if has_drive(local) => local.to_string(),
                _ => decoded,
            },
        };
        Some(PathBuf::from(path))
    }
}

/// What is heard of a clip's sound: all of it, or with the voice taken out or left alone, as
/// far as it can be told from the rest (see the audio crate).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Vocals {
    #[default]
    Keep,
    Remove,
    Only,
}

impl Vocals {
    pub const ALL: [Self; 3] = [Self::Keep, Self::Remove, Self::Only];

    pub fn key(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Remove => "remove",
            Self::Only => "only",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|vocals| vocals.key() == key)
    }
}

/// How much a voice's S and P sounds are softened in the moments they stick out: 0 not at all, 1
/// as far as it goes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Soften {
    pub s: f32,
    pub p: f32,
    /// Only what is taken away is heard, to set them by ear. Never saved with a project.
    pub taken: bool,
}

impl Soften {
    pub fn is_valid(self) -> bool {
        (0.0..=1.0).contains(&self.s) && (0.0..=1.0).contains(&self.p)
    }

    /// Of a clip's own and that of the compound clip it is heard through, the stronger of each.
    pub(crate) fn with(self, outer: Self) -> Self {
        Self { s: self.s.max(outer.s), p: self.p.max(outer.p), taken: self.taken || outer.taken }
    }
}

/// Media a project has at hand, whether or not a clip plays it: what the media panel lists.
#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub media: Arc<Media>,
    /// It has sound alone, so its clips go on audio tracks.
    pub sound: bool,
    /// The folder of the media panel it is in (see [`Timeline::folders`]); empty at the top.
    pub folder: String,
}

/// Between a folder and one in it, in their paths: `Music/Intro`.
pub const FOLDER_SEPARATOR: char = '/';

/// The folder `path` is in; empty for one at the top.
pub fn parent_folder(path: &str) -> &str {
    path.rsplit_once(FOLDER_SEPARATOR).map_or("", |(parent, _)| parent)
}

/// Whether `path` is `folder` or somewhere in it. Everything is in the top one.
pub fn is_in_folder(path: &str, folder: &str) -> bool {
    folder.is_empty()
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(FOLDER_SEPARATOR))
}

/// A folder's path as it is kept: no empty names, no spaces round them.
pub(crate) fn tidy_folder(path: &str) -> String {
    let names: Vec<&str> =
        path.split(FOLDER_SEPARATOR).map(str::trim).filter(|name| !name.is_empty()).collect();
    names.join("/")
}

impl Asset {
    /// Media at the top of the media panel.
    pub fn new(media: Arc<Media>, sound: bool) -> Self {
        Self { media, sound, folder: String::new() }
    }

    /// Whether the two are the same file, or the same project kept inside this one.
    pub fn is_same(&self, media: &Arc<Media>) -> bool {
        Arc::ptr_eq(&self.media, media)
            || (self.media.target.is_some() && self.media.target == media.target)
    }

    /// The kind of track its clips go on.
    pub fn track_kind(&self) -> TrackKind {
        if self.sound { TrackKind::Audio } else { TrackKind::Video }
    }
}

fn has_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn file_url(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let prefix = if has_drive(&path) {
        "file:///"
    } else if path.starts_with("//") {
        "file:"
    } else if path.starts_with('/') {
        "file://"
    } else {
        // A relative path stays one; it is resolved against the project file.
        ""
    };
    let mut url = String::from(prefix);
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = (bytes[index] == b'%')
            .then(|| text.get(index + 1..index + 3))
            .flatten()
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        match escaped {
            Some(byte) => {
                decoded.push(byte);
                index += 3;
            }
            None => {
                decoded.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The way shadows fall in a new project: down and to the right.
pub const LIGHT: f32 = 45.0;

/// Names a clip for as long as it is on the timeline, whatever happens around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ClipId(pub(crate) u64);

impl ClipId {
    /// The number it goes by outside the editor, such as for another program editing the
    /// project; it names the same clip until the project is opened again.
    pub fn number(self) -> u64 {
        self.0
    }

    /// The clip a number names (see [`number`](Self::number)), if there is one by it.
    pub fn from_number(number: u64) -> Self {
        Self(number)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub id: ClipId,
    pub name: String,
    pub media: Arc<Media>,
    /// Where in the media the clip begins: timeline frames after the media's first frame.
    pub source_start: i64,
    /// Length on the timeline, in timeline frames.
    pub duration: i64,
    pub enabled: bool,
    /// How loud its sound plays: 1 as recorded, 0 silent, 2 twice as strong. With keyframes it
    /// goes by those.
    pub volume: f32,
    pub volume_keys: Keyframes<VolumeProperty>,
    /// Where its picture sits in the frame, over the tracks below; each number that has
    /// keyframes goes by those instead.
    pub transform: Transform,
    /// Values its transform's numbers reach at chosen frames of its media; in between each goes
    /// from one to the next.
    pub keyframes: Keyframes,
    /// How it comes in over the clip before it on its track, instead of cutting to it.
    pub transition_in: Option<Transition>,
    /// How it goes out over its last frames, off whatever is below it: its recipe's way in,
    /// played backwards. Kept but not seen while a clip that comes in by a transition of its
    /// own follows straight on (see [`Track::ways`]); it is never a crossfade.
    pub transition_out: Option<Transition>,
    /// How fast its media plays: 1 as recorded, 2 twice as fast, 0.5 half as fast. Its sound
    /// plays as fast, and goes up or down in pitch with it.
    pub speed: f64,
    /// Its colour and filters (see [`Grade`]); each slider that has keyframes goes by those.
    pub grade: Grade,
    pub grade_keys: Keyframes<GradeProperty>,
    /// Its shadows and lines (see [`Style`]); each number that has keyframes goes by those.
    pub style: Style,
    pub style_keys: Keyframes<StyleProperty>,
    /// How its words come in, go out and move (see [`TextAnimation`]), for a text clip; each
    /// number that has keyframes goes by those.
    pub animation: TextAnimation,
    pub animation_keys: Keyframes<TextProperty>,
    /// Whether what its media leaves see-through (a MOV with alpha, say) is seen through to
    /// what is under it; off, its pictures cover whole. Media without alpha covers whole
    /// either way.
    pub transparency: bool,
    /// Whether the voice in its sound is heard, and the rest.
    pub vocals: Vocals,
    /// How many semitones its sound is raised, or lowered, on top of what its speed does.
    pub pitch: f32,
    /// For how many frames from its start its sound comes up, and before its end goes down. As
    /// they go by its edges, trimming leaves them there. More than fits is shared out: see
    /// [`fades`](Self::fades).
    pub fade_in: i64,
    pub fade_out: i64,
    /// Whether moments that would be too loud once raised are turned down.
    pub limit: bool,
    /// How far a voice's harsh S sounds and the thump of its P sounds are turned down.
    pub soften: Soften,
    /// It goes along with the clip it starts over, wherever an edit takes that: see
    /// [`Timeline::host_of`].
    pub attached: bool,
    /// How its volume was last made to go down under a voice, if it was.
    pub dips: Option<Dips>,
    /// How its shake is taken out, for a clip of a media file with pictures.
    pub steady: Option<Steady>,
    pub extras: Extras,
}

/// Music turned down under a voice by volume keyframes: how, and which those are.
#[derive(Clone, Debug, PartialEq)]
pub struct Dips {
    /// The track the voice is on.
    pub voice: usize,
    /// The volume while somebody speaks, and while nobody does.
    pub under: f32,
    pub between: f32,
    /// How long, in seconds, nobody has to speak for it to come up again, and how long that
    /// takes.
    pub pause: f64,
    pub change: f64,
    /// The keyframes made, as they were made: one no longer so was changed by hand.
    pub made: Vec<Key>,
}

impl Dips {
    pub const USUAL: Self = Self { voice: 0, under: 0.08, between: 0.3, pause: 1.5, change: 0.5, made: Vec::new() };
}

/// The loudest a clip is made: 40 is 32 dB. A file may say more.
pub const MOST_VOLUME: f32 = 40.0;

/// How far a clip's pitch goes, in semitones.
pub const PITCHES: std::ops::RangeInclusive<f32> = -24.0..=24.0;

/// A clip's volume, as a number that can have keyframes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumeProperty;

impl Keyed for VolumeProperty {
    const EVERY: &'static [Self] = &[Self];

    fn place(self) -> usize {
        0
    }

    fn key_name(self) -> &'static str {
        "volume"
    }

    fn takes(self, value: f32) -> bool {
        value.is_finite() && value >= 0.0
    }
}

/// The slowest and fastest a clip plays.
pub const SPEEDS: std::ops::RangeInclusive<f64> = 0.1..=10.0;

impl Clip {
    /// The colour and filters its picture is drawn with: its own, but none for words, which
    /// are drawn in the colour chosen for them.
    pub fn picture_grade(&self) -> Grade {
        self.picture_grade_at(0)
    }

    /// The same `offset` timeline frames into the clip, its keyed sliders as their keyframes
    /// have them there.
    pub fn picture_grade_at(&self, offset: i64) -> Grade {
        if self.media.title.is_some() {
            Grade::NEUTRAL
        } else {
            self.grade_at(offset)
        }
    }

    /// Its colour and filters `offset` timeline frames into the clip.
    pub fn grade_at(&self, offset: i64) -> Grade {
        if self.grade_keys.is_empty() {
            return self.grade;
        }
        let at = self.source_at(offset);
        let mut grade = self.grade;
        for property in GRADE_PROPERTIES {
            if let Some(value) = self.grade_keys.value_at(property, at) {
                grade = property.setting().set(&grade, value);
            }
        }
        grade
    }

    /// Where the clip's picture sits `offset` timeline frames into the clip.
    pub fn transform_at(&self, offset: i64) -> Transform {
        transform_at(self.transform, &self.keyframes, self.source_at(offset))
    }

    /// Its animators `offset` timeline frames into the clip, their keyed numbers as their
    /// keyframes have them there.
    pub fn animation_at(&self, offset: i64) -> TextAnimation {
        let at = self.source_at(offset);
        let mut animation = self.animation;
        for property in TEXT_PROPERTIES {
            let Some(mut animator) = animation.get(property.slot) else {
                continue;
            };
            if let Some(value) = self.animation_keys.value_at(property, at) {
                property.field.set(&mut animator, value);
                animation.set(property.slot, Some(animator));
            }
        }
        animation
    }

    /// How its words look `offset` timeline frames into the clip, at `rate`: None for a clip
    /// without words or animators.
    pub fn pose_at(&self, offset: i64, rate: Rate) -> Option<Pose> {
        let title = self.media.title.as_ref()?;
        if self.animation.is_none() {
            return None;
        }
        let seconds = |frames: i64| (frames as f64 / rate.as_f64()) as f32;
        Some(pose(
            &title.text,
            &self.animation_at(offset),
            seconds(offset),
            seconds(self.duration),
        ))
    }

    /// Which of its words is spoken `offset` timeline frames into the clip, at `rate`, counted
    /// from its first; None before that, and for a clip whose words do not light up.
    pub fn word_at(&self, offset: i64, rate: Rate) -> Option<usize> {
        let title = self.media.title.as_ref()?;
        let highlight = title.highlight.as_ref().filter(|highlight| highlight.on)?;
        let seconds = |frame: f64| (frame / rate.as_f64()) as f32;
        let (from, to) = (self.source_start as f64, self.source_start as f64 + self.duration as f64 * self.speed);
        // A word is lit from the frame nearest to its start.
        let at = self.source_start as f64 + (offset as f64 + 0.5) * self.speed;
        highlight.word_at(&title.text, seconds(at), seconds(from), seconds(to))
    }

    /// How loud its sound plays `offset` timeline frames into the clip.
    pub fn volume_at(&self, offset: i64) -> f32 {
        self.volume_keys
            .value_at(VolumeProperty, self.source_at(offset))
            .unwrap_or(self.volume)
    }

    /// Its shadows and lines `offset` timeline frames into the clip.
    pub fn style_at(&self, offset: i64) -> Style {
        let at = self.source_at(offset);
        let mut style = self.style;
        for property in StyleProperty::ALL {
            if let Some(value) = self.style_keys.value_at(property, at) {
                property.set(&mut style, value);
            }
        }
        style
    }

    /// The pitch that undoes what the clip's speed does to its sound, as far as it can.
    pub fn counter_pitch(&self) -> f32 {
        // Not -0 at the usual speed.
        ((-12.0 * self.speed.log2()) as f32 + 0.0).clamp(*PITCHES.start(), *PITCHES.end())
    }

    /// How long its fades are in this many frames: as set, or less where both do not fit.
    pub fn fades(&self) -> (i64, i64) {
        let (fade_in, fade_out) = (self.fade_in.clamp(0, self.duration), self.fade_out.clamp(0, self.duration));
        let both = fade_in + fade_out;
        if both <= self.duration {
            return (fade_in, fade_out);
        }
        let first = fade_in * self.duration / both;
        (first, self.duration - first)
    }

    /// Its ways in and out as they fit in it: as set, or less where both do not fit. A crossfade
    /// keeps its length, which is how far two clips were pushed together. With `met`, the clip
    /// after it comes in over it, in place of its own way out.
    pub(crate) fn ways(&self, met: bool) -> (Option<Transition>, Option<Transition>) {
        let most = self.duration;
        let (way_in, way_out) = (self.transition_in, self.transition_out.filter(|_| !met));
        let taken = |way: Option<Transition>| way.map_or(0, |way| way.duration.clamp(0, most));
        let (coming, going) = (taken(way_in), taken(way_out));
        let (coming, going) = if coming + going <= most {
            (coming, going)
        } else if way_in.is_some_and(|way| way.overlap) {
            (coming, most - coming)
        } else {
            let first = coming * most / (coming + going);
            (first, most - first)
        };
        let fitted = |way: Option<Transition>, duration: i64| {
            way.filter(|_| duration > 0).map(|way| Transition { duration, ..way })
        };
        (fitted(way_in, coming), fitted(way_out, going))
    }

    /// Where in the media the clip is `offset` timeline frames in, as `source_start` counts:
    /// timeline frames of the media as recorded. Its keyframes are placed in the same count.
    pub fn source_at(&self, offset: i64) -> i64 {
        self.source_start + (offset as f64 * self.speed).round() as i64
    }

    /// Has the clip begin at `source` in its media; its keyframes stay where they are in it.
    pub(crate) fn start_from(&mut self, source: i64) {
        let by = source - self.source_start;
        self.source_start = source;
        self.shift_keys(by);
    }

    /// Moves every keyframe the clip has `by` frames later in the media.
    pub(crate) fn shift_keys(&mut self, by: i64) {
        self.volume_keys.shift(by);
        if let Some(dips) = &mut self.dips {
            dips.made.iter_mut().for_each(|key| key.at += by);
        }
        self.keyframes.shift(by);
        self.grade_keys.shift(by);
        self.style_keys.shift(by);
        self.animation_keys.shift(by);
    }

    /// How many timeline frames into the clip the media gets to `source` (as `source_at`
    /// counts), rounded down; before the clip's start it is negative.
    pub fn offset_of(&self, source: i64) -> i64 {
        ((source - self.source_start) as f64 / self.speed).floor() as i64
    }

    /// The first frame into the clip at which the media has got to `source`.
    pub(crate) fn offset_reaching(&self, source: i64) -> i64 {
        ((source - self.source_start) as f64 / self.speed).ceil() as i64
    }

    /// The frame of the media file, counted from its first, that shows `offset` timeline
    /// frames into the clip. A photo has only the one.
    pub fn media_frame(&self, offset: i64, timeline_rate: Rate) -> i64 {
        if self.media.is_photo() {
            return 0;
        }
        timeline_rate.rescale(self.source_at(offset), self.media.rate)
    }

    /// How long, in timeline frames, the clip can be at `speed` before its media runs out;
    /// None when the media's length is unknown.
    pub(crate) fn longest_at(&self, speed: f64, timeline_rate: Rate) -> Option<i64> {
        let available = self.media.available?;
        let length = self.media.rate.rescale(available.duration, timeline_rate);
        Some((((length - self.source_start) as f64 / speed).floor() as i64).max(1))
    }

    /// How far, in timeline frames, the clip's end can still move later before the media runs
    /// out; None when the media's length is unknown.
    pub(crate) fn media_left(&self, timeline_rate: Rate) -> Option<i64> {
        let longest = self.longest_at(self.speed, timeline_rate)?;
        Some((longest - self.duration).max(0))
    }
}

/// What a track holds: clips, and gaps where nothing plays.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Clip(Clip),
    /// Its length in timeline frames.
    Gap(i64),
}

impl Item {
    pub fn duration(&self) -> i64 {
        match self {
            Self::Clip(clip) => clip.duration,
            Self::Gap(duration) => *duration,
        }
    }

    /// Cuts the item `at` frames in: this keeps the first part, the rest is returned. A clip's
    /// second part is a clip of its own and gets the next id.
    pub(crate) fn split_off(&mut self, at: i64, next_id: &mut u64) -> Item {
        match self {
            Self::Gap(duration) => {
                let rest = *duration - at;
                *duration = at;
                Self::Gap(rest)
            }
            Self::Clip(clip) => {
                // The second part follows straight on: the first keeps the way in, the second
                // the way out and the fade at the end.
                let rest = Clip {
                    id: new_id(next_id),
                    source_start: clip.source_at(at),
                    duration: clip.duration - at,
                    transition_in: None,
                    fade_in: 0,
                    ..clip.clone()
                };
                clip.duration = at;
                clip.transition_out = None;
                clip.fade_out = 0;
                Self::Clip(rest)
            }
        }
    }
}

pub(crate) fn new_id(next_id: &mut u64) -> ClipId {
    *next_id += 1;
    ClipId(*next_id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
}

/// A row of clips and gaps, back to back from frame zero. Gaps never touch each other, nothing
/// is empty, and a track never ends in a gap.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub name: String,
    pub kind: TrackKind,
    pub enabled: bool,
    /// Its sound is not heard; its pictures still are.
    pub muted: bool,
    /// How loud all its sound plays, on top of each clip's own volume: 1 as it is, 0 silent.
    pub volume: f32,
    /// Its pictures are not seen; its sound still is heard.
    pub hidden: bool,
    /// Its clips keep together: one put in goes in between two, pushing the rest along, and
    /// one taken out or shortened closes the gap. Otherwise clips go where they are put, with
    /// gaps between them. The main track starts so.
    pub magnetic: bool,
    /// Said to hold subtitles, or not to; None leaves it to how it looks (see
    /// `Timeline::subtitle_tracks`).
    pub subtitles: Option<bool>,
    /// Said to hold music, or not to; None leaves it to how it looks (see
    /// `Timeline::music_tracks`).
    pub music: Option<bool>,
    pub extras: Extras,
    pub(crate) items: Vec<Item>,
}

impl Track {
    pub fn new(kind: TrackKind, name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind,
            enabled: true,
            muted: false,
            volume: 1.0,
            hidden: false,
            magnetic: false,
            subtitles: None,
            music: None,
            extras: Extras::default(),
            items: Vec::new(),
        }
    }

    /// Whether its pictures are seen, where it has any.
    pub fn is_seen(&self) -> bool {
        self.enabled && !self.hidden
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Every item with the frame it starts on.
    pub fn placed(&self) -> impl Iterator<Item = (i64, &Item)> {
        self.items.iter().scan(0, |start, item| {
            let at = *start;
            *start += item.duration();
            Some((at, item))
        })
    }

    /// Every clip with the frame it starts on.
    pub fn clips(&self) -> impl Iterator<Item = (i64, &Clip)> {
        self.placed().filter_map(|(start, item)| match item {
            Item::Clip(clip) => Some((start, clip)),
            Item::Gap(_) => None,
        })
    }

    pub fn duration(&self) -> i64 {
        self.items.iter().map(Item::duration).sum()
    }

    /// The frames where one item ends and the next begins, and both ends of the track.
    pub fn borders(&self) -> impl Iterator<Item = i64> {
        self.placed()
            .map(|(start, _)| start)
            .chain(std::iter::once(self.duration()))
    }

    /// The start nearest to `wanted` at which something `duration` frames long covers no clip:
    /// `wanted` itself when that is free, otherwise right before or right after a clip.
    pub fn free_start(&self, wanted: i64, duration: i64) -> i64 {
        let wanted = wanted.max(0);
        let fits = |start: i64| {
            start >= 0
                && self
                    .clips()
                    .all(|(at, clip)| start + duration <= at || start >= at + clip.duration)
        };
        if fits(wanted) {
            return wanted;
        }
        self.clips()
            .flat_map(|(at, clip)| [at - duration, at + clip.duration])
            .filter(|start| fits(*start))
            .min_by_key(|start| (start - wanted).abs())
            .unwrap_or_else(|| self.duration())
    }

    /// The clip playing at `frame`, with how far into it that is.
    /// Whether the clip at `index` of its items is followed straight on by one that comes in by
    /// a transition.
    fn is_met(&self, index: usize) -> bool {
        matches!(self.items.get(index + 1), Some(Item::Clip(next)) if next.enabled && next.transition_in.is_some())
    }

    /// Every clip with the frame it starts on, and its ways in and out as they are seen: where
    /// both do not fit they share its length, and a way out gives way to the way in of a clip
    /// right after it.
    pub fn ways(&self) -> impl Iterator<Item = (i64, &Clip, Option<Transition>, Option<Transition>)> {
        self.placed().enumerate().filter_map(|(index, (start, item))| match item {
            Item::Clip(clip) => {
                let (way_in, way_out) = clip.ways(self.is_met(index));
                Some((start, clip, way_in, way_out))
            }
            Item::Gap(_) => None,
        })
    }

    /// The pictures of this track at `frame`, bottom first: the clip there, and while it comes
    /// in by a transition, the clip before it carrying on beneath it; each with how far into
    /// it the frame is and how much of it is seen.
    pub(crate) fn pictures_at(&self, frame: i64) -> Vec<(&Clip, i64, Phase)> {
        let mut before: Option<(i64, &Clip)> = None;
        for (index, (start, item)) in self.placed().enumerate() {
            if start > frame {
                break;
            }
            let clip = match item {
                Item::Clip(clip) => clip,
                Item::Gap(_) => {
                    before = None;
                    continue;
                }
            };
            if !(start..start + clip.duration).contains(&frame) {
                before = Some((start, clip));
                continue;
            }
            if !clip.enabled {
                return Vec::new();
            }
            let offset = frame - start;
            let (way_in, way_out) = clip.ways(self.is_met(index));
            // How many frames are left after this one.
            let left = clip.duration - 1 - offset;
            if let Some(way) = way_out.filter(|way| left < way.duration) {
                // As it would come in, backwards: this far from the end as from the start.
                return vec![(clip, offset, way.recipe.phases(progress(&way, left)).1)];
            }
            let Some(transition) = way_in.filter(|way| offset < way.duration) else {
                return vec![(clip, offset, Phase::FULL)];
            };
            let (going, coming) = transition.recipe.phases(progress(&transition, offset));
            let mut pictures = Vec::new();
            if let Some((before_start, before)) = before
                .filter(|(before_start, before)| before_start + before.duration == start)
                .filter(|(_, before)| before.enabled)
            {
                pictures.push((before, frame - before_start, going));
            }
            pictures.push((clip, offset, coming));
            return pictures;
        }
        Vec::new()
    }

    pub fn clip_at(&self, frame: i64) -> Option<(&Clip, i64)> {
        self.clips()
            .find(|(start, clip)| (*start..*start + clip.duration).contains(&frame))
            .map(|(start, clip)| (clip, frame - start))
    }

    /// Index and starting frame of the item with this clip.
    pub(crate) fn locate(&self, id: ClipId) -> Option<(usize, i64)> {
        self.placed()
            .enumerate()
            .find(|(_, (_, item))| matches!(item, Item::Clip(clip) if clip.id == id))
            .map(|(index, (start, _))| (index, start))
    }

    /// Makes `frame` the border between two items and returns the index of the item that
    /// starts there. Past the end, a gap is added to reach it.
    pub(crate) fn cut_at(&mut self, frame: i64, next_id: &mut u64) -> usize {
        let mut start = 0;
        for index in 0..self.items.len() {
            if start == frame {
                return index;
            }
            let end = start + self.items[index].duration();
            if frame < end {
                let rest = self.items[index].split_off(frame - start, next_id);
                self.items.insert(index + 1, rest);
                return index + 1;
            }
            start = end;
        }
        if frame > start {
            self.items.push(Item::Gap(frame - start));
        }
        self.items.len()
    }

    /// Restores what the type promises about gaps after items were moved around.
    pub(crate) fn tidy(&mut self) {
        let mut tidy: Vec<Item> = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            if item.duration() <= 0 {
                continue;
            }
            if let (Some(Item::Gap(before)), Item::Gap(more)) = (tidy.last_mut(), &item) {
                *before += more;
            } else {
                tidy.push(item);
            }
        }
        while matches!(tidy.last(), Some(Item::Gap(_))) {
            tidy.pop();
        }
        self.items = tidy;
    }
}

/// A stack of tracks, the first at the bottom: where video overlaps, later tracks cover
/// earlier ones.
#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    pub name: String,
    pub metadata: Map<String, Value>,
    pub(crate) rate: Rate,
    /// Whether that was chosen; else it is the first clip's.
    pub(crate) rate_chosen: bool,
    /// Timecode of the first frame, in frames.
    pub(crate) start: i64,
    /// Shared, so keeping an earlier state of the timeline for undo copies only the tracks an
    /// edit touched.
    pub(crate) tracks: Vec<Arc<Track>>,
    /// Kept parts of the stack object that holds the tracks in the file.
    pub(crate) stack: Extras,
    /// The id given out last.
    pub(crate) next_id: u64,
    /// The way the shadows that follow the project's light fall, in degrees clockwise from
    /// straight right on screen.
    pub(crate) light: f32,
    /// The film's width and height, when chosen; None takes the first clip's.
    pub(crate) canvas: Option<(u32, u32)>,
    /// What has been imported, in that order; clips can play media that is not among it.
    pub(crate) assets: Vec<Asset>,
    /// The media panel's folders by their paths, those in others too, with every folder on the
    /// way to one. They sort only the panel, not the files on disk.
    pub(crate) folders: Vec<String>,
    /// Read from a file a newer cannotcut wrote, which is not to be saved over.
    pub(crate) newer: bool,
}

/// The smallest and largest a side of the canvas can be.
pub const CANVAS_SIDES: std::ops::RangeInclusive<u32> = 16..=8192;

impl Timeline {
    /// An empty timeline with one video track, as a new project starts out.
    pub fn new(name: impl Into<String>, rate: Rate) -> Self {
        Self {
            name: name.into(),
            metadata: Map::new(),
            rate,
            rate_chosen: false,
            start: 0,
            tracks: vec![Arc::new(Track {
                magnetic: true,
                ..Track::new(TrackKind::Video, "Main")
            })],
            stack: Extras::default(),
            next_id: 0,
            light: LIGHT,
            canvas: None,
            assets: Vec::new(),
            folders: Vec::new(),
            newer: false,
        }
    }

    /// The film's width and height, when chosen for the project: clips of any shape are fitted
    /// inside it, and placed from there by their transforms. None takes them from the first clip.
    pub fn canvas(&self) -> Option<(u32, u32)> {
        self.canvas
    }

    /// The media imported into the project, whether or not it is on the timeline.
    pub fn assets(&self) -> &[Asset] {
        &self.assets
    }

    /// The folders the media is sorted into in the media panel, by their paths (`Music/Intro`).
    pub fn folders(&self) -> &[String] {
        &self.folders
    }

    /// Makes sure of a folder and those it is in.
    pub(crate) fn add_folder(&mut self, path: &str) {
        if path.is_empty() || self.folders.iter().any(|folder| folder == path) {
            return;
        }
        self.add_folder(parent_folder(path));
        self.folders.push(path.to_string());
    }

    /// The way the shadows that follow the project's light fall (see [`crate::Aim::Light`]).
    pub fn light(&self) -> f32 {
        self.light
    }

    pub fn rate(&self) -> Rate {
        self.rate
    }

    /// Whether the two hold the same project, as its file would have it. Quick when one is a
    /// copy of the other: tracks still shared are not looked into. The ids left to give out do
    /// not count.
    pub fn same_as(&self, other: &Timeline) -> bool {
        self.name == other.name
            && self.metadata == other.metadata
            && self.rate == other.rate
            && self.rate_chosen == other.rate_chosen
            && self.start == other.start
            && self.stack == other.stack
            && self.light == other.light
            && self.canvas == other.canvas
            && self.assets == other.assets
            && self.folders == other.folders
            && self.tracks.len() == other.tracks.len()
            && self
                .tracks
                .iter()
                .zip(&other.tracks)
                .all(|(own, theirs)| Arc::ptr_eq(own, theirs) || own == theirs)
    }

    pub fn tracks(&self) -> impl DoubleEndedIterator<Item = &Track> + ExactSizeIterator {
        self.tracks.iter().map(Arc::as_ref)
    }

    pub fn track(&self, index: usize) -> Option<&Track> {
        self.tracks.get(index).map(Arc::as_ref)
    }

    /// Length of the longest track.
    pub fn duration(&self) -> i64 {
        self.tracks().map(Track::duration).max().unwrap_or(0)
    }

    /// The track a clip is on, the clip, and the frame it starts on.
    pub fn clip(&self, id: ClipId) -> Option<(usize, &Clip, i64)> {
        self.tracks().enumerate().find_map(|(index, track)| {
            track
                .clips()
                .find(|(_, clip)| clip.id == id)
                .map(|(start, clip)| (index, clip, start))
        })
    }

    /// The picture at `frame`: the clip on the topmost enabled video track that has one there,
    /// with how far into the clip that is.
    pub fn picture_at(&self, frame: i64) -> Option<(&Clip, i64)> {
        self.tracks()
            .rev()
            .filter(|track| track.is_seen() && track.kind == TrackKind::Video)
            .find_map(|track| track.clip_at(frame).filter(|(clip, _)| clip.enabled))
    }
}

impl Timeline {
    /// The clips seen at `frame`, bottom track first, with how far into each the frame is and
    /// how much of each is seen.
    pub(crate) fn pictures_at(&self, frame: i64) -> Vec<(&Clip, i64, Phase)> {
        self.tracks()
            .filter(|track| track.is_seen() && track.kind == TrackKind::Video)
            .flat_map(|track| track.pictures_at(frame))
            .collect()
    }

    /// The first frame after `frame` on which the pictures come from other clips than they do
    /// on `frame`: the next cut as the viewer sees it. None when they stay as they are to the
    /// end.
    pub fn next_picture_change(&self, frame: i64) -> Option<i64> {
        let shown = |frame: i64| -> Vec<Vec<ClipId>> {
            self.shots_at(frame).into_iter().map(|shot| shot.key).collect()
        };
        let now = shown(frame);
        // The picture can only change where a clip begins or ends, here or in a nested project.
        let mut edges = self.picture_edges();
        edges.retain(|edge| *edge > frame);
        edges.sort_unstable();
        edges.dedup();
        edges.into_iter().find(|edge| shown(*edge) != now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_from_files_come_out_exact() {
        assert_eq!(Rate::from_f64(24.0), Some(Rate::new(24, 1)));
        assert_eq!(Rate::from_f64(29.97002997002997), Some(Rate::new(30000, 1001)));
        assert_eq!(Rate::from_f64(29.97), Some(Rate::new(30000, 1001)));
        assert_eq!(Rate::from_f64(23.976), Some(Rate::new(24000, 1001)));
        assert_eq!(Rate::from_f64(23.98), Some(Rate::new(24000, 1001)));
        assert_eq!(Rate::from_f64(59.94), Some(Rate::new(60000, 1001)));
        assert_eq!(Rate::from_f64(12.5), Some(Rate::new(25, 2)));
        assert_eq!(Rate::from_f64(0.0), None);
        assert_eq!(Rate::from_f64(f64::NAN), None);
    }

    #[test]
    fn frames_convert_between_rates() {
        let (thirty, sixty) = (Rate::new(30, 1), Rate::new(60, 1));
        assert_eq!(thirty.rescale(10, sixty), 20);
        assert_eq!(sixty.rescale(21, thirty), 10);
        assert_eq!(sixty.rescale_nearest(21, thirty), 11);
        assert_eq!(Rate::new(30000, 1001).rescale(30000, Rate::new(1, 1)), 1001);
        assert_eq!(Rate::new(24, 1).rescale(-1, Rate::new(48, 1)), -2);
    }

    #[test]
    fn media_paths_survive_as_urls() {
        for path in [
            r"C:\clips\my clip #1.mp4",
            "/home/adam/clips/é.mkv",
            "//server/share/a.mov",
            "media/a.mp4",
        ] {
            let media = Media::from_path(Path::new(path), Rate::new(30, 1), 10);
            assert_eq!(
                media.path(),
                Some(PathBuf::from(path.replace('\\', "/"))),
                "{:?}",
                media.target
            );
        }
        let media = Media::from_path(Path::new(r"C:\a b.mp4"), Rate::new(30, 1), 10);
        assert_eq!(media.target.as_deref(), Some("file:///C:/a%20b.mp4"));
    }
}
