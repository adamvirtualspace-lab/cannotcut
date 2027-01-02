//! The timeline cannotcut edits, and its file format.
//!
//! A [`Timeline`] is a stack of tracks; a track is a row of clips and gaps, measured in whole
//! frames at the timeline's rate. It only changes through [`Edit`]s, and a [`History`] of them
//! gives undo and redo. Projects are stored as OpenTimelineIO (`.otio`) files, and a project
//! can be a clip in another.
//!
//! Nothing here touches media files or the screen; project files are read and written here.

mod along;
mod animate;
mod edit;
mod grade;
mod highlight;
mod model;
mod nest;
mod otio;
mod rest;
mod retime;
mod steady;
mod style;
pub mod subtitles;
mod looks;
mod ripple;
pub use ripple::Fit;
pub use retime::FRAME_RATES;
mod markers;
pub use looks::{Part, paste_look};
pub use markers::Marker;
mod title;
mod transform;
mod transition;

use std::fmt;

pub use animate::{
    Animator, Curve, Field, Order, Pose, PoseLayer, Slot, TEXT_PROPERTIES, TextAnimation,
    TextProperty, Unit, UnitLook, is_joined, pose, text_presets, units_of,
};
pub use edit::{Edge, Edit, EditError, History, Lifted, NewClip, Placement, most_crossed};
pub use grade::{
    BAND_NAMES, Curve as ToneCurve, GRADE_PROPERTIES, Grade, GradeProperty, LOOKS, MOST_POINTS, RGB_UNIFORMS, Section,
    Setting, Wheel, hue_color,
};
pub use model::{
    Asset, CANVAS_SIDES, Clip, ClipId, Dips, Extras, FrameRange, Item, MOST_VOLUME, Media, Soften, PITCHES, Rate, SPEEDS, Timeline, Track,
    PHOTO_EXTENSIONS, PHOTO_SECONDS, TrackKind, VolumeProperty, FOLDER_SEPARATOR, Vocals, is_in_folder, parent_folder,
};
pub use along::LeftBehind;
pub use highlight::Highlight;
pub use otio::FORMAT;
pub use steady::{BENDS, BENT, Bend, Move, Parts, Read, Shake, Smoothing, Steady};
pub use nest::{Nested, Projects, Shot, Sound, Swell, frame_to_sample};
pub use transform::{Affine, Framing, Key, Keyed, Keyframes, Property, Transform, transform_at};
pub use style::{
    Aim, Backdrop, Drawn, Line, MOST_DISTANCE, MOST_RADIUS, MOST_ROOM, MOST_WIDTH, Shadow, Style, StyleProperty,
    shadow_offset,
};
pub use title::{Hide, HideWay, Plate, Title, TitleFont};
pub use transition::{
    Dip, Ease, GROUPS, MOST_BLUR, Mask, Motion, Phase, Preset, Recipe, Reveal, Shape, Side,
    Transition, Wash, presets,
};

/// A timeline file could not be read or written.
#[derive(Debug)]
pub struct Error(String);

impl Error {
    fn new(context: &str, cause: impl fmt::Display) -> Self {
        Self(format!("{context}: {cause}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}
