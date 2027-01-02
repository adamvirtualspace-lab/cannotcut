//! The timeline as the user sees and edits it: a ruler, a lane per track with its clips, and the
//! playhead. Dragging in the ruler or on empty space moves the playhead; clips are picked up and
//! moved by their body and trimmed by their edges; Ctrl- or Shift-clicking adds a clip to the
//! selection or takes it out; the wheel scrolls, and zooms with Ctrl. A clip's sound is drawn
//! along its bottom, as loud as it will play.

use crate::film_tools::Band;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cannotcut_media::Waveform;
use cannotcut_timeline::{
    Marker, Asset, Clip, ClipId, Edge, Edit, Lifted, NewClip, Placement, Plate, Rate, Title, Recipe, Transition, most_crossed, Timeline, Track, TrackKind,
};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer, text};
use iced::advanced::{Renderer as _, text::Renderer as _};
use iced::keyboard::{self, key};
use iced::theme::palette::Pair;
use iced::{
    Border, Color, Element, Event, Length, Pixels, Point, Rectangle, Size, Theme, alignment,
    border, mouse, touch, window,
};

/// The track a new project's clips go on, magnetic to begin with.
#[cfg(test)]
const MAIN_TRACK: usize = 0;
/// The panel's least height, room for three tracks. It grows with the window to show more
/// tracks, but never with what it shows: the viewer above it must not be squeezed by that.
pub const PANEL_HEIGHT: f32 = 176.0;
pub const RULER_HEIGHT: f32 = 24.0;
pub const LANE_HEIGHT: f32 = 40.0;
/// The mark of a keyframe on a clip.
const KEYFRAME_MARK: f32 = 7.0;
/// The band over a clip's start where it comes in by a transition, and over its end where it goes
/// out by one.
const TRANSITION_BAND: f32 = 6.0;
/// How far a clip has to be pushed against the one it touches before they start to crossfade.
const CROSS_RESISTANCE: f32 = 26.0;
/// A drag this near an edge of the panel, or past it, pans the timeline that way.
const PAN_ZONE: f32 = 24.0;
/// How fast it pans with the pointer on the edge itself, in pixels a second; as many times
/// faster as it is further out, and up to three times as it is kept there.
const PAN_SPEED: f32 = 500.0;
const MOST_PAN_SPEED: f32 = 4000.0;
/// How near a cut a transition can be dropped to go on it, when not on the clip coming in.
const CUT_REACH: f32 = 14.0;
/// How long a shape lasts when it is put in, in seconds.
pub const SHAPE_SECONDS: f64 = 3.0;
/// How long a transition dropped on a cut lasts, in seconds.
const DROPPED_TRANSITION: f64 = 0.5;
pub const LANE_GAP: f32 = 4.0;
/// Under the lowest lane, room for the button that adds a track there.
pub const NEW_TRACK_HEIGHT: f32 = 24.0;
/// A clip that goes further than this from where it is held, for want of room, has a ghost
/// drawn there.
const GHOST_DISTANCE: f32 = 30.0;
/// The part of a lane, from its bottom, that a clip's waveform takes up.
const WAVEFORM_HEIGHT: f32 = 16.0;
/// How far below full scale, in decibels, the quietest sound drawn is.
const WAVEFORM_RANGE_DB: f32 = 48.0;
/// Pixels from one bar of a waveform to the next.
const WAVEFORM_STEP: f32 = 2.0;
/// The colour of a clip that plays another project's file: unlike the theme's grey, it does not
/// look switched off, and unlike its blue and green, it is no video or sound track's colour.
const NESTED_CLIP: Color = Color::from_rgb8(0x17, 0x80, 0x7f);
/// The colour of a text clip.
const TEXT_CLIP: Color = Color::from_rgb8(0xe8, 0xa8, 0x3a);
/// Shapes.
const SHAPE_CLIP: Color = Color::from_rgb8(0xc9, 0x7b, 0xd6);
/// The colour of a compound clip kept inside the project, told apart from a linked one.
const INSIDE_CLIP: Color = Color::from_rgb8(0x7a, 0x52, 0xb3);
/// Two presses on the same clip this close together are a double-click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// Each of the two frames of the badge on a clip that plays another project.
const LINK_BADGE: Size = Size::new(9.0, 6.0);
const NEST_BADGE: Size = Size::new(9.0, 7.0);
/// How far the badge's second frame sits from the first, right and down.
const NEST_BADGE_SHIFT: f32 = 3.0;
/// Room left of frame zero and right of the last frame when everything is shown.
const MARGIN: f32 = 12.0;
/// How much of an empty timeline is shown.
const EMPTY_SECONDS: f32 = 10.0;
/// Zooming in stops when a frame is this wide.
const MAX_SCALE: f32 = 40.0;
/// One notch of the wheel zooms by this factor.
const ZOOM_STEP: f32 = 1.25;
/// Pixels scrolled per line of the wheel.
const WHEEL_LINE: f32 = 60.0;
/// From one lane's top to the next.
const LANE_STEP: f32 = LANE_HEIGHT + LANE_GAP;

/// How far down `tracks` lanes can be scrolled in a panel `height` tall, in logical pixels:
/// enough to bring in the bottom lane and the button under it, no more.
pub fn most_scrolled(tracks: usize, height: f32) -> f32 {
    (RULER_HEIGHT + LANE_GAP + tracks as f32 * LANE_STEP + NEW_TRACK_HEIGHT - height).max(0.0)
}

/// How far down a turn of the wheel scrolls the lanes, in logical pixels: a lane for each
/// notch, and as far as the fingers went for a touchpad.
pub fn wheel_down(delta: mouse::ScrollDelta) -> f32 {
    // A wheel turned with Shift may come as across rather than up and down.
    let pick = |x: f32, y: f32| if y.abs() >= x.abs() { y } else { x };
    match delta {
        mouse::ScrollDelta::Lines { x, y } => -pick(x, y) * LANE_STEP,
        mouse::ScrollDelta::Pixels { x, y } => -pick(x, y),
    }
}

/// Labelled ticks on the ruler are at least this far apart.
const MIN_LABEL_GAP: f32 = 90.0;
/// Clips narrower than this get no name.
const MIN_LABELLED_WIDTH: f32 = 28.0;
const LABEL_SIZE: f32 = 12.0;
/// A ghost says why it is one when this much of it shows.
const GHOST_WORDS_WIDTH: f32 = 86.0;
const PLAYHEAD_WIDTH: f32 = 2.0;
const PLAYHEAD_HANDLE: f32 = 10.0;
/// The strip at each end of a clip that trims it instead of moving it.
const EDGE_GRIP: f32 = 7.0;
/// A press on a clip becomes a drag once the pointer has moved this far.
const DRAG_THRESHOLD: f32 = 4.0;
/// An edge being dragged jumps to a nearby edge or the playhead within this distance.
const SNAP_DISTANCE: f32 = 8.0;

/// Which part of the timeline the panel shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Logical pixels per frame.
    pub scale: f32,
    /// The frame at the panel's left edge. Below zero, there is room before the first frame.
    pub start: f32,
}

impl View {
    /// All of a timeline `duration` frames long, in a panel `width` wide.
    fn fit(duration: i64, rate: Rate, width: f32) -> Self {
        let frames = (duration as f32).max(rate.as_f64() as f32 * EMPTY_SECONDS);
        let scale = (width - 2.0 * MARGIN).max(1.0) / frames;
        Self {
            scale,
            start: -MARGIN / scale,
        }
    }

    /// Distance of a frame from the panel's left edge.
    fn x(self, frame: f32) -> f32 {
        (frame - self.start) * self.scale
    }

    fn frame(self, x: f32) -> f32 {
        self.start + x / self.scale
    }

    /// Zooms by `factor` while the frame under `x` stays where it is.
    fn zoomed(self, factor: f32, x: f32) -> Self {
        let scale = (self.scale * factor).min(MAX_SCALE);
        Self {
            scale,
            start: self.frame(x) - x / scale,
        }
    }

    /// Keeps the timeline from being scrolled out of sight: its start stays at the left margin
    /// or beyond, its end in the right half or beyond.
    fn clamped(self, duration: i64, width: f32) -> Self {
        let earliest = -MARGIN / self.scale;
        let latest = (duration as f32 - width / 2.0 / self.scale).max(earliest);
        Self {
            scale: self.scale,
            start: self.start.clamp(earliest, latest),
        }
    }
}

/// How far a view is zoomed in, for a slider: 0 with all in sight, 1 as far as it goes, each
/// step on the way zooming by the same factor. None of `view` is all in sight.
pub fn zoom_level(view: Option<View>, timeline: &Timeline, width: f32) -> f32 {
    let fit = View::fit(timeline.duration(), timeline.rate(), width).scale;
    let most = (MAX_SCALE / fit).max(1.001);
    view.map_or(0.0, |view| ((view.scale / fit).ln() / most.ln()).clamp(0.0, 1.0))
}

/// The view zoomed to `level` (see [`zoom_level`]): about the playhead while it is in sight,
/// else about the middle.
pub fn at_zoom_level(
    level: f32,
    view: Option<View>,
    timeline: &Timeline,
    playhead: i64,
    width: f32,
) -> Option<View> {
    let fit = View::fit(timeline.duration(), timeline.rate(), width);
    let most = (MAX_SCALE / fit.scale).max(1.001);
    if level <= 0.001 {
        return None;
    }
    let from = view.unwrap_or(fit);
    let playhead = from.x(playhead as f32);
    let about = if (0.0..=width).contains(&playhead) { playhead } else { width / 2.0 };
    let factor = fit.scale * most.powf(level.min(1.0)) / from.scale;
    Some(from.zoomed(factor, about).clamped(timeline.duration(), width))
}

/// Half the width of a marker's flag, in logical pixels.
const MARKER_FLAG: f32 = 5.0;
const MARKER_COLOR: Color = Color::from_rgb8(255, 170, 40);

/// How near its middle, in logical pixels, the dot of a fade is got hold of.
const FADE_DOT: f32 = 7.0;

/// What the user did in the panel.
#[derive(Clone, Debug)]
pub enum Action {
    /// Moved the playhead to this frame.
    Scrub(i64),
    /// Zoomed or scrolled; None shows everything.
    View(Option<View>),
    /// Turned the wheel to go up or down through the tracks, which can be scrolled this far.
    Lanes(mouse::ScrollDelta, f32),
    /// Chose these clips; none clears the selection.
    Select(Vec<ClipId>),
    /// Is dragging towards this edit: show it without making it.
    Preview(Edit),
    /// Let go: make the edit.
    Commit(Edit),
    /// The drag came back to where nothing changes, or was given up.
    Cancel,
    /// Media is dragged over the tracks towards this edit; none while it is over no track.
    Bring(Option<Edit>),
    /// The media dragged was let go: make this edit, if it was over the tracks.
    Drop(Option<Edit>),
    /// Double-clicked a clip that plays another project: open that project to edit it.
    Open(ClipId),
    /// Right-clicked the ruler at this frame, or a marker at it.
    Ruler(i64),
    /// Double-clicked the marker at this frame.
    NameMarker(i64),
    /// Marked this range on the ruler, or none.
    Range(Option<(i64, i64)>),
    /// Pressed this one of the bands on the ruler.
    Band(usize),
    /// Right-clicked this clip, or where none is.
    Menu(Option<ClipId>),
}

/// The waveforms of the media files that have been read, by the files' names in the project.
pub type Waveforms = HashMap<String, Arc<Waveform>>;

/// What is dragged from the panel of things to add.
#[derive(Clone, Debug)]
pub enum Carried {
    Media(Asset),
    /// A transition, by its name.
    Transition(Recipe, String),
    /// A shape, by its name.
    Shape(Plate, String),
}

/// Something being dragged from there.
#[derive(Clone, Copy)]
pub struct Bringing<'a> {
    pub what: &'a Carried,
    /// Where the pointer is, in this window.
    pub at: Point,
    /// The button was let go there.
    pub dropped: bool,
}

pub struct TimelinePanel<'a, Message> {
    /// The timeline as it is. Drags are worked out against it.
    timeline: &'a Timeline,
    /// What is drawn: the timeline with the edit being dragged already made.
    shown: &'a Timeline,
    playhead: i64,
    view: Option<View>,
    selected: &'a [ClipId],
    /// A press on a clip adds it to the selection or takes it out, as Ctrl-click does.
    selecting: bool,
    /// In logical pixels; tracks below it are cut off.
    height: f32,
    /// How far down the lanes are scrolled, in logical pixels.
    scrolled: f32,
    waveforms: &'a Waveforms,
    bands: Vec<Band>,
    markers: Vec<Marker>,
    bringing: Option<Bringing<'a>>,
    on_action: Box<dyn Fn(Action) -> Message + 'a>,
}

/// A panel for `timeline`, drawn as `shown` (the same, or with a previewed edit made), with the
/// playhead on frame `playhead`. With `view` None the whole timeline is in sight.
pub fn timeline_panel<'a, Message>(
    timeline: &'a Timeline,
    shown: &'a Timeline,
    playhead: i64,
    view: Option<View>,
    selected: &'a [ClipId],
    waveforms: &'a Waveforms,
    on_action: impl Fn(Action) -> Message + 'a,
) -> TimelinePanel<'a, Message> {
    TimelinePanel {
        timeline,
        shown,
        playhead,
        view,
        selected,
        selecting: false,
        height: PANEL_HEIGHT,
        scrolled: 0.0,
        waveforms,
        bands: Vec::new(),
        markers: shown.markers(),
        bringing: None,
        on_action: Box::new(on_action),
    }
}

impl<'a, Message> TimelinePanel<'a, Message> {
    /// Presses on clips pick several, for touch, where there is no Ctrl to hold.
    pub fn selecting(mut self, selecting: bool) -> Self {
        self.selecting = selecting;
        self
    }

    /// With these stretches marked on the ruler.
    pub fn bands(mut self, bands: Vec<Band>) -> Self {
        self.bands = bands;
        self
    }

    /// With media being dragged, over the panel or elsewhere.
    pub fn bringing(mut self, bringing: Option<Bringing<'a>>) -> Self {
        self.bringing = bringing;
        self
    }

    /// Taller than [`PANEL_HEIGHT`] shows more tracks.
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// With the lanes scrolled this far down, in logical pixels (as far as there is to scroll).
    pub fn scrolled(mut self, down: f32) -> Self {
        self.scrolled = down;
        self
    }
}

#[derive(Default)]
struct State {
    gesture: Gesture,
    /// The edit media dragged over the panel stands for, as last told.
    brought: Option<Edit>,
    /// The edit the drag stands at; made when the pointer lets go.
    pending: Option<Edit>,
    /// The frame the dragged edge has jumped to, shown as a line.
    snapped: Option<i64>,
    /// What is dragged, where it is held but there is no room for it.
    ghosts: Vec<Ghost>,
    modifiers: keyboard::Modifiers,
    /// Where the playhead was when the panel last made sure it is in sight.
    followed: Option<i64>,
    /// The clip last pressed on, and when: a second press soon after is a double-click.
    last_press: Option<(ClipId, Instant)>,
    /// The same for a marker.
    last_marker: Option<(i64, Instant)>,
    /// While a rectangle is drawn to select clips: what was selected before it, which it
    /// adds to (nothing unless adding).
    marquee_base: Vec<ClipId>,
    /// Where what is held was pressed, and where the pointer is now.
    held: Option<(Point, Point)>,
    /// The pointer moved with many clips held, which is not worked out yet: that waits for the
    /// next frame drawn, so that moves coming faster than that do not queue up.
    behind: bool,
    /// While the drag pans: since when, and when it last did.
    panning: Option<(Instant, Instant)>,
}

/// A clip drawn where it is held while it cannot go there.
#[derive(Clone, Debug, PartialEq)]
struct Ghost {
    track: usize,
    start: i64,
    duration: i64,
    color: Color,
}

/// What a press that is still held down is doing.
#[derive(Clone, Copy, Default, PartialEq)]
enum Gesture {
    #[default]
    None,
    Scrub,
    /// On a clip's body. It is a click until the pointer has moved far enough, then a move.
    Clip {
        id: ClipId,
        press: Point,
        /// Frames from the clip's start to where it was grabbed.
        grab: f32,
        moving: bool,
    },
    Trim {
        id: ClipId,
        edge: Edge,
        /// The frame it was pressed at.
        pressed: f32,
    },
    /// On a marker's flag. It is a click until the pointer has moved far enough.
    Marker { from: i64, press: f32, moving: bool },
    /// Along the ruler with Shift held: the range marked, from this frame.
    Range { from: i64 },
    /// On the dot of a clip's fade.
    Fade { id: ClipId, edge: Edge },
    /// On empty track: a rectangle from where it was pressed, as a frame and how far down the
    /// lanes, to where the pointer is now, selecting the clips it touches.
    Marquee { frame: f32, down: f32, to: Point },
}

/// What is under a point of the panel.
#[derive(Clone, Copy, PartialEq)]
enum Hit {
    /// The ruler: the one place that moves the playhead.
    Ruler,
    /// The flag of the marker at this frame.
    Marker(i64),
    /// One of the bands on the ruler that can be pressed.
    Band(usize),
    /// Track where no clip is, or below the tracks.
    Empty,
    Body { id: ClipId, start: i64 },
    Grip { id: ClipId, edge: Edge },
    /// The dot a clip's fade at an edge is drawn by.
    Fade { id: ClipId, edge: Edge },
}

impl<Message> TimelinePanel<'_, Message> {
    fn fit(&self, width: f32) -> View {
        View::fit(self.timeline.duration(), self.timeline.rate(), width)
    }

    fn view(&self, width: f32) -> View {
        self.view.unwrap_or_else(|| self.fit(width))
    }

    fn last_frame(&self) -> i64 {
        (self.timeline.duration() - 1).max(0)
    }

    fn publish(&self, action: Action, shell: &mut Shell<'_, Message>) {
        shell.publish((self.on_action)(action));
    }

    /// How far the lanes can be scrolled.
    fn most_scrolled(&self) -> f32 {
        most_scrolled(self.timeline.tracks().len(), self.height)
    }

    /// Height of the top of lane `lane` (0 the top of the stack), as scrolled.
    fn lane_top(&self, lane: usize) -> f32 {
        RULER_HEIGHT + LANE_GAP + lane as f32 * LANE_STEP - self.scrolled.min(self.most_scrolled())
    }

    /// The lane at height `y`, as scrolled; below zero above the top lane.
    fn lane_at(&self, y: f32) -> f32 {
        ((y - self.lane_top(0) + LANE_GAP / 2.0) / LANE_STEP).floor()
    }

    /// The track drawn in the lane at height `y`; the top of the stack is the top lane.
    fn track_at(&self, y: f32) -> Option<usize> {
        let lane = self.lane_at(y);
        let tracks = self.timeline.tracks().len();
        (y >= RULER_HEIGHT && lane >= 0.0 && (lane as usize) < tracks)
            .then(|| tracks - 1 - lane as usize)
    }

    /// Whether the track's clips keep together (see `Track::magnetic`).
    fn magnetic(&self, track: usize) -> bool {
        self.timeline.track(track).is_some_and(|track| track.magnetic)
    }

    fn hit(&self, view: View, point: Point) -> Hit {
        if point.y < RULER_HEIGHT {
            let near = |marker: &&Marker| (view.x(marker.frame as f32) - point.x).abs() <= MARKER_FLAG;
            if let Some(marker) = self.markers.iter().rev().find(near).filter(|_| point.y > RULER_HEIGHT - 2.0 * MARKER_FLAG) {
                return Hit::Marker(marker.frame);
            }
            let under = self.bands.iter().position(|band| {
                band.goes.is_some() && (view.x(band.from as f32)..view.x(band.to as f32)).contains(&point.x)
            });
            return under.map_or(Hit::Ruler, Hit::Band);
        }
        let Some(track) = self.track_at(point.y) else {
            return Hit::Empty;
        };
        let clips = self.timeline.track(track).into_iter().flat_map(|track| track.clips());
        for (start, clip) in clips {
            let (left, right) = (view.x(start as f32), view.x((start + clip.duration) as f32));
            if (left..right).contains(&point.x) {
                if let Some(dots) = self.fade_dots(view, clip, start) {
                    let near = |dot: f32| (dot - point.x).abs() <= FADE_DOT;
                    if point.y - self.lane_top(self.timeline.tracks().len() - 1 - track) <= 2.0 * FADE_DOT {
                        for (dot, edge) in dots.into_iter().zip([Edge::Start, Edge::End]) {
                            if near(dot) {
                                return Hit::Fade { id: clip.id, edge };
                            }
                        }
                    }
                }
                // Short clips keep a body to move them by.
                let grip = EDGE_GRIP.min((right - left) / 3.0);
                return if point.x < left + grip {
                    Hit::Grip {
                        id: clip.id,
                        edge: Edge::Start,
                    }
                } else if point.x >= right - grip {
                    Hit::Grip {
                        id: clip.id,
                        edge: Edge::End,
                    }
                } else {
                    Hit::Body { id: clip.id, start }
                };
            }
        }
        Hit::Empty
    }

    /// Where across the panel the dots of a clip's fades are: for the clip selected alone, when
    /// it has sound and room for them.
    fn fade_dots(&self, view: View, clip: &Clip, start: i64) -> Option<[f32; 2]> {
        let heard = clip.media.project.is_some()
            || clip.media.target.as_ref().is_some_and(|target| self.waveforms.contains_key(target));
        let (left, right) = (view.x(start as f32), view.x((start + clip.duration) as f32));
        if self.selected != [clip.id] || !heard || right - left < 6.0 * FADE_DOT {
            return None;
        }
        let (fade_in, fade_out) = clip.fades();
        // Clear of the edges, which trim.
        let first = view.x((start + fade_in) as f32).max(left + FADE_DOT);
        let last = view.x((start + clip.duration - fade_out) as f32).min(right - 1.0 - FADE_DOT);
        // Where they meet, both can still be got at.
        Some(if last - first < 2.0 * FADE_DOT {
            let middle = ((first + last) / 2.0).clamp(left + 2.0 * FADE_DOT, right - 1.0 - 2.0 * FADE_DOT);
            [middle - FADE_DOT, middle + FADE_DOT]
        } else {
            [first, last]
        })
    }

    /// The clips a rectangle with corners `a` and `b` touches.
    fn clips_in(&self, view: View, a: Point, b: Point) -> Vec<ClipId> {
        let (left, right) = (a.x.min(b.x), a.x.max(b.x));
        let (top, bottom) = (a.y.min(b.y), a.y.max(b.y));
        let tracks = self.timeline.tracks().len();
        let mut inside = Vec::new();
        for (index, track) in self.timeline.tracks().enumerate() {
            // The top of the stack is the top lane.
            let lane_top = self.lane_top(tracks - 1 - index);
            if lane_top > bottom || lane_top + LANE_HEIGHT < top {
                continue;
            }
            for (start, clip) in track.clips() {
                let (x0, x1) = (view.x(start as f32), view.x((start + clip.duration) as f32));
                if x0 <= right && x1 >= left {
                    inside.push(clip.id);
                }
            }
        }
        inside
    }

    /// Moves the playhead to the frame `x` pixels from the panel's left edge.
    fn scrub(&self, x: f32, width: f32, shell: &mut Shell<'_, Message>) {
        let frame = self.view(width).frame(x).floor() as i64;
        let frame = frame.clamp(0, self.last_frame());
        if frame != self.playhead {
            self.publish(Action::Scrub(frame), shell);
        }
    }

    /// The clip edge of `timeline`, or the playhead, near `frame`: what a dragged edge jumps to.
    /// Clips for which `skip` holds (given their track and id) offer no edges.
    fn snap(
        &self,
        view: View,
        timeline: &Timeline,
        frame: i64,
        skip: impl Fn(usize, ClipId) -> bool,
    ) -> Option<i64> {
        let skip = &skip;
        let edges = timeline.tracks().enumerate().flat_map(move |(index, track)| {
            track
                .clips()
                .filter(move |(_, clip)| !skip(index, clip.id))
                .flat_map(|(start, clip)| [start, start + clip.duration])
        });
        edges
            .chain([0, self.playhead])
            .chain(self.markers.iter().map(|marker| marker.frame))
            .min_by_key(|edge| (edge - frame).abs())
            .filter(|edge| (edge - frame).abs() as f32 * view.scale <= SNAP_DISTANCE)
    }

    /// The trim a drag of `distance` pixels on a clip's edge stands for, and the frame the edge
    /// snapped to. On the main track the clips after it move along.
    fn trim(
        &self,
        view: View,
        id: ClipId,
        edge: Edge,
        distance: f32,
    ) -> (Option<Edit>, Option<i64>) {
        let Some((track, clip, start)) = self.timeline.clip(id) else {
            return (None, None);
        };
        let ripple = self.magnetic(track);
        let Some(range) = self.timeline.trim_range(id, edge, ripple) else {
            return (None, None);
        };
        let mut frames = (distance / view.scale).round() as i64;
        // Where the dragged edge ends up on the timeline. A rippling start stays where it is.
        let edge_at = match edge {
            Edge::Start if ripple => None,
            Edge::Start => Some(start + frames),
            Edge::End => Some(start + clip.duration + frames),
        };
        // With ripple the rest of the track moves too, so its edges are nothing to line up with.
        let skip = |other, clip| clip == id || (ripple && other == track);
        let snapped = edge_at.and_then(|at| {
            let to = self.snap(view, self.timeline, at, skip)?;
            range.contains(&(frames + to - at)).then(|| {
                frames += to - at;
                to
            })
        });
        let frames = frames.clamp(*range.start(), *range.end());
        if frames == 0 {
            return (None, None);
        }
        let edit = Edit::Trim {
            clip: id,
            edge,
            frames,
            ripple,
        };
        (Some(edit), snapped)
    }

    /// The move a clip dragged to `point` stands for, and the frame it snapped to. `grab` is how
    /// far into the clip it is held, in frames.
    fn relocate(
        &self,
        view: View,
        id: ClipId,
        grab: f32,
        point: Point,
    ) -> (Option<Edit>, Option<i64>) {
        let Some((from, clip, start)) = self.timeline.clip(id) else {
            return (None, None);
        };
        let tracks = self.timeline.tracks().len();
        let lane = self.lane_at(point.y);
        let to = tracks - 1 - (lane.max(0.0) as usize).min(tracks - 1);
        let mut wanted = (view.frame(point.x) - grab).round() as i64;
        let ripple = self.magnetic(from);

        // Where it can go is judged without it, whole again if it was in a crossfade: on a
        // magnetic track the others have closed up.
        let crossed = |clip: &Clip| clip.transition_in.is_some_and(|way| way.overlap);
        let neighbours = self.neighbours(from, start, clip);
        let was_crossed = [
            neighbours.0.filter(|_| crossed(clip)).map(|before| before.id),
            neighbours.1.filter(|after| crossed(after)).map(|after| after.id),
        ];
        let Some((rest, clip)) = self.timeline.without(id, ripple) else {
            return (None, None);
        };
        let clip = &clip;
        let Some(target) = rest.track(to) else {
            return (None, None);
        };
        let (at, mode, snapped) = if self.magnetic(to) {
            // In between the clips, wherever that is nearest.
            let at = target
                .borders()
                .min_by_key(|border| (border - wanted).abs())
                .unwrap_or(0);
            // Going back in between the same two clips is no move, even where a project from
            // elsewhere has a gap that putting the clip in again would close.
            let clips_before = |track: Option<&Track>, frame: i64| {
                let clips = track.into_iter().flat_map(Track::clips);
                clips.filter(|(start, _)| *start < frame).count()
            };
            let before = clips_before(self.timeline.track(from), start);
            if from == to && clips_before(Some(target), at) == before {
                // Pushed against the clip before or after, though, it goes into it.
                if let Some(edit) = self.cross(view, target, clip, (to, at), wanted, ripple, was_crossed) {
                    return (Some(edit), None);
                }
                if was_crossed == [None, None] {
                    return (None, None);
                }
            }
            (at, Placement::Insert, None)
        } else {
            // Pushed far enough against the clip it touches, it goes into it.
            let touch = target.free_start(wanted, clip.duration);
            if let Some(edit) = self.cross(view, target, clip, (to, touch), wanted, ripple, was_crossed) {
                let mut moved = self.timeline.clone();
                let changes = moved.apply(&edit).is_ok() && moved != *self.timeline;
                return (changes.then_some(edit), None);
            }
            // Either end may line up with something.
            let snap = |frame| self.snap(view, &rest, frame, |_, clip| clip == id);
            let mut snapped = snap(wanted);
            match snapped {
                Some(to) => wanted = to,
                None => {
                    snapped = snap(wanted + clip.duration);
                    wanted = snapped.map_or(wanted, |to| to - clip.duration);
                }
            }
            // Clips do not cover each other: one in the way pushes it to the nearest free spot.
            let at = target.free_start(wanted, clip.duration);
            (at, Placement::Overwrite, snapped.filter(|_| at == wanted))
        };
        let edit = Edit::Move {
            clip: id,
            track: to,
            at,
            mode,
            ripple,
        };
        // Dropping it where it came from is no edit.
        let mut moved = self.timeline.clone();
        let changes = moved.apply(&edit).is_ok() && moved != *self.timeline;
        (changes.then_some(edit), snapped.filter(|_| changes))
    }

    /// The edit that puts `asset` where it is dragged to, and the frame it snapped to. Its start
    /// goes to the pointer, on the track there if that takes its kind, else on the one it goes on
    /// by itself.
    fn bring(&self, view: View, asset: &Asset, point: Point) -> (Option<Edit>, Option<i64>) {
        let takes = |track: &usize| {
            self.timeline.track(*track).is_some_and(|track| track.kind == asset.track_kind())
        };
        let over = self.track_at(point.y).filter(takes);
        let track = over.or_else(|| {
            let (track, add) = self.timeline.track_for(asset);
            add.is_none().then_some(track)
        });
        // Bringing in the first video can change the rate frames are counted at.
        let rate = self.timeline.rate_with(asset);
        let Some(clip) = NewClip::from_asset(asset, rate) else {
            return (None, None);
        };
        let wanted = (view.frame(point.x).round() as i64).max(0);
        let found = track.and_then(|index| self.timeline.track(index));
        let (at, mode, snapped) = self.landing(view, found, wanted, clip.duration);
        let at = self.timeline.rate().rescale_nearest(at, rate);
        (self.timeline.place_asset(asset, track, at, mode), snapped)
    }

    /// The edit that puts a shape where it is dragged to, `duration` frames long, and the frame
    /// it snapped to: on the video track there, or where it goes by itself if there is none.
    fn bring_shape(&self, view: View, plate: Plate, duration: i64, point: Point) -> (Option<Edit>, Option<i64>) {
        let wanted = (view.frame(point.x).round() as i64).max(0);
        let title = Title::shape(plate);
        let over = self.track_at(point.y).filter(|track| {
            self.timeline.track(*track).is_some_and(|track| track.kind == TrackKind::Video)
        });
        let Some(track) = over else {
            return (Some(self.timeline.add_shape(title, wanted, duration)), None);
        };
        let (at, mode, snapped) = self.landing(view, self.timeline.track(track), wanted, duration);
        let clip = NewClip::title(title, duration, self.timeline.rate());
        let edits = vec![Edit::Place { track, at, clip, mode }];
        (Some(Edit::Many { label: "Add shape", edits }), snapped)
    }

    /// Where something `duration` frames long brought to frame `wanted` of the track `found`
    /// (none for a new one) goes, and the frame it snapped to.
    fn landing(
        &self,
        view: View,
        found: Option<&Track>,
        wanted: i64,
        duration: i64,
    ) -> (i64, Placement, Option<i64>) {
        match found {
            Some(found) if found.magnetic => {
                let nearest = found.borders().min_by_key(|border| (border - wanted).abs());
                (nearest.unwrap_or(0), Placement::Insert, None)
            }
            _ => {
                let snap = |frame| self.snap(view, self.timeline, frame, |_, _| false);
                let (at, snapped) = match (snap(wanted), snap(wanted + duration)) {
                    (Some(to), _) => (to, Some(to)),
                    (None, Some(to)) if to >= duration => (to - duration, Some(to)),
                    _ => (wanted, None),
                };
                let free = found.map_or(at, |found| found.free_start(at, duration));
                (free, Placement::Overwrite, snapped.filter(|_| free == at))
            }
        }
    }

    /// The clips held as they are dragged to `point`, where they are held: those that go
    /// elsewhere by `edit`, for want of room or as the track takes no such clip.
    fn ghosts(&self, view: View, id: ClipId, grab: f32, point: Point, edit: Option<&Edit>) -> Vec<Ghost> {
        let Some((from, clip, start)) = self.timeline.clip(id) else {
            return Vec::new();
        };
        let wanted = (view.frame(point.x) - grab).round() as i64;
        let far = |frames: i64| frames.abs() as f32 * view.scale > GHOST_DISTANCE;
        let ghost = |track: usize, start: i64, clip: &Clip, kind: TrackKind| {
            let color = own_color(clip).unwrap_or_else(|| track_color(kind));
            Ghost { track, start, duration: clip.duration, color }
        };
        let kind = |track: usize| self.timeline.track(track).map_or(TrackKind::Video, |track| track.kind);
        if self.is_among_selected(id) {
            let (by, lanes) = match edit {
                Some(Edit::MoveTogether { by, lanes, .. }) => (*by, *lanes),
                _ => (0, 0),
            };
            let found = self.selected.iter().filter_map(|id| self.timeline.clip(*id));
            let held: Vec<(usize, &Clip, i64)> = found.collect();
            let earliest = held.iter().map(|(.., start)| *start).min().unwrap_or(0);
            let wanted = (wanted - start).max(-earliest);
            if !far(wanted - by) {
                return Vec::new();
            }
            return held
                .into_iter()
                .filter_map(|(track, clip, start)| {
                    let to = usize::try_from(track as i64 + lanes).ok()?;
                    (!self.magnetic(to)).then(|| ghost(to, start + wanted, clip, kind(track)))
                })
                .collect();
        }
        let tracks = self.timeline.tracks().len();
        let to = tracks - 1 - (self.lane_at(point.y).max(0.0) as usize).min(tracks - 1);
        let wanted = wanted.max(0);
        let elsewhere = match edit {
            // Into the clip beside it: that is where it is held.
            Some(Edit::Cross { .. }) => false,
            Some(Edit::Move { track, at, .. }) => *track != to || (!self.magnetic(to) && far(at - wanted)),
            _ => to != from || (!self.magnetic(to) && far(start - wanted)),
        };
        if elsewhere { vec![ghost(to, wanted, clip, kind(from))] } else { Vec::new() }
    }

    /// What is brought in, in its `color`, where it is dragged to, when `edit` puts it elsewhere:
    /// for want of room there, or as the track takes no such thing. `own` is the rate the edit
    /// counts frames at.
    fn brought_ghost(&self, view: View, own: Rate, color: Color, point: Point, edit: Option<&Edit>) -> Option<Ghost> {
        let over = self.track_at(point.y)?;
        let Some(Edit::Many { edits, .. }) = edit else {
            return None;
        };
        let (track, at, clip) = edits.iter().find_map(|edit| match edit {
            Edit::Place { track, at, clip, .. } => Some((*track, *at, clip)),
            _ => None,
        })?;
        // The first video can change the rate, which its place is then given in.
        let rate = self.timeline.rate();
        let (at, duration) = (own.rescale(at, rate), own.rescale(clip.duration, rate));
        let start = (view.frame(point.x).round() as i64).max(0);
        let far = (at - start).abs() as f32 * view.scale > GHOST_DISTANCE;
        let elsewhere = track != over || (!self.magnetic(over) && far);
        elsewhere.then_some(Ghost { track: over, start, duration, color })
    }

    /// Whether a clip is selected with others.
    fn is_among_selected(&self, id: ClipId) -> bool {
        self.selected.len() > 1 && self.selected.contains(&id)
    }

    /// The move all the selected clips dragged by one of them stand for, and the frame they
    /// snapped to. `grab` is how far into that one, `id`, it is held, in frames.
    fn relocate_all(
        &self,
        view: View,
        id: ClipId,
        grab: f32,
        point: Point,
    ) -> (Option<Edit>, Option<i64>) {
        let Some((from, clip, start)) = self.timeline.clip(id) else {
            return (None, None);
        };
        let Some((rest, lifted)) = self.timeline.without_all(self.selected) else {
            return (None, None);
        };
        // As many tracks up or down as all of them can go.
        let tracks = self.timeline.tracks().len();
        let lane = (self.lane_at(point.y).max(0.0) as usize).min(tracks - 1);
        let mut lanes = (tracks - 1 - lane) as i64 - from as i64;
        let track_for = |lifted: &Lifted, lanes: i64| {
            let to = rest.track(usize::try_from(lifted.track as i64 + lanes).ok()?)?;
            (to.kind == rest.track(lifted.track)?.kind).then_some(to)
        };
        while lanes != 0 && !lifted.iter().all(|lifted| track_for(lifted, lanes).is_some()) {
            lanes -= lanes.signum();
        }
        let earliest = lifted.iter().map(|lifted| lifted.start).min().unwrap_or(0);
        let mut by = (view.frame(point.x) - grab).round() as i64 - start;
        // The one held may line up with something, by either end; or else the first of them.
        let snap = |frame: i64| self.snap(view, &rest, frame + by, |_, _| false).map(|to| (to, to - frame));
        let snapped = snap(start).or_else(|| snap(start + clip.duration)).or_else(|| snap(earliest));
        by = snapped.map_or(by, |(_, by)| by).max(-earliest);
        // Clear of the clips that stay on free tracks, by the shorter way.
        let mut lying: HashMap<usize, (Vec<(i64, i64)>, Vec<(i64, i64)>)> = HashMap::new();
        for lifted in &lifted {
            if let Some(to) = track_for(lifted, lanes).filter(|to| !to.magnetic) {
                let (moving, _) = lying.entry(lifted.track).or_insert_with(|| {
                    let staying = to.clips().map(|(start, clip)| (start, start + clip.duration));
                    (Vec::new(), staying.collect())
                });
                moving.push((lifted.start, lifted.start + lifted.clip.duration));
            }
        }
        let clear = |later: bool| {
            let mut at = by;
            while let Some(on) = lying.values().filter_map(|(moving, staying)| push(moving, staying, at, later)).next() {
                at = on;
                if at < -earliest {
                    return None;
                }
            }
            Some(at)
        };
        let found = [clear(false), clear(true)].into_iter().flatten().min_by_key(|at| (at - by).abs());
        let Some(at) = found else {
            return (None, None);
        };
        let edit = Edit::MoveTogether { clips: self.selected.to_vec(), by: at, lanes };
        let mut moved = self.timeline.clone();
        if moved.apply(&edit).is_err() || moved == *self.timeline {
            return (None, None);
        }
        // Between the same clips of a magnetic track is no move, whatever gaps there are.
        let order = |timeline: &Timeline| -> Vec<ClipId> {
            timeline.tracks().flat_map(|track| track.clips()).map(|(_, clip)| clip.id).collect()
        };
        if lanes == 0 && lying.is_empty() && order(&moved) == order(self.timeline) {
            return (None, None);
        }
        (Some(edit), snapped.map(|(to, _)| to).filter(|_| at == by))
    }

    /// The clips touching one that starts at `start` of a track, before and after it.
    fn neighbours(&self, track: usize, start: i64, clip: &Clip) -> (Option<&Clip>, Option<&Clip>) {
        let Some(track) = self.timeline.track(track) else {
            return (None, None);
        };
        let find = |wanted: &dyn Fn(i64, &Clip) -> bool| {
            track.clips().find(|(at, other)| wanted(*at, other)).map(|(_, other)| other)
        };
        let end = start + clip.duration;
        (find(&|at, other| at + other.duration == start), find(&|at, _| at == end))
    }

    /// The crossfade `clip` makes when it touches others of the track `target` starting at `at`
    /// (track `to`), but is dragged to start at `wanted`: into the one before or after. It holds
    /// at the touch at first, and gives when pushed on; a crossfade there already gives at once.
    #[allow(clippy::too_many_arguments)]
    fn cross(
        &self,
        view: View,
        target: &Track,
        clip: &Clip,
        (to, at): (usize, i64),
        wanted: i64,
        ripple: bool,
        was_crossed: [Option<ClipId>; 2],
    ) -> Option<Edit> {
        let pushed = |by: i64, other: &Clip, most: i64| {
            let held = if was_crossed.contains(&Some(other.id)) { 3.0 } else { CROSS_RESISTANCE };
            // Past the hold it follows the pointer, that far behind it.
            let behind = if held < CROSS_RESISTANCE { 0.0 } else { held };
            let give = by as f32 * view.scale;
            let frames = ((give - behind) / view.scale).round() as i64;
            (give > held).then(|| frames.clamp(0, most)).filter(|frames| *frames > 0)
        };
        let edit = |before, after| {
            Some(Edit::Cross { clip: clip.id, track: to, at, ripple, before, after })
        };
        if wanted < at {
            let (_, last) = target.clips().find(|(start, last)| start + last.duration == at)?;
            // Held clear past it, it only went there for want of room.
            if !target.magnetic && at - wanted > last.duration {
                return None;
            }
            return edit(pushed(at - wanted, last, most_crossed(last, clip))?, 0);
        }
        // On a magnetic track it goes in where the next one starts now.
        let meets = if target.magnetic { at } else { at + clip.duration };
        let (_, first) = target.clips().find(|(start, _)| *start == meets)?;
        if !target.magnetic && wanted - at > first.duration {
            return None;
        }
        edit(0, pushed(wanted - at, first, most_crossed(clip, first))?)
    }

    /// The edit that gives a clip the transition `recipe` dropped at `point`: on the crossfade or
    /// the cut there, or the cut nearest on the clip there. Where only sound is, just a
    /// crossfade has one to change.
    fn dress(&self, view: View, recipe: Recipe, point: Point) -> Option<Edit> {
        let track = self.timeline.track(self.track_at(point.y)?)?;
        let clips: Vec<(i64, &Clip)> = track.clips().collect();
        // On the later half of a clip with nothing right after it, and not on its way in: there it
        // is how the clip goes out.
        let frame = view.frame(point.x);
        let ends = track.ways().find(|(start, clip, way_in, _)| {
            let (end, taken) = (start + clip.duration, way_in.map_or(0, |way| way.duration));
            let middle = *start as f32 + clip.duration as f32 / 2.0;
            (middle.max((start + taken) as f32)..end as f32).contains(&frame)
                && !clips.iter().any(|(next, _)| *next == end)
        });
        let new = |clip: &Clip| {
            let length = (DROPPED_TRANSITION * self.timeline.rate().as_f64()).round() as i64;
            Transition { recipe, duration: length.clamp(1, clip.duration), overlap: false }
        };
        if let Some((_, clip, ..)) = ends.filter(|_| track.kind == TrackKind::Video) {
            let way = clip.transition_out.map_or(new(clip), |way| Transition {
                recipe,
                duration: way.duration.min(clip.duration),
                ..way
            });
            return (clip.transition_out != Some(way))
                .then_some(Edit::SetTransition { clip: clip.id, edge: Edge::End, transition: Some(way) });
        }
        let on_cut = |(start, clip): &&(i64, &Clip)| {
            let taken = clip.transition_in.map_or(0, |way| way.duration);
            let (from, to) = (view.x(*start as f32), view.x((*start + taken) as f32));
            (from - CUT_REACH..=to + CUT_REACH).contains(&point.x)
        };
        // The nearest, where cuts are close together.
        let away = |(start, _): &&(i64, &Clip)| (view.x(*start as f32) - point.x).abs();
        let near = clips.iter().filter(on_cut).min_by(|a, b| away(a).total_cmp(&away(b)));
        let there = || {
            let frame = view.frame(point.x);
            let index = clips.iter().position(|(start, clip)| {
                (*start as f32..(start + clip.duration) as f32).contains(&frame)
            })?;
            let (start, clip) = clips[index];
            let next = clips.get(index + 1).filter(|(next, _)| *next == start + clip.duration);
            let late = frame - start as f32 > clip.duration as f32 / 2.0;
            next.filter(|_| late).or(clips.get(index))
        };
        let (_, clip) = near.or_else(there)?;
        let crossfade = clip.transition_in.is_some_and(|way| way.overlap);
        if track.kind == TrackKind::Audio && !crossfade {
            return None;
        }
        let way = clip.transition_in.map_or(new(clip), |way| Transition {
            recipe,
            duration: way.duration.min(clip.duration),
            ..way
        });
        (clip.transition_in != Some(way))
            .then_some(Edit::SetTransition { clip: clip.id, edge: Edge::Start, transition: Some(way) })
    }

    /// Works out where a drag of many clips has got to, if the pointer moved since.
    fn catch_up(&self, state: &mut State, width: f32, shell: &mut Shell<'_, Message>) {
        if std::mem::take(&mut state.behind)
            && let Some((_, pointer)) = state.held
        {
            self.drag(state, pointer, width, shell);
        }
    }

    /// Where in the panel the rectangle that selects was started, as it is scrolled now.
    fn marquee_from(&self, view: View, frame: f32, down: f32) -> Point {
        Point::new(view.x(frame), down - self.scrolled.min(self.most_scrolled()))
    }

    /// Pans the timeline while something is dragged against an edge of the panel, `size` big, and
    /// takes the drag along. Called for each frame drawn meanwhile.
    /// `brought` is where media dragged in from its list is: that pans too, but only sideways,
    /// and only with the pointer level with the panel, not on its way there.
    fn pan(
        &self,
        state: &mut State,
        size: Size,
        brought: Option<Point>,
        now: Instant,
        shell: &mut Shell<'_, Message>,
    ) {
        let brought = brought.filter(|at| (0.0..size.height).contains(&at.y));
        let dragging = match state.gesture {
            Gesture::None | Gesture::Clip { moving: false, .. } => None,
            _ => state.held,
        };
        // Media comes from outside, so either edge counts as gone towards.
        let middle = Point::new(size.width / 2.0, size.height / 2.0);
        let Some((pressed, pointer)) = dragging.or(brought.map(|at| (middle, at))) else {
            state.panning = None;
            return;
        };
        // What was panned to last is under the pointer now.
        if state.panning.is_some() && dragging.is_some() {
            self.drag(state, pointer, size.width, shell);
        }
        let across = edge_push(pressed.x, pointer.x, 0.0, size.width);
        let down = match state.gesture {
            Gesture::Clip { .. } | Gesture::Marquee { .. } => {
                edge_push(pressed.y, pointer.y, RULER_HEIGHT, size.height)
            }
            _ => 0.0,
        };
        let (since, last) = state.panning.unwrap_or((now, now));
        let elapsed = now.saturating_duration_since(last).as_secs_f32().min(0.05);
        let kept = now.saturating_duration_since(since).as_secs_f32();
        let far = |push: f32| {
            let speed = push * PAN_SPEED * (1.0 + kept).min(3.0);
            speed.clamp(-MOST_PAN_SPEED, MOST_PAN_SPEED) * elapsed
        };
        let mut goes_on = false;
        // With all of it in sight there is nowhere to go.
        if let Some(view) = self.view.filter(|_| across != 0.0) {
            let start = view.start + far(across) / view.scale;
            let panned = View { start, ..view }.clamped(self.timeline.duration(), size.width);
            goes_on |= panned != view || elapsed == 0.0;
            if panned != view {
                self.publish(Action::View(Some(panned)), shell);
            }
        }
        let most = self.most_scrolled();
        if (down > 0.0 && self.scrolled < most) || (down < 0.0 && self.scrolled > 0.0) {
            goes_on = true;
            if elapsed > 0.0 {
                let delta = mouse::ScrollDelta::Pixels { x: 0.0, y: -far(down) };
                self.publish(Action::Lanes(delta, most), shell);
            }
        }
        state.panning = goes_on.then_some((since, now));
        if goes_on {
            shell.request_redraw();
        }
    }

    /// Takes the drag to `point`: works out the edit it stands for and has it shown.
    fn drag(&self, state: &mut State, point: Point, width: f32, shell: &mut Shell<'_, Message>) {
        let view = self.view(width);
        let (edit, snapped) = match &mut state.gesture {
            Gesture::None => return,
            Gesture::Scrub => return self.scrub(point.x, width, shell),
            Gesture::Clip {
                id,
                press,
                grab,
                moving,
            } => {
                *moving |= press.distance(point) >= DRAG_THRESHOLD;
                if !*moving {
                    return;
                }
                if self.is_among_selected(*id) {
                    self.relocate_all(view, *id, *grab, point)
                } else {
                    self.relocate(view, *id, *grab, point)
                }
            }
            Gesture::Trim { id, edge, pressed } => {
                self.trim(view, *id, *edge, point.x - view.x(*pressed))
            }
            Gesture::Marker { from, press, moving } => {
                *moving |= (point.x - *press).abs() >= DRAG_THRESHOLD;
                if !*moving {
                    return;
                }
                let to = (view.frame(point.x).round() as i64).max(0);
                ((to != *from).then_some(Edit::MoveMarker { from: *from, to }), None)
            }
            Gesture::Range { from } => {
                let to = view.frame(point.x).round() as i64;
                let to = self.snap(view, self.timeline, to, |_, _| false).unwrap_or(to).max(0);
                let range = (to != *from).then_some((to.min(*from), to.max(*from)));
                return self.publish(Action::Range(range), shell);
            }
            Gesture::Fade { id, edge } => {
                let Some((_, clip, start)) = self.timeline.clip(*id) else {
                    return;
                };
                let (mut fade_in, mut fade_out) = clip.fades();
                let into = view.frame(point.x).round() as i64 - start;
                match edge {
                    Edge::Start => fade_in = into.clamp(0, clip.duration - fade_out),
                    Edge::End => fade_out = (clip.duration - into).clamp(0, clip.duration - fade_in),
                }
                let edit = Edit::SetFades { clip: *id, fade_in, fade_out };
                ((fade_in, fade_out) != clip.fades()).then_some((Some(edit), None)).unwrap_or((None, None))
            }
            Gesture::Marquee { frame, down, to } => {
                *to = point;
                let from = self.marquee_from(view, *frame, *down);
                let mut picked = state.marquee_base.clone();
                let base: HashSet<ClipId> = picked.iter().copied().collect();
                for id in self.clips_in(view, from, point) {
                    if !base.contains(&id) {
                        picked.push(id);
                    }
                }
                if picked != self.selected {
                    self.publish(Action::Select(picked), shell);
                }
                shell.request_redraw();
                return;
            }
        };
        state.snapped = snapped;
        state.ghosts = match state.gesture {
            Gesture::Clip { id, grab, .. } => self.ghosts(view, id, grab, point, edit.as_ref()),
            _ => Vec::new(),
        };
        if edit != state.pending {
            state.pending = edit.clone();
            self.publish(edit.map_or(Action::Cancel, Action::Preview), shell);
        }
        shell.request_redraw();
    }

    fn press(&self, state: &mut State, point: Point, width: f32, shell: &mut Shell<'_, Message>) {
        state.held = Some((point, point));
        state.ghosts.clear();
        state.behind = false;
        state.panning = None;
        // A drag that never saw its release leaves no preview behind.
        if state.pending.take().is_some() {
            self.publish(Action::Cancel, shell);
        }
        state.snapped = None;
        let view = self.view(width);
        let hit = self.hit(view, point);
        if let Hit::Band(index) = hit {
            self.publish(Action::Band(index), shell);
            state.gesture = Gesture::None;
            shell.capture_event();
            return;
        }
        if hit == Hit::Ruler && state.modifiers.shift() {
            let from = view.frame(point.x).round() as i64;
            let from = self.snap(view, self.timeline, from, |_, _| false).unwrap_or(from).max(0);
            state.gesture = Gesture::Range { from };
            self.publish(Action::Range(None), shell);
            shell.capture_event();
            return;
        }
        if let Hit::Marker(frame) = hit {
            let now = Instant::now();
            let again = state.last_marker.is_some_and(|(last, at)| {
                last == frame && now.saturating_duration_since(at) <= DOUBLE_CLICK
            });
            state.last_marker = (!again).then_some((frame, now));
            if again {
                state.gesture = Gesture::None;
                self.publish(Action::NameMarker(frame), shell);
            } else {
                state.gesture = Gesture::Marker { from: frame, press: point.x, moving: false };
                self.publish(Action::Scrub(frame.min(self.last_frame())), shell);
            }
            shell.capture_event();
            return;
        }
        let adding = self.selecting || state.modifiers.command() || state.modifiers.shift();
        if let (Hit::Body { id, .. } | Hit::Grip { id, .. } | Hit::Fade { id, .. }, true) = (hit, adding) {
            // Into the selection, or out of it if it was in; nothing is dragged.
            let mut picked = self.selected.to_vec();
            match picked.iter().position(|selected| *selected == id) {
                Some(index) => drop(picked.remove(index)),
                None => picked.push(id),
            }
            self.publish(Action::Select(picked), shell);
            state.last_press = None;
            state.gesture = Gesture::None;
            shell.capture_event();
            return;
        }
        let picked = match hit {
            // All that is selected goes along when one of it is dragged; let go without a drag,
            // it alone is selected.
            Hit::Body { id, .. } if self.is_among_selected(id) => self.selected.to_vec(),
            Hit::Body { id, .. } | Hit::Grip { id, .. } | Hit::Fade { id, .. } => vec![id],
            // A press on the ruler leaves the selection alone; one on empty track clears it,
            // unless adding (or picking several, where a stray tap would lose them all).
            Hit::Ruler | Hit::Marker(_) | Hit::Band(_) => self.selected.to_vec(),
            Hit::Empty if adding => self.selected.to_vec(),
            Hit::Empty => Vec::new(),
        };
        if picked != self.selected {
            self.publish(Action::Select(picked.clone()), shell);
        }
        if let Hit::Body { id, .. } = hit {
            let now = Instant::now();
            let again = state.last_press.is_some_and(|(last, at)| {
                last == id && now.saturating_duration_since(at) <= DOUBLE_CLICK
            });
            state.last_press = Some((id, now));
            let nested = self
                .timeline
                .clip(id)
                .is_some_and(|(_, clip, _)| clip.media.project.is_some());
            if again && nested {
                state.last_press = None;
                state.gesture = Gesture::None;
                self.publish(Action::Open(id), shell);
                shell.capture_event();
                return;
            }
        }
        state.gesture = match hit {
            Hit::Ruler | Hit::Marker(_) | Hit::Band(_) => {
                self.scrub(point.x, width, shell);
                Gesture::Scrub
            }
            Hit::Empty => {
                state.marquee_base = picked;
                Gesture::Marquee {
                    frame: view.frame(point.x),
                    down: point.y + self.scrolled.min(self.most_scrolled()),
                    to: point,
                }
            }
            Hit::Body { id, start } => Gesture::Clip {
                id,
                press: point,
                grab: view.frame(point.x) - start as f32,
                moving: false,
            },
            Hit::Grip { id, edge } => Gesture::Trim {
                id,
                edge,
                pressed: view.frame(point.x),
            },
            Hit::Fade { id, edge } => Gesture::Fade { id, edge },
        };
        shell.capture_event();
    }

    fn release(&self, state: &mut State, shell: &mut Shell<'_, Message>) {
        state.held = None;
        state.panning = None;
        state.ghosts.clear();
        match std::mem::take(&mut state.gesture) {
            // A click on a clip selects it, and that is all: only the ruler moves the playhead.
            Gesture::Clip { id, moving: false, .. } if self.is_among_selected(id) => {
                self.publish(Action::Select(vec![id]), shell);
            }
            Gesture::None | Gesture::Scrub | Gesture::Range { .. } | Gesture::Clip { moving: false, .. } => {}
            Gesture::Marker { moving: false, .. } => {}
            Gesture::Marquee { .. } => {
                state.marquee_base.clear();
                shell.request_redraw();
            }
            Gesture::Clip { .. } | Gesture::Trim { .. } | Gesture::Fade { .. } | Gesture::Marker { .. } => {
                let ended = state.pending.take().map_or(Action::Cancel, Action::Commit);
                self.publish(ended, shell);
            }
        }
        state.snapped = None;
    }

    fn scroll_or_zoom(
        &self,
        delta: mouse::ScrollDelta,
        x: f32,
        width: f32,
        zoom: bool,
        shell: &mut Shell<'_, Message>,
    ) {
        let (across, along) = match delta {
            mouse::ScrollDelta::Lines { x, y } => (x * WHEEL_LINE, y * WHEEL_LINE),
            mouse::ScrollDelta::Pixels { x, y } => (x, y),
        };
        let (fit, view) = (self.fit(width), self.view(width));
        let duration = self.timeline.duration();
        let changed = if zoom {
            let zoomed = view.zoomed(ZOOM_STEP.powf(along / WHEEL_LINE), x);
            // Zooming out ends where everything is in sight.
            (zoomed.scale > fit.scale).then(|| zoomed.clamped(duration, width))
        } else if self.view.is_some() {
            Some(
                View {
                    start: view.start - (across + along) / view.scale,
                    ..view
                }
                .clamped(duration, width),
            )
        } else {
            // Everything is in sight already; there is nowhere to scroll to.
            None
        };
        if changed != self.view {
            self.publish(Action::View(changed), shell);
        }
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for TimelinePanel<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(self.height))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, self.height)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        // Positions inside the panel count from its corner.
        let inside = |position: Point| Point::new(position.x - bounds.x, position.y - bounds.y);
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(key::Named::Escape),
                ..
            }) if !matches!(state.gesture, Gesture::None | Gesture::Scrub) => {
                // Gives the drag up: everything goes back to where it was. The key does nothing
                // else, such as stepping out of a nested project.
                *state = State {
                    modifiers: state.modifiers,
                    followed: state.followed,
                    ..State::default()
                };
                self.publish(Action::Cancel, shell);
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(position) = cursor.position_over(bounds) {
                    self.press(state, inside(position), bounds.width, shell);
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))
                if state.gesture == Gesture::None =>
            {
                if let Some(position) = cursor.position_over(bounds) {
                    let view = self.view(bounds.width);
                    let hit = self.hit(view, inside(position));
                    if let Hit::Ruler | Hit::Marker(_) | Hit::Band(_) = hit {
                        let there = view.frame(inside(position).x).round() as i64;
                        let frame = if let Hit::Marker(frame) = hit { frame } else { there.max(0) };
                        self.publish(Action::Ruler(frame), shell);
                        shell.capture_event();
                        return;
                    }
                    let clip = match hit {
                        Hit::Body { id, .. } | Hit::Grip { id, .. } | Hit::Fade { id, .. } => Some(id),
                        _ => None,
                    };
                    self.publish(Action::Menu(clip), shell);
                    shell.capture_event();
                }
            }
            Event::Touch(touch::Event::FingerPressed { position, .. })
                if bounds.contains(*position) =>
            {
                self.press(state, inside(*position), bounds.width, shell);
            }
            // A drag that started in the panel goes on outside it.
            Event::Mouse(mouse::Event::CursorMoved { position })
            | Event::Touch(touch::Event::FingerMoved { position, .. })
                if state.gesture != Gesture::None =>
            {
                let point = inside(*position);
                if let Some((_, pointer)) = &mut state.held {
                    *pointer = point;
                }
                if matches!(state.gesture, Gesture::Clip { id, .. } if self.is_among_selected(id)) {
                    state.behind = true;
                    shell.request_redraw();
                } else {
                    self.drag(state, point, bounds.width, shell);
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(
                touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. },
            ) => {
                self.catch_up(state, bounds.width, shell);
                self.release(state, shell);
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if let Some(position) = cursor.position_over(bounds) {
                    let zoom = state.modifiers.command();
                    if state.modifiers.shift() && !zoom {
                        // Up and down through the tracks.
                        self.publish(Action::Lanes(*delta, self.most_scrolled()), shell);
                    } else {
                        self.scroll_or_zoom(*delta, position.x - bounds.x, bounds.width, zoom, shell);
                    }
                    shell.capture_event();
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                self.catch_up(state, bounds.width, shell);
                let brought = self.bringing.filter(|bringing| !bringing.dropped);
                let brought = brought.map(|bringing| inside(bringing.at));
                self.pan(state, bounds.size(), brought, *now, shell);
                match self.bringing {
                    Some(bringing) => {
                        let (edit, snapped) = if bounds.contains(bringing.at) {
                            let view = self.view(bounds.width);
                            match bringing.what {
                                Carried::Media(asset) => self.bring(view, asset, inside(bringing.at)),
                                Carried::Shape(plate, _) => {
                                    let length = SHAPE_SECONDS * self.timeline.rate().as_f64();
                                    self.bring_shape(view, *plate, length.round() as i64, inside(bringing.at))
                                }
                                Carried::Transition(recipe, _) => {
                                    (self.dress(view, *recipe, inside(bringing.at)), None)
                                }
                            }
                        } else {
                            (None, None)
                        };
                        let looks = match bringing.what {
                            Carried::Media(asset) => {
                                Some((self.timeline.rate_with(asset), track_color(asset.track_kind())))
                            }
                            Carried::Shape(..) => Some((self.timeline.rate(), SHAPE_CLIP)),
                            Carried::Transition(..) => None,
                        };
                        let ghost = looks.filter(|_| !bringing.dropped).and_then(|(own, color)| {
                            let view = self.view(bounds.width);
                            self.brought_ghost(view, own, color, inside(bringing.at), edit.as_ref())
                        });
                        let ghosts: Vec<Ghost> = ghost.into_iter().collect();
                        if ghosts != state.ghosts {
                            state.ghosts = ghosts;
                            shell.request_redraw();
                        }
                        if bringing.dropped {
                            state.brought = None;
                            state.snapped = None;
                            self.publish(Action::Drop(edit), shell);
                        } else if edit != state.brought {
                            state.brought = edit.clone();
                            state.snapped = snapped;
                            self.publish(Action::Bring(edit), shell);
                        }
                    }
                    // Given up.
                    None => {
                        if state.brought.take().is_some() {
                            state.snapped = None;
                            state.ghosts.clear();
                            shell.request_redraw();
                        }
                    }
                }
                // When the playhead moved out of a zoomed-in view, by a key say, the view goes
                // after it. A view the user scrolled away from the playhead is left alone.
                let moved = state.followed.replace(self.playhead) != Some(self.playhead);
                let idle = state.gesture == Gesture::None;
                if let Some(view) = self.view.filter(|_| moved && idle) {
                    let x = view.x(self.playhead as f32);
                    if !(0.0..=bounds.width - PLAYHEAD_WIDTH).contains(&x) {
                        let centred = View {
                            start: self.playhead as f32 - bounds.width / 2.0 / view.scale,
                            ..view
                        };
                        let centred = centred.clamped(self.timeline.duration(), bounds.width);
                        self.publish(Action::View(Some(centred)), shell);
                    }
                }
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<State>();
        let palette = theme.extended_palette();
        let view = self.view(bounds.width);
        let rate = self.timeline.rate();
        let ink = palette.background.base.text;
        let faint = Color { a: 0.55, ..ink };

        renderer.with_layer(bounds, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: border::rounded(0),
                    ..renderer::Quad::default()
                },
                crate::theme::TRACKS,
            );

            // The ruler: a labelled tick every step, smaller ones in between.
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle { height: RULER_HEIGHT, ..bounds },
                    border: Border {
                        color: crate::theme::RULER_OUTLINE,
                        width: 1.0,
                        radius: 0.0.into(),
                    },
                    ..renderer::Quad::default()
                },
                crate::theme::RULER,
            );
            let (bright, soft) = (Color { a: 0.95, ..ink }, Color { a: 0.7, ..ink });
            let step = tick_step(view.scale, rate);
            let parts = if step % 5 == 0 { 5 } else { step.min(2) };
            let minor = step / parts;
            let mut frame = ((view.start / minor as f32).floor() as i64).max(0) * minor;
            while view.x(frame as f32) <= bounds.width {
                let x = (bounds.x + view.x(frame as f32)).round();
                let labelled = frame % step == 0;
                let height = if labelled { RULER_HEIGHT * 0.5 } else { RULER_HEIGHT * 0.25 };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            Point::new(x, bounds.y + RULER_HEIGHT - height),
                            Size::new(1.0, height),
                        ),
                        ..renderer::Quad::default()
                    },
                    if labelled { bright } else { soft },
                );
                if labelled {
                    let position = Point::new(x + 4.0, bounds.y + RULER_HEIGHT * 0.4);
                    let label = tick_label(frame, step, rate);
                    fill_label(renderer, label, position, bright, bounds, text::Shaping::Basic);
                }
                frame += minor;
            }
        });

        // Cut off at the ruler, which lanes scrolled up go under.
        let below_ruler = Rectangle {
            y: bounds.y + RULER_HEIGHT,
            height: (bounds.height - RULER_HEIGHT).max(0.0),
            ..bounds
        };
        let chosen: HashSet<ClipId> = self.selected.iter().copied().collect();
        renderer.with_layer(below_ruler, |renderer| {
            // The top of the stack is the top lane, as it covers the ones below it.
            for (lane, track) in self.shown.tracks().rev().enumerate() {
                let y = bounds.y + self.lane_top(lane);
                if y + LANE_HEIGHT <= below_ruler.y {
                    continue;
                }
                if y >= bounds.y + bounds.height {
                    break;
                }
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            Point::new(bounds.x, y),
                            Size::new(bounds.width, LANE_HEIGHT),
                        ),
                        ..renderer::Quad::default()
                    },
                    palette.background.base.color,
                );
                let pair = Pair::new(track_color(track.kind), Color::WHITE);
                for (start, clip, way_in, way_out) in track.ways() {
                    let left = view.x(start as f32);
                    let right = view.x((start + clip.duration) as f32);
                    if right < 0.0 || left > bounds.width {
                        continue;
                    }
                    // A pixel is left free at the end, so that a cut between two clips shows.
                    let width = (right - left - 1.0).max(1.0);
                    let area = Rectangle::new(
                        Point::new(bounds.x + left, y),
                        Size::new(width, LANE_HEIGHT),
                    );
                    let shown = match track.kind {
                        TrackKind::Video => track.is_seen(),
                        TrackKind::Audio => track.enabled,
                    };
                    let dimmed = if shown && clip.enabled { 1.0 } else { 0.4 };
                    let selected = chosen.contains(&clip.id);
                    // A clip that plays another project stands out; one whose project could not
                    // be loaded is marked as a problem.
                    let nested = clip.media.is_project();
                    let pair = match own_color(clip) {
                        _ if nested && clip.media.project.is_none() => palette.danger.base,
                        Some(color) if nested => Pair::new(color, Color::WHITE),
                        Some(color) => Pair::new(color, Color::BLACK),
                        None => pair,
                    };
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: area,
                            border: Border {
                                color: if selected { ink } else { Color::TRANSPARENT },
                                width: if selected { 2.0 } else { 0.0 },
                                radius: 0.0.into(),
                            },
                            ..renderer::Quad::default()
                        },
                        Color {
                            a: dimmed,
                            ..pair.color
                        },
                    );
                    let (fade_in, fade_out) = clip.fades();
                    // How much its fades let through at a point across the screen.
                    let faded = |x: f32| {
                        let frame = view.frame(x - bounds.x) - start as f32;
                        let part = |along: f32, whole: i64| {
                            if whole == 0 { 1.0 } else { (along / whole as f32).clamp(0.0, 1.0) }
                        };
                        let along = part(frame, fade_in).min(part(clip.duration as f32 - frame, fade_out));
                        (along * std::f32::consts::FRAC_PI_2).sin()
                    };
                    let waveform = clip.media.target.as_ref().and_then(|target| {
                        self.waveforms.get(target)
                    });
                    if let (Some(waveform), Some(visible)) = (waveform, area.intersection(&bounds))
                    {
                        // Each bar is the loudest the clip gets over its stretch, at the
                        // clip's volume and its track's. A muted track's sound is drawn faint.
                        let faintness = if track.muted { 0.2 } else { 0.55 };
                        let color = Color {
                            a: dimmed * faintness,
                            ..pair.text
                        };
                        let base = y + LANE_HEIGHT - 2.0;
                        let seconds = |x: f32| {
                            let frame = view.frame(x - bounds.x) - start as f32;
                            let source = f64::from(frame) * clip.speed;
                            (clip.source_start as f64 + source) / rate.as_f64()
                        };
                        let mut x = visible.x;
                        while x < visible.x + visible.width - 1.0 {
                            let peak = waveform.peak(seconds(x), seconds(x + WAVEFORM_STEP));
                            let volume = clip.volume_at((view.frame(x - bounds.x) - start as f32) as i64);
                            let height = loudness(peak * volume * track.volume * faded(x)) * WAVEFORM_HEIGHT;
                            if height >= 0.5 {
                                renderer.fill_quad(
                                    renderer::Quad {
                                        bounds: Rectangle::new(
                                            Point::new(x, base - height),
                                            Size::new(WAVEFORM_STEP / 2.0, height),
                                        ),
                                        ..renderer::Quad::default()
                                    },
                                    color,
                                );
                            }
                            x += WAVEFORM_STEP;
                        }
                    }
                    // Its name starts clear of a crossfade, which has marks of its own.
                    let taken = clip.transition_in.filter(|way| way.overlap).map_or(0.0, |way| {
                        view.x((start + way.duration) as f32) - left
                    });
                    let named = Rectangle {
                        x: area.x + taken,
                        width: (area.width - taken).max(0.0),
                        ..area
                    };
                    if let Some(visible) = named
                        .intersection(&bounds)
                        .filter(|_| width >= MIN_LABELLED_WIDTH)
                    {
                        // The name stays in sight while any of the clip is, above the sound.
                        let mut position = Point::new(visible.x + 8.0, y + LANE_HEIGHT * 0.3);
                        let color = Color {
                            a: dimmed,
                            ..pair.text
                        };
                        if nested {
                            // Two stacked frames before the name: a project inside.
                            for shift in [0.0, NEST_BADGE_SHIFT] {
                                let corner = Point::new(
                                    position.x + shift,
                                    position.y - NEST_BADGE.height / 2.0 - NEST_BADGE_SHIFT / 2.0
                                        + shift,
                                );
                                renderer.fill_quad(
                                    renderer::Quad {
                                        bounds: Rectangle::new(corner, NEST_BADGE),
                                        border: Border {
                                            color,
                                            width: 1.0,
                                            radius: 1.5.into(),
                                        },
                                        ..renderer::Quad::default()
                                    },
                                    Color::TRANSPARENT,
                                );
                            }
                            position.x += NEST_BADGE.width + NEST_BADGE_SHIFT + 5.0;
                        }
                        if clip.attached {
                            // Two links of a chain: it goes along with the clip it is over.
                            for shift in [0.0, LINK_BADGE.width - LINK_BADGE.height / 2.0] {
                                let corner = Point::new(position.x + shift, position.y - LINK_BADGE.height / 2.0);
                                renderer.fill_quad(
                                    renderer::Quad {
                                        bounds: Rectangle::new(corner, LINK_BADGE),
                                        border: Border { color, width: 1.5, radius: (LINK_BADGE.height / 2.0).into() },
                                        ..renderer::Quad::default()
                                    },
                                    Color::TRANSPARENT,
                                );
                            }
                            position.x += 2.0 * LINK_BADGE.width - LINK_BADGE.height / 2.0 + 5.0;
                        }
                        // A text clip goes by its words, as they are now.
                        let mut name = clip
                            .media
                            .title
                            .as_ref()
                            .map_or_else(|| clip.name.clone(), |title| title.label());
                        if clip.volume != 1.0 && clip.volume_keys.is_empty() {
                            name.push_str(&format!("  {:.0}%", clip.volume * 100.0));
                        }
                        if clip.speed != 1.0 {
                            name.push_str(&format!("  {}x", clip.speed));
                        }
                        let shaping = text::Shaping::Advanced;
                        fill_label(renderer, name, position, color, visible, shaping);
                    }
                    // Its fades: what they take is dark.
                    let first = view.x((start + fade_in) as f32) + bounds.x;
                    let last = view.x((start + clip.duration - fade_out) as f32) + bounds.x;
                    for (from, to) in [(area.x, first.min(area.x + width)), (last.max(area.x), area.x + width)] {
                        let (from, to) = (from.max(bounds.x), to.min(bounds.x + bounds.width));
                        if (from < first && fade_in > 0) || (to > last && fade_out > 0) {
                            let mut x = from;
                            while x < to {
                                let deep = (1.0 - faded(x + 1.0)) * LANE_HEIGHT;
                                renderer.fill_quad(
                                    renderer::Quad {
                                        bounds: Rectangle::new(Point::new(x, y), Size::new(2.0_f32.min(to - x), deep)),
                                        ..renderer::Quad::default()
                                    },
                                    Color { a: 0.45 * dimmed, ..Color::BLACK },
                                );
                                x += 2.0;
                            }
                        }
                    }
                    for dot in self.fade_dots(view, clip, start).into_iter().flatten() {
                        let size = 1.3 * FADE_DOT;
                        let at = Point::new(bounds.x + dot - size / 2.0, y + 3.0);
                        if at.x >= bounds.x && at.x + size <= bounds.x + bounds.width {
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle::new(at, Size::new(size, size)),
                                    border: Border { color: Color::BLACK, width: 1.0, radius: (size / 2.0).into() },
                                    ..renderer::Quad::default()
                                },
                                Color::WHITE,
                            );
                        }
                    }
                    // A crossfade, as the two clips' ways across each other.
                    let crossfade = clip.transition_in.filter(|way| way.overlap);
                    if let Some(way) = crossfade {
                        let end = view.x((start + way.duration.min(clip.duration)) as f32);
                        let zone = Rectangle::new(
                            Point::new(bounds.x + left, y),
                            Size::new((end - left).max(2.0), LANE_HEIGHT),
                        );
                        let line = Color { a: 0.85, ..Color::WHITE };
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: zone,
                                border: Border { color: line, width: 1.0, radius: 0.0.into() },
                                ..renderer::Quad::default()
                            },
                            Color { a: 0.35, ..Color::BLACK },
                        );
                        // Drawn as steps, finer than can be told apart.
                        let steps = zone.width.clamp(1.0, 160.0).ceil();
                        let (wide, tall) = (zone.width / steps, zone.height / steps);
                        for step in 0..steps as i32 {
                            let (x, down) = (zone.x + step as f32 * wide, step as f32 * tall);
                            for top in [zone.y + down, zone.y + zone.height - down - tall] {
                                renderer.fill_quad(
                                    renderer::Quad {
                                        bounds: Rectangle::new(
                                            Point::new(x, top),
                                            Size::new(wide.max(1.0), tall.max(1.0)),
                                        ),
                                        ..renderer::Quad::default()
                                    },
                                    line,
                                );
                            }
                        }
                    }
                    // Any other way in, and its way out, as light bands over the frames they take.
                    let coming = way_in.filter(|way| !way.overlap).map(|way| {
                        (left, view.x((start + way.duration) as f32))
                    });
                    let going = way_out.map(|way| {
                        // As far as the clip is drawn, a pixel short of its end.
                        let end = left + width;
                        (view.x((start + clip.duration - way.duration) as f32).min(end - 2.0).max(left), end)
                    });
                    for (from, to) in coming.into_iter().chain(going) {
                        let band = Rectangle::new(
                            Point::new(bounds.x + from, y),
                            Size::new((to - from).max(2.0), TRANSITION_BAND),
                        );
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: band,
                                ..renderer::Quad::default()
                            },
                            Color {
                                a: 0.55,
                                ..Color::WHITE
                            },
                        );
                    }
                    // Its keyframes, as small marks along its bottom.
                    for at in {
                        // Every kind of keyframe the clip has, each frame once.
                        let mut times = clip.keyframes.times();
                        times.extend(clip.style_keys.times());
                        times.extend(clip.grade_keys.times());
                        times.extend(clip.volume_keys.times());
                        times.extend(clip.animation_keys.times());
                        times.sort_unstable();
                        times.dedup();
                        times
                    } {
                        let frame = start + clip.offset_of(at);
                        if !(start..start + clip.duration).contains(&frame) {
                            continue;
                        }
                        let x = bounds.x + view.x(frame as f32);
                        let top = y + LANE_HEIGHT - KEYFRAME_MARK - 3.0;
                        let mark = Rectangle::new(
                            Point::new(x - KEYFRAME_MARK / 2.0, top),
                            Size::new(KEYFRAME_MARK, KEYFRAME_MARK),
                        );
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: mark,
                                border: Border {
                                    color: Color::BLACK,
                                    width: 1.0,
                                    radius: 1.0.into(),
                                },
                                ..renderer::Quad::default()
                            },
                            Color::WHITE,
                        );
                    }
                }
            }

            if self.shown.duration() == 0 {
                let position = Point::new(
                    bounds.x + MARGIN,
                    bounds.y + RULER_HEIGHT + LANE_GAP + LANE_HEIGHT / 2.0,
                );
                let hint = "Drag media here to start".to_string();
                fill_label(renderer, hint, position, faint, bounds, text::Shaping::Basic);
            }
        });

        // What is held where there is no room for it: over the clips in its way, their names too.
        if !state.ghosts.is_empty() {
            renderer.with_layer(below_ruler, |renderer| {
                for ghost in &state.ghosts {
                    let (left, right) = (view.x(ghost.start as f32), view.x((ghost.start + ghost.duration) as f32));
                    // Counted as shown: a sound brought in may add a track on top.
                    let lane = (self.shown.tracks().len() - 1).saturating_sub(ghost.track);
                    let area = Rectangle::new(
                        Point::new(bounds.x + left, bounds.y + self.lane_top(lane)),
                        Size::new((right - left - 1.0).max(2.0), LANE_HEIGHT),
                    );
                    let Some(visible) = area.intersection(&below_ruler) else {
                        continue;
                    };
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: area,
                            border: Border { color: Color { a: 0.7, ..ink }, width: 2.0, radius: 0.0.into() },
                            ..renderer::Quad::default()
                        },
                        Color { a: 0.65, ..ghost.color },
                    );
                    if visible.width >= GHOST_WORDS_WIDTH {
                        let position = Point::new(visible.x + 8.0, area.y + LANE_HEIGHT * 0.3);
                        let words = "Can't go here".to_string();
                        fill_label(renderer, words, position, Color::WHITE, visible, text::Shaping::Basic);
                    }
                }
            });
        }

        // In a layer of its own, or the clips' names would be drawn over it.
        renderer.with_layer(bounds, |renderer| {
            let block = |renderer: &mut iced::Renderer, x: f32, y: f32, width: f32, height: f32, color: Color| {
                let bounds = Rectangle::new(Point::new(bounds.x + x, bounds.y + y), Size::new(width, height));
                renderer.fill_quad(renderer::Quad { bounds, ..renderer::Quad::default() }, color);
            };
            // The stretches marked: the range, and the pauses found, those to go filled.
            for band in &self.bands {
                let (left, right) = (view.x(band.from as f32).max(0.0), view.x(band.to as f32).min(bounds.width));
                if right <= left {
                    continue;
                }
                let color = match band.goes {
                    None => crate::theme::accent(),
                    Some(_) => palette.danger.base.color,
                };
                let wide = (right - left).max(1.0);
                let (ruler, lanes) = if band.goes == Some(false) { (0.15, 0.0) } else { (0.6, 0.22) };
                block(renderer, left, 0.0, wide, RULER_HEIGHT, Color { a: ruler, ..color });
                block(renderer, left, RULER_HEIGHT, wide, bounds.height - RULER_HEIGHT, Color { a: lanes, ..color });
                if band.goes.is_none() {
                    for x in [left, right - 1.0] {
                        block(renderer, x, 0.0, 1.0, bounds.height, color);
                    }
                }
            }
            // The markers: a flag on the ruler with its name, and a faint line down the lanes.
            for (index, marker) in self.markers.iter().enumerate() {
                let x = view.x(marker.frame as f32).round();
                if !(-200.0..bounds.width + MARKER_FLAG).contains(&x) {
                    continue;
                }
                let top = RULER_HEIGHT - 2.0 * MARKER_FLAG;
                for step in 0..MARKER_FLAG as i32 {
                    // Square above, narrowing to its frame.
                    let half = MARKER_FLAG - step as f32;
                    block(renderer, x - half, top + MARKER_FLAG + step as f32, 2.0 * half, 1.0, MARKER_COLOR);
                }
                block(renderer, x - MARKER_FLAG, top, 2.0 * MARKER_FLAG, MARKER_FLAG, MARKER_COLOR);
                block(renderer, x, RULER_HEIGHT, 1.0, bounds.height - RULER_HEIGHT, Color { a: 0.45, ..MARKER_COLOR });
                let next = self.markers.get(index + 1).map_or(f32::MAX, |next| view.x(next.frame as f32) - MARKER_FLAG);
                let from = x + MARKER_FLAG + 3.0;
                // It goes over the times on the ruler, which would run into it.
                let long = marker.name.chars().count() as f32 * 7.0 + 4.0;
                let room = Rectangle::new(
                    Point::new(bounds.x + from, bounds.y + 1.0),
                    Size::new((next - from).clamp(0.0, long.min(200.0)), RULER_HEIGHT - 2.0),
                );
                if let Some(visible) = room.intersection(&bounds).filter(|_| !marker.name.is_empty()) {
                    block(renderer, from - 2.0, 1.0, room.width + 2.0, room.height, crate::theme::RULER);
                    let at = Point::new(room.x, bounds.y + RULER_HEIGHT / 2.0);
                    fill_label(renderer, marker.name.clone(), at, MARKER_COLOR, visible, text::Shaping::Advanced);
                }
            }
            // The rectangle being drawn to select clips.
            if let Gesture::Marquee { frame, down, to } = state.gesture {
                let from = self.marquee_from(view, frame, down);
                let (left, right) = (from.x.min(to.x), from.x.max(to.x));
                let (top, bottom) = (from.y.min(to.y), from.y.max(to.y));
                let area = Rectangle::new(
                    Point::new(bounds.x + left, bounds.y + top),
                    Size::new(right - left, bottom - top),
                );
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: area,
                        border: Border {
                            color: crate::theme::accent(),
                            width: 1.0,
                            radius: 0.0.into(),
                        },
                        ..renderer::Quad::default()
                    },
                    Color {
                        a: 0.15,
                        ..crate::theme::accent()
                    },
                );
            }
            let mut bar = |frame: i64, width: f32, height: f32, color: Color| {
                let x = (bounds.x + view.x(frame as f32)).round() - (width - PLAYHEAD_WIDTH) / 2.0;
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(Point::new(x, bounds.y), Size::new(width, height)),
                        border: border::rounded(2),
                        ..renderer::Quad::default()
                    },
                    color,
                );
            };
            // Where a dragged edge has lined up with something.
            if let Some(frame) = state.snapped {
                bar(frame, PLAYHEAD_WIDTH, bounds.height, palette.warning.base.color);
            }
            bar(self.playhead, PLAYHEAD_WIDTH, bounds.height, ink);
            bar(self.playhead, PLAYHEAD_HANDLE, RULER_HEIGHT * 0.5, ink);
        });
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        match tree.state.downcast_ref::<State>().gesture {
            Gesture::Trim { .. } | Gesture::Fade { .. } | Gesture::Marker { .. } | Gesture::Range { .. } => return mouse::Interaction::ResizingHorizontally,
            Gesture::Clip { moving: true, .. } => return mouse::Interaction::Grabbing,
            Gesture::Scrub | Gesture::Clip { .. } => return mouse::Interaction::Pointer,
            Gesture::Marquee { .. } => return mouse::Interaction::Crosshair,
            Gesture::None => {}
        }
        let Some(position) = cursor.position_over(bounds) else {
            return mouse::Interaction::None;
        };
        let point = Point::new(position.x - bounds.x, position.y - bounds.y);
        match self.hit(self.view(bounds.width), point) {
            Hit::Grip { .. } | Hit::Fade { .. } => mouse::Interaction::ResizingHorizontally,
            Hit::Body { .. } => mouse::Interaction::Grab,
            Hit::Ruler | Hit::Marker(_) | Hit::Band(_) => mouse::Interaction::Pointer,
            Hit::Empty => mouse::Interaction::Idle,
        }
    }
}

impl<'a, Message: 'a> From<TimelinePanel<'a, Message>> for Element<'a, Message> {
    fn from(panel: TimelinePanel<'a, Message>) -> Self {
        Element::new(panel)
    }
}

/// The colour of clips of a track of this kind that have none of their own.
fn track_color(kind: TrackKind) -> Color {
    match kind {
        TrackKind::Video => crate::theme::VIDEO_CLIP,
        TrackKind::Audio => crate::theme::AUDIO_CLIP,
    }
}

/// The colour of a clip that is told apart from its track's: words, shapes, other projects.
fn own_color(clip: &Clip) -> Option<Color> {
    match &clip.media.title {
        Some(title) if title.plate.is_some() => Some(SHAPE_CLIP),
        Some(_) => Some(TEXT_CLIP),
        None if clip.media.is_inside() => Some(INSIDE_CLIP),
        None => clip.media.is_project().then_some(NESTED_CLIP),
    }
}

/// How far `moving` have to be moved at least, instead of `by`, for all that cover one of
/// `staying` there to be clear of it, later or earlier; None when none does. Both are starts and
/// ends, in order. Others can be in the way there: it is to be asked again.
fn push(moving: &[(i64, i64)], staying: &[(i64, i64)], by: i64, later: bool) -> Option<i64> {
    let (mut one, mut other) = (0, 0);
    let mut needed: Option<i64> = None;
    while let (Some((start, end)), Some((from, to))) = (moving.get(one), staying.get(other)) {
        if end + by <= *from {
            one += 1;
        } else if start + by >= *to {
            other += 1;
        } else {
            // Clear of this one takes this much; clear of all, the most any of them does.
            let clear = if later { to - start } else { from - end };
            needed = Some(needed.map_or(clear, |so_far| if later { so_far.max(clear) } else { so_far.min(clear) }));
            if end + by <= *to {
                one += 1;
            } else {
                other += 1;
            }
        }
    }
    needed
}

/// How hard a drag from `pressed` pushes at `pointer` against the edges at `first` and `last`:
/// 1 on an edge, more past it, below nought for the first; nought clear of both. A press near an
/// edge does not push until it moves towards it.
fn edge_push(pressed: f32, pointer: f32, first: f32, last: f32) -> f32 {
    let before = (first + PAN_ZONE - pointer) / PAN_ZONE;
    let after = (pointer - (last - PAN_ZONE)) / PAN_ZONE;
    if before > 0.0 && pointer < pressed - DRAG_THRESHOLD {
        -before
    } else if after > 0.0 && pointer > pressed + DRAG_THRESHOLD {
        after
    } else {
        0.0
    }
}

/// How tall a peak is drawn, from 0 to 1. Ears hear loudness in steps of ratio, so the bars do
/// too: every halving of the sound takes the same height off, and sound more than
/// [`WAVEFORM_RANGE_DB`] below full scale is not drawn.
fn loudness(peak: f32) -> f32 {
    if peak <= 0.0 {
        return 0.0;
    }
    ((20.0 * peak.log10() + WAVEFORM_RANGE_DB) / WAVEFORM_RANGE_DB).clamp(0.0, 1.0)
}

/// One line of small text, vertically centred on `position` and cut off at `clip`.
fn fill_label(
    renderer: &mut iced::Renderer,
    content: String,
    position: Point,
    color: Color,
    clip: Rectangle,
    shaping: text::Shaping,
) {
    let label = text::Text {
        content,
        bounds: Size::new(f32::INFINITY, crate::theme::text_size(LABEL_SIZE) * 2.0),
        size: Pixels(crate::theme::text_size(LABEL_SIZE)),
        line_height: text::LineHeight::default(),
        font: crate::theme::body_font(),
        align_x: text::Alignment::Left,
        align_y: alignment::Vertical::Center,
        shaping,
        wrapping: text::Wrapping::None,
    };
    renderer.fill_text(label, position, color, clip);
}

/// Frames in a second of timecode: the rate rounded to a whole number.
pub fn timecode_base(rate: Rate) -> i64 {
    (rate.as_f64().round() as i64).max(1)
}

/// Frames between labelled ticks: the smallest round amount that leaves the labels room.
fn tick_step(scale: f32, rate: Rate) -> i64 {
    const FRAMES: [i64; 4] = [1, 2, 5, 10];
    const SECONDS: [i64; 13] = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600];
    let base = timecode_base(rate);
    FRAMES
        .into_iter()
        .filter(|frames| *frames < base)
        .chain(SECONDS.into_iter().map(|seconds| seconds * base))
        .find(|step| *step as f32 * scale >= MIN_LABEL_GAP)
        .unwrap_or(SECONDS[SECONDS.len() - 1] * base)
}

/// The time at `frame` as the ruler writes it; frames only show when ticks are closer than a
/// second, hours only once there are any.
fn tick_label(frame: i64, step: i64, rate: Rate) -> String {
    let base = timecode_base(rate);
    let seconds = frame / base;
    let mut label = if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    };
    if step < base {
        label.push_str(&format!(":{:02}", frame % base));
    }
    label
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use cannotcut_timeline::{Media, NewClip};

    use super::*;

    const RATE: Rate = Rate::new(30, 1);
    /// One pixel per frame, frame zero at the left edge: pixels and frames read the same.
    const PLAIN: View = View {
        scale: 1.0,
        start: 0.0,
    };

    /// A main track with clips of 100, 200 and 300 frames, and above it a track with a clip of
    /// 50 frames starting at frame 400. The ids are returned in that order.
    fn project() -> (Timeline, [ClipId; 4]) {
        let media = Arc::new(Media::from_path(Path::new("/clips/a.mp4"), RATE, 1000));
        let clip = |source_start, duration| NewClip {
            name: "a".to_string(),
            media: media.clone(),
            source_start,
            duration,
        };
        let mut timeline = Timeline::new("test", RATE);
        let add_track = Edit::AddTrack {
            index: 1,
            kind: TrackKind::Video,
            name: "Overlay".to_string(),
        };
        timeline.apply(&add_track).unwrap();
        let mut place = |track, at, clip, mode| {
            let edit = Edit::Place {
                track,
                at,
                clip,
                mode,
            };
            timeline.apply(&edit).unwrap().unwrap()
        };
        let ids = [
            place(MAIN_TRACK, 0, clip(100, 100), Placement::Insert),
            place(MAIN_TRACK, 100, clip(0, 200), Placement::Insert),
            place(MAIN_TRACK, 300, clip(0, 300), Placement::Insert),
            place(1, 400, clip(0, 50), Placement::Overwrite),
        ];
        (timeline, ids)
    }

    static NO_WAVEFORMS: std::sync::LazyLock<Waveforms> = std::sync::LazyLock::new(HashMap::new);

    fn panel(timeline: &Timeline, playhead: i64) -> TimelinePanel<'_, ()> {
        timeline_panel(timeline, timeline, playhead, Some(PLAIN), &[], &NO_WAVEFORMS, |_| ())
    }

    /// The height of the middle of a track's lane.
    fn lane_y(timeline: &Timeline, track: usize) -> f32 {
        let lane = (timeline.tracks().len() - 1 - track) as f32;
        RULER_HEIGHT + LANE_GAP + lane * (LANE_HEIGHT + LANE_GAP) + LANE_HEIGHT / 2.0
    }

    #[test]
    fn scrolled_down_the_lanes_in_sight_are_the_lower_tracks() {
        let (timeline, ids) = project();
        // Room for one lane: the top track (the overlay) is in it until scrolled past.
        let height = RULER_HEIGHT + LANE_GAP + LANE_STEP + NEW_TRACK_HEIGHT;
        assert_eq!(most_scrolled(2, height), LANE_STEP);
        assert_eq!(most_scrolled(1, height), 0.0);
        let top_lane = RULER_HEIGHT + LANE_GAP + LANE_HEIGHT / 2.0;
        let unscrolled = panel(&timeline, 0).height(height);
        assert_eq!(unscrolled.track_at(top_lane), Some(1));
        let scrolled = panel(&timeline, 0).height(height).scrolled(LANE_STEP);
        assert_eq!(scrolled.track_at(top_lane), Some(MAIN_TRACK));
        assert!(scrolled.hit(PLAIN, Point::new(50.0, top_lane)) == Hit::Body { id: ids[0], start: 0 });
        // Scrolled further than there is to scroll counts as all the way.
        let too_far = panel(&timeline, 0).height(height).scrolled(9.0 * LANE_STEP);
        assert_eq!(too_far.track_at(top_lane), Some(MAIN_TRACK));
        // Part of the way: some of both lanes, and none of either over the ruler.
        let part = panel(&timeline, 0).height(height).scrolled(LANE_STEP / 2.0);
        assert_eq!(part.track_at(RULER_HEIGHT + 4.0), Some(1));
        assert_eq!(part.track_at(height - NEW_TRACK_HEIGHT - 4.0), Some(MAIN_TRACK));
        assert_eq!(part.track_at(RULER_HEIGHT - 1.0), None);
    }

    #[test]
    fn the_wheel_scrolls_a_lane_a_notch_and_a_touchpad_by_how_far_it_went() {
        let lines = |x, y| wheel_down(mouse::ScrollDelta::Lines { x, y });
        // Turned towards the user, the wheel goes down the tracks.
        assert_eq!(lines(0.0, -1.0), LANE_STEP);
        assert_eq!(lines(0.0, 3.0), -3.0 * LANE_STEP);
        // Shift may turn it into scrolling across.
        assert_eq!(lines(-1.0, 0.0), LANE_STEP);
        assert_eq!(wheel_down(mouse::ScrollDelta::Pixels { x: 0.0, y: -7.0 }), 7.0);
    }

    #[test]
    fn fitting_shows_the_whole_timeline_between_the_margins() {
        let view = View::fit(600, RATE, 1024.0);
        assert!((view.x(0.0) - MARGIN).abs() < 0.01);
        assert!((view.x(600.0) - (1024.0 - MARGIN)).abs() < 0.01);
        // An empty timeline shows ten seconds.
        let empty = View::fit(0, RATE, 1024.0);
        assert!((empty.x(300.0) - (1024.0 - MARGIN)).abs() < 0.01);
    }

    #[test]
    fn zooming_keeps_the_frame_under_the_cursor() {
        let view = View::fit(600, RATE, 1024.0);
        let under_cursor = view.frame(400.0);
        let zoomed = view.zoomed(ZOOM_STEP, 400.0);
        assert!(zoomed.scale > view.scale);
        assert!((zoomed.frame(400.0) - under_cursor).abs() < 0.01);
        assert_eq!(view.zoomed(1e9, 400.0).scale, MAX_SCALE);
    }

    #[test]
    fn the_timeline_cannot_be_scrolled_out_of_sight() {
        let view = View {
            scale: 4.0,
            start: 0.0,
        };
        let before = View { start: -500.0, ..view }.clamped(600, 1000.0);
        assert_eq!(before.x(0.0), MARGIN);
        let after = View { start: 5000.0, ..view }.clamped(600, 1000.0);
        assert_eq!(after.x(600.0), 500.0);
    }

    #[test]
    fn ruler_ticks_are_round_and_readable() {
        // Far out: minutes. Close in: single frames.
        assert_eq!(tick_step(0.05, RATE), 60 * 30);
        assert_eq!(tick_step(3.0, RATE), 30);
        assert_eq!(tick_step(40.0, RATE), 5);
        assert_eq!(tick_step(1e-9, RATE), 3600 * 30);
        assert_eq!(tick_label(30 * 75, 30, RATE), "01:15");
        assert_eq!(tick_label(30 * 75 + 7, 5, RATE), "01:15:07");
        assert_eq!(tick_label(30 * 3725, 1800, RATE), "1:02:05");
        // 29.97 counts thirty frames to the second, as timecode does.
        assert_eq!(timecode_base(Rate::new(30000, 1001)), 30);
    }

    #[test]
    fn a_point_is_on_a_clips_body_its_edges_or_nothing() {
        let (timeline, [first, second, _, overlay]) = project();
        let panel = panel(&timeline, 0);
        let (main, upper) = (lane_y(&timeline, MAIN_TRACK), lane_y(&timeline, 1));
        let at = |x, y| panel.hit(PLAIN, Point::new(x, y));
        assert!(at(50.0, main) == Hit::Body { id: first, start: 0 });
        assert!(at(2.0, main) == Hit::Grip { id: first, edge: Edge::Start });
        assert!(at(98.0, main) == Hit::Grip { id: first, edge: Edge::End });
        assert!(at(101.0, main) == Hit::Grip { id: second, edge: Edge::Start });
        assert!(at(420.0, upper) == Hit::Body { id: overlay, start: 400 });
        assert!(at(200.0, upper) == Hit::Empty);
        assert!(at(200.0, RULER_HEIGHT / 2.0) == Hit::Ruler);
        assert!(at(200.0, PANEL_HEIGHT - 2.0) == Hit::Empty);
    }

    #[test]
    fn a_rectangle_selects_the_clips_it_touches() {
        let (timeline, [first, second, _, overlay]) = project();
        let panel = panel(&timeline, 0);
        let (main, upper) = (lane_y(&timeline, MAIN_TRACK), lane_y(&timeline, 1));
        let rectangle = |x0, y0, x1, y1| {
            panel.clips_in(PLAIN, Point::new(x0, y0), Point::new(x1, y1))
        };
        // Across the main track only, drawn either way.
        assert_eq!(rectangle(50.0, main, 150.0, main), vec![first, second]);
        assert_eq!(rectangle(150.0, main, 50.0, main), vec![first, second]);
        // Down over both tracks.
        let both = rectangle(410.0, upper, 430.0, main);
        assert!(both.contains(&overlay) && both.len() == 2);
        // Over nothing: below the tracks.
        assert!(rectangle(10.0, PANEL_HEIGHT - 4.0, 900.0, PANEL_HEIGHT - 2.0).is_empty());
    }

    #[test]
    fn trimming_on_the_main_track_ripples_and_stops_at_the_medias_ends() {
        let (timeline, [first, second, ..]) = project();
        let panel = panel(&timeline, 0);
        let trim = |clip, edge, distance| panel.trim(PLAIN, clip, edge, distance).0;
        assert_eq!(
            trim(second, Edge::End, -40.0),
            Some(Edit::Trim {
                clip: second,
                edge: Edge::End,
                frames: -40,
                ripple: true
            })
        );
        // The first clip starts a hundred frames into its media: its start can go back that far
        // and no further, and forward until one frame is left.
        let frames = |edit| match edit {
            Some(Edit::Trim { frames, .. }) => frames,
            _ => 0,
        };
        assert_eq!(frames(trim(first, Edge::Start, -500.0)), -100);
        assert_eq!(frames(trim(first, Edge::Start, 500.0)), 99);
        // Back where it started is no edit.
        assert_eq!(trim(first, Edge::End, 0.3), None);
    }

    #[test]
    fn a_trimmed_edge_jumps_to_the_playhead_and_to_other_tracks_edges() {
        let (timeline, [.., third, overlay]) = project();
        // The third clip ends at 600; the overlay runs from 400 to 450 and the playhead is at
        // 520.
        let panel = panel(&timeline, 520);
        let (edit, snapped) = panel.trim(PLAIN, third, Edge::End, -75.0);
        assert_eq!(snapped, Some(520));
        assert!(matches!(edit, Some(Edit::Trim { frames: -80, .. })));
        let (edit, snapped) = panel.trim(PLAIN, third, Edge::End, -155.0);
        assert_eq!(snapped, Some(450));
        assert!(matches!(edit, Some(Edit::Trim { frames: -150, .. })));
        // Too far from anything: it goes where it is dragged.
        let (edit, snapped) = panel.trim(PLAIN, third, Edge::End, -30.0);
        assert_eq!(snapped, None);
        assert!(matches!(edit, Some(Edit::Trim { frames: -30, .. })));
        // On a free track the neighbours stay put, and the start snaps too.
        let (edit, snapped) = panel.trim(PLAIN, overlay, Edge::End, 73.0);
        assert_eq!(snapped, Some(520));
        assert!(matches!(edit, Some(Edit::Trim { frames: 70, ripple: false, .. })));
    }

    #[test]
    fn clips_dragged_along_the_main_track_change_places() {
        let (timeline, [first, second, third, _]) = project();
        let panel = panel(&timeline, 0);
        let main = lane_y(&timeline, MAIN_TRACK);
        // Held 10 frames in and dragged so that it would start at 290: with the first clip
        // gone the others close up to 0..200 and 200..500, and 200 is the nearest border.
        let (edit, _) = panel.relocate(PLAIN, first, 10.0, Point::new(300.0, main));
        let Some(edit) = edit else {
            panic!("the drag should move the clip");
        };
        let mut moved = timeline.clone();
        moved.apply(&edit).unwrap();
        let main_track = moved.track(MAIN_TRACK).unwrap();
        let order: Vec<ClipId> = main_track.clips().map(|(_, clip)| clip.id).collect();
        assert_eq!(order, [second, first, third]);
        assert_eq!(moved.duration(), timeline.duration());

        // A small drag leaves it where it is: no edit. Pushed on, it goes into the next clip.
        assert_eq!(panel.relocate(PLAIN, first, 10.0, Point::new(34.0, main)).0, None);
        let (edit, _) = panel.relocate(PLAIN, first, 10.0, Point::new(50.0, main));
        assert!(matches!(edit, Some(Edit::Cross { after: 14, .. })));
    }

    #[test]
    fn nudging_a_clip_on_the_main_track_leaves_a_gap_before_it_alone() {
        // A project from elsewhere: 100 frames, a gap of 50, then another 100.
        let media = Arc::new(Media::from_path(Path::new("/clips/a.mp4"), RATE, 1000));
        let mut timeline = Timeline::new("test", RATE);
        let mut place = |at| {
            let edit = Edit::Place {
                track: MAIN_TRACK,
                at,
                clip: NewClip {
                    name: "a".to_string(),
                    media: media.clone(),
                    source_start: 0,
                    duration: 100,
                },
                mode: Placement::Overwrite,
            };
            timeline.apply(&edit).unwrap().unwrap()
        };
        let (first, second) = (place(0), place(150));
        let panel = panel(&timeline, 0);
        let main = lane_y(&timeline, MAIN_TRACK);

        // A click that slips a few pixels, or a short drag either way: nothing changes.
        for x in [195.0, 200.0, 207.0, 140.0, 400.0] {
            let (edit, _) = panel.relocate(PLAIN, second, 50.0, Point::new(x, main));
            assert_eq!(edit, None, "dragged to {x}");
        }
        // Dragged in front of the other clip, they change places.
        let (edit, _) = panel.relocate(PLAIN, second, 50.0, Point::new(60.0, main));
        let mut moved = timeline.clone();
        moved.apply(&edit.unwrap()).unwrap();
        let order: Vec<ClipId> = moved
            .track(MAIN_TRACK)
            .unwrap()
            .clips()
            .map(|(_, clip)| clip.id)
            .collect();
        assert_eq!(order, [second, first]);
    }

    #[test]
    fn clips_dragged_to_a_free_track_keep_clear_of_the_clips_there() {
        let (timeline, [first, _, _, overlay]) = project();
        let panel = panel(&timeline, 0);
        let upper = lane_y(&timeline, 1);
        // The first clip, 100 frames, dropped so that it would cover some of the overlay at
        // 400..450: it lands right before it instead, and the main track closes up.
        let (edit, _) = panel.relocate(PLAIN, first, 0.0, Point::new(320.0, upper));
        let mut moved = timeline.clone();
        moved.apply(&edit.unwrap()).unwrap();
        let (track, _, start) = moved.clip(first).unwrap();
        assert_eq!((track, start), (1, 300));
        assert_eq!(moved.clip(overlay).unwrap().2, 400);
        assert_eq!(moved.track(MAIN_TRACK).unwrap().duration(), 500);

        // Dragged along its own free track, the overlay snaps to the cut at 300 below it.
        let (edit, snapped) = panel.relocate(PLAIN, overlay, 0.0, Point::new(304.0, upper));
        assert_eq!(snapped, Some(300));
        assert!(matches!(edit, Some(Edit::Move { at: 300, ripple: false, .. })));
    }

    #[test]
    fn the_zoom_slider_goes_from_all_in_sight_to_as_far_as_the_wheel_does() {
        let (timeline, _) = project();
        let width = 800.0;
        assert_eq!(zoom_level(None, &timeline, width), 0.0);
        assert_eq!(at_zoom_level(0.0, Some(PLAIN), &timeline, 0, width), None);
        let mut view = None;
        for level in [0.25, 0.5, 1.0, 0.7] {
            let before = view.unwrap_or_else(|| View::fit(timeline.duration(), timeline.rate(), width));
            view = at_zoom_level(level, view, &timeline, 300, width);
            assert!((zoom_level(view, &timeline, width) - level).abs() < 0.001);
            // The playhead stays where it is.
            assert!((view.unwrap().x(300.0) - before.x(300.0)).abs() < 0.5);
        }
        assert_eq!(at_zoom_level(1.0, None, &timeline, 0, width).unwrap().scale.round(), MAX_SCALE);
    }

    #[test]
    fn clips_pushed_together_hold_then_crossfade() {
        // One pixel a frame. The second clip, 200 long from 100, held at its frame 50.
        let (timeline, ids) = project();
        for magnetic in [true, false] {
            let mut timeline = timeline.clone();
            timeline.apply(&Edit::SetMagnetic { track: MAIN_TRACK, magnetic }).unwrap();
            let at = |x: f32| {
                let point = Point::new(x, lane_y(&timeline, MAIN_TRACK));
                panel(&timeline, 0).relocate(PLAIN, ids[1], 50.0, point).0
            };
            let crossed = |edit: Option<Edit>| match edit {
                Some(Edit::Cross { before, after, .. }) => (before, after),
                _ => (0, 0),
            };
            // It holds at first, either way, then follows.
            assert_eq!(crossed(at(150.0 - CROSS_RESISTANCE)), (0, 0));
            assert_eq!(crossed(at(150.0 - CROSS_RESISTANCE - 10.0)), (10, 0));
            assert_eq!(crossed(at(150.0 + CROSS_RESISTANCE + 10.0)), (0, 10));
            // A crossfade there already gives at once, and comes apart when pulled out.
            timeline.apply(&at(150.0 - CROSS_RESISTANCE - 20.0).unwrap()).unwrap();
            let start = timeline.clip(ids[1]).unwrap().2;
            assert_eq!(start, 80);
            let at = |x: f32| {
                let point = Point::new(x, lane_y(&timeline, MAIN_TRACK));
                panel(&timeline, 0).relocate(PLAIN, ids[1], 50.0, point).0
            };
            assert_eq!(at(130.0).filter(|_| !magnetic), None);
            assert_eq!(crossed(at(125.0)), (25, 0));
            assert!(matches!(at(152.0), Some(Edit::Move { at: 100 | 102, .. })));
        }
    }

    #[test]
    fn a_transition_dropped_goes_on_the_crossfade_or_cut_there() {
        let (mut timeline, ids) = project();
        let cross = Edit::Cross { clip: ids[1], track: 0, at: 100, ripple: true, before: 40, after: 0 };
        timeline.apply(&cross).unwrap();
        let recipe = Recipe { blur: 0.5, ..Recipe::DISSOLVE };
        let drop = |x: f32| {
            let point = Point::new(x, lane_y(&timeline, MAIN_TRACK));
            match panel(&timeline, 0).dress(PLAIN, recipe, point) {
                Some(Edit::SetTransition { clip, edge: Edge::Start, transition: Some(way) }) => {
                    (clip, way.duration, way.overlap)
                }
                other => panic!("{other:?}"),
            }
        };
        // Anywhere on the crossfade (60 to 100) it is changed, as long as it was.
        assert_eq!(drop(80.0), (ids[1], 40, true));
        assert_eq!(drop(55.0), (ids[1], 40, true));
        // Near the next cut (260), on it; elsewhere on a clip, on its nearer cut.
        assert_eq!(drop(255.0), (ids[2], 15, false));
        assert_eq!(drop(220.0), (ids[2], 15, false));
        assert_eq!(drop(300.0), (ids[2], 15, false));
    }

    #[test]
    fn a_transition_dropped_on_a_free_end_is_a_way_out() {
        let (mut timeline, ids) = project();
        let drop = |timeline: &Timeline, track: usize, x: f32| {
            match panel(timeline, 0).dress(PLAIN, Recipe::DISSOLVE, Point::new(x, lane_y(timeline, track))) {
                Some(Edit::SetTransition { clip, edge, transition: Some(way) }) => (clip, edge, way.duration),
                other => panic!("{other:?}"),
            }
        };
        // A clip on its own (400 to 450), and the last of the main track (300 to 600).
        assert_eq!(drop(&timeline, 1, 440.0), (ids[3], Edge::End, 15));
        assert_eq!(drop(&timeline, 1, 405.0), (ids[3], Edge::Start, 15));
        assert_eq!(drop(&timeline, MAIN_TRACK, 590.0), (ids[2], Edge::End, 15));
        // One followed straight on takes it into the next, as before.
        assert_eq!(drop(&timeline, MAIN_TRACK, 290.0), (ids[2], Edge::Start, 15));
        // Another look keeps its length; on a long way in, that is changed.
        let set = |edge, duration| Edit::SetTransition {
            clip: ids[3],
            edge,
            transition: Some(Transition { recipe: Recipe { blur: 0.5, ..Recipe::DISSOLVE }, duration, overlap: false }),
        };
        timeline.apply(&set(Edge::End, 8)).unwrap();
        assert_eq!(drop(&timeline, 1, 440.0), (ids[3], Edge::End, 8));
        timeline.apply(&set(Edge::Start, 38)).unwrap();
        assert_eq!(drop(&timeline, 1, 430.0), (ids[3], Edge::Start, 38));
    }

    #[test]
    fn a_drag_pushes_at_the_edges_and_only_towards_them() {
        let push = |pressed, pointer| edge_push(pressed, pointer, 0.0, 800.0);
        assert_eq!(push(400.0, 500.0), 0.0);
        assert_eq!(push(400.0, 800.0), 1.0);
        assert_eq!(push(400.0, 0.0), -1.0);
        assert!(push(400.0, 790.0) < 1.0 && push(400.0, 860.0) > 2.0);
        // Pressed near an edge: nothing until it goes on towards it, nor on its way back in.
        assert_eq!(push(795.0, 796.0), 0.0);
        assert_eq!(push(795.0, 785.0), 0.0);
        assert!(push(785.0, 798.0) > 0.0);
    }

    #[test]
    fn a_rectangle_keeps_its_start_as_the_timeline_pans() {
        let (timeline, _) = project();
        let height = RULER_HEIGHT + LANE_GAP + LANE_STEP;
        let still = panel(&timeline, 0).height(height);
        let (frame, down) = (PLAIN.frame(120.0), 40.0);
        assert_eq!(still.marquee_from(PLAIN, frame, down), Point::new(120.0, 40.0));
        let scrolled = panel(&timeline, 0).height(height).scrolled(10.0);
        let panned = View { start: 70.0, ..PLAIN };
        assert_eq!(scrolled.marquee_from(panned, frame, down), Point::new(50.0, 30.0));
    }

    #[test]
    fn clips_together_find_the_nearest_place_clear_of_others() {
        let moving = [(0, 10), (20, 30), (40, 50)];
        let staying = [(15, 18), (60, 70), (75, 80), (100, 130)];
        let clear = |by: i64, later: bool| {
            let mut at = by;
            while let Some(on) = push(&moving, &staying, at, later) {
                assert!(if later { on > at } else { on < at });
                at = on;
            }
            at
        };
        let covers = |by: i64| {
            moving.iter().any(|(start, end)| staying.iter().any(|(from, to)| start + by < *to && end + by > *from))
        };
        // Each is the first there is that way, as found by trying them all.
        for by in -60..150 {
            assert_eq!(clear(by, true), (by..).find(|by| !covers(*by)).unwrap(), "later from {by}");
            assert_eq!(clear(by, false), (-200..=by).rev().find(|by| !covers(*by)).unwrap(), "earlier from {by}");
        }
    }

    #[test]
    fn a_clip_with_no_room_where_it_is_held_leaves_a_ghost_there() {
        let (mut timeline, ids) = project();
        // Above the overlay's clip at 400 to 450, others: too close for 100 frames between.
        let media = Arc::new(Media::from_path(Path::new("/clips/a.mp4"), RATE, 1000));
        for at in [500, 580, 660] {
            let clip = NewClip { name: "b".into(), media: media.clone(), source_start: 0, duration: 30 };
            timeline.apply(&Edit::Place { track: 1, at, clip, mode: Placement::Overwrite }).unwrap();
        }
        let held = |x: f32, track: usize| {
            let panel = panel(&timeline, 0);
            let point = Point::new(x, lane_y(&timeline, track));
            let (edit, _) = panel.relocate(PLAIN, ids[0], 0.0, point);
            let ghosts = panel.ghosts(PLAIN, ids[0], 0.0, point, edit.as_ref());
            (edit, ghosts.iter().map(|ghost| (ghost.track, ghost.start, ghost.duration)).collect::<Vec<_>>())
        };
        // Held over them it goes past them all, without crossfading into the last one.
        let (edit, ghosts) = held(560.0, 1);
        assert!(matches!(edit, Some(Edit::Move { track: 1, at: 690, .. })), "{edit:?}");
        assert_eq!(ghosts, [(1, 560, 100)]);
        // Where there is room, or nearly, there is none; nor on a magnetic track.
        assert_eq!(held(200.0, 1).1, []);
        assert_eq!(held(315.0, 1).1, []);
        assert_eq!(held(250.0, MAIN_TRACK).1, []);
    }

    #[test]
    fn selected_clips_are_dragged_together() {
        let (mut timeline, ids) = project();
        timeline.apply(&Edit::SetMagnetic { track: MAIN_TRACK, magnetic: false }).unwrap();
        let shift = |selected: &[ClipId], held: ClipId, to: f32, track: usize| {
            let panel = TimelinePanel { selected, ..panel(&timeline, 0) };
            let point = Point::new(to, lane_y(&timeline, track));
            match panel.relocate_all(PLAIN, held, 0.0, point) {
                (Some(Edit::MoveTogether { by, lanes, .. }), _) => Some((by, lanes)),
                (None, _) => None,
                other => panic!("{other:?}"),
            }
        };
        // The last main clip, from 300, and the one over it, from 400.
        let pair = [ids[2], ids[3]];
        assert_eq!(shift(&pair, ids[2], 360.0, MAIN_TRACK), Some((60, 0)));
        assert_eq!(shift(&pair, ids[3], 520.0, 1), Some((120, 0)));
        // Not over the clip before them, though the upper one has room; nor up, as there is no
        // track for the upper one there.
        assert_eq!(shift(&pair, ids[2], 250.0, MAIN_TRACK), None);
        assert_eq!(shift(&pair, ids[2], 360.0, 1), Some((60, 0)));
        // By themselves, the first two go up, clear of the clip there: 400 to 450.
        let first = [ids[0], ids[1]];
        assert_eq!(shift(&first, ids[0], 40.0, 1), Some((40, 1)));
        assert_eq!(shift(&first, ids[0], 160.0, 1), Some((100, 1)));
        assert_eq!(shift(&first, ids[0], 390.0, 1), Some((450, 1)));
        // Never before the start.
        assert_eq!(shift(&first, ids[1], 20.0, MAIN_TRACK), None);
    }

    #[test]
    fn media_dragged_in_goes_on_a_track_of_its_kind() {
        use std::path::Path;
        let (timeline, _) = project();
        let asset = |sound| {
            Asset::new(Arc::new(Media::from_path(Path::new("C:/new.mp4"), timeline.rate(), 40)), sound)
        };
        let placed = |asset: &Asset, x: f32, track: usize| {
            let point = Point::new(x, lane_y(&timeline, track));
            let edit = panel(&timeline, 0).bring(PLAIN, asset, point).0.unwrap();
            let mut edited = timeline.clone();
            let id = edited.apply(&edit).unwrap().unwrap();
            let (track, clip, start) = edited.clip(id).unwrap();
            assert_eq!(clip.duration, 40);
            (track, start, edited.tracks().len())
        };
        // On the magnetic main track, in at the nearest cut; on a free one, where it is held.
        assert_eq!(placed(&asset(false), 120.0, MAIN_TRACK), (MAIN_TRACK, 100, 2));
        assert_eq!(placed(&asset(false), 200.0, 1), (1, 200, 2));
        // Clear of the clip there, and lined up with what is near.
        assert_eq!(placed(&asset(false), 420.0, 1).0, 1);
        assert_eq!(placed(&asset(false), 103.0, 1), (1, 100, 2));
        // Sound goes on an audio track, a new one here.
        assert_eq!(placed(&asset(true), 200.0, MAIN_TRACK), (2, 200, 3));

        // Held where it cannot go, it leaves a ghost there.
        let ghost = |asset: &Asset, x: f32, y: f32| {
            let (panel, point) = (panel(&timeline, 0), Point::new(x, y));
            let (edit, _) = panel.bring(PLAIN, asset, point);
            let color = track_color(asset.track_kind());
            let ghost = panel.brought_ghost(PLAIN, timeline.rate_with(asset), color, point, edit.as_ref());
            ghost.map(|ghost| (ghost.track, ghost.start, ghost.duration))
        };
        let (main, over) = (lane_y(&timeline, MAIN_TRACK), lane_y(&timeline, 1));
        assert_eq!(ghost(&asset(true), 200.0, main), Some((MAIN_TRACK, 200, 40)));
        assert_eq!(ghost(&asset(false), 200.0, over), None);
        assert_eq!(ghost(&asset(false), 40.0, main), None);
        let long = Asset::new(Arc::new(Media::from_path(Path::new("C:/new.mp4"), timeline.rate(), 100)), false);
        assert_eq!(ghost(&long, 380.0, over), Some((1, 380, 100)));
        // Over no track, there is nowhere to draw it.
        assert_eq!(ghost(&asset(true), 200.0, main + 2.0 * LANE_STEP), None);
    }

    #[test]
    fn a_shape_dragged_in_goes_on_the_track_it_is_let_go_on() {
        let (timeline, _) = project();
        let plate = Plate { width: 0.5, height: 0.3, round: [0.0; 4], hides: None };
        let placed = |x: f32, y: f32| {
            let edit = panel(&timeline, 0).bring_shape(PLAIN, plate, 90, Point::new(x, y)).0.unwrap();
            let mut edited = timeline.clone();
            let id = edited.apply(&edit).unwrap().unwrap();
            let (track, clip, start) = edited.clip(id).unwrap();
            assert_eq!((clip.duration, clip.media.title.as_ref().unwrap().plate), (90, Some(plate)));
            (track, start, edited.tracks().len())
        };
        assert_eq!(placed(200.0, lane_y(&timeline, 1)), (1, 200, 2));
        // Clear of the clip there, from 400 to 450; and in between two on the magnetic one.
        assert_eq!(placed(380.0, lane_y(&timeline, 1)), (1, 310, 2));
        assert_eq!(placed(120.0, lane_y(&timeline, MAIN_TRACK)), (MAIN_TRACK, 100, 2));
        // Below the tracks, where the button would put it.
        assert_eq!(placed(200.0, lane_y(&timeline, MAIN_TRACK) + LANE_STEP), (1, 200, 2));
    }

    /// How long a drag of a thousand clips takes to work out: for a look, not a check.
    #[test]
    #[ignore]
    fn time_a_drag_of_many_clips() {
        let mut timeline = Timeline::new("many", RATE);
        let media = Arc::new(Media::from_path(Path::new("/clips/a.mp4"), RATE, 1000));
        let ids: Vec<ClipId> = (0..1200)
            .map(|at| {
                let clip = NewClip { name: "a".into(), media: media.clone(), source_start: 0, duration: 40 };
                let place = Edit::Place { track: 0, at: at * 50, clip, mode: Placement::Overwrite };
                timeline.apply(&place).unwrap().unwrap()
            })
            .collect();
        timeline.apply(&Edit::SetMagnetic { track: 0, magnetic: false }).unwrap();
        // All but the first and the last thirty, which it runs into.
        let panel = TimelinePanel { selected: &ids[1..1170], ..panel(&timeline, 0) };
        let began = Instant::now();
        for step in 0..20 {
            let point = Point::new(5000.0 + 10.0 * step as f32, lane_y(&timeline, 0));
            panel.relocate_all(PLAIN, ids[100], 0.0, point);
        }
        println!("{:.2} ms each", began.elapsed().as_secs_f64() * 50.0);
    }
}
