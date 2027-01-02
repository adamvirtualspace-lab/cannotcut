//! cannotcut: a timeline of clips that can be rearranged, trimmed, cut and played with their
//! sound, a viewer showing the frame under the playhead, and live latency and memory readouts.

// A release opens as a window alone; a development build keeps its console for what it prints.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod about;
mod appearance;
mod autosave;
mod color_wheel;
mod context_menu;
mod control;
mod copies;
mod dock;
mod fit;
mod film_tools;
mod frame_meter;
mod frame_view;
mod gizmo;
mod grade_widgets;
mod media_panel;
mod motion;
mod number_box;
mod icons;
mod lane_bar;
mod level_meter;
mod panels;
mod placement;
mod title_bar;
mod settings;
mod shape_drop;
mod sound_output;
mod sound_tab;
mod steady_tab;
mod subtitle_panel;
mod theme;
mod timeline_panel;
mod together;
mod viewer;
mod web_search;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use cannotcut_audio::{Player, Status as SoundStatus};
use cannotcut_export::{Event as ExportEvent, Export, Quality, Resolution, draw_title};
use cannotcut_media::{
    ClipInfo, Event, Options, Output, Pixels, Scrubber, Waveform, picture_size,
};
use cannotcut_timeline::{
    Affine, Asset, ClipId, Edge, Edit, EditError, History, Media as TimelineMedia, Nested, NewClip, Placement,
    Framing, Keyframes, Projects, Property, Rate, Reveal, SPEEDS, Shot, Timeline, Plate, Title, TitleFont, TrackKind,
    Recipe, Slot, Style, StyleProperty, TEXT_PROPERTIES, TextAnimation, TextProperty, Transform,
    CANVAS_SIDES, Highlight, MOST_VOLUME, PHOTO_EXTENSIONS, Transition, Vocals, VolumeProperty,
};
use iced::futures::channel::mpsc;
use iced::keyboard::{self, key};
use iced::futures::channel::oneshot;
use iced::widget::{
    Column, Stack, center, column, combo_box, container, image, mouse_area, opaque, pane_grid, pick_list,
    progress_bar, responsive, row, sensor, shader, slider, space, text, text_editor, tooltip,
};
use iced::{
    Center, Color, ContentFit, Element, Fill, Size, Subscription, Task, Theme, time, window,
};
use iced::widget::button::{self};
use iced_runtime::image::{Allocation, allocate};
use color_wheel::Ink;
use context_menu::{context_menu, hold_menu};
use frame_view::FrameView;
use about::{ABOUT_SCROLL, AboutPage};
use dock::Part;
use fit::{Control, Fitted, button_width, fit, text_width};
use icons::{ICON_BUTTON_WIDTH, Icon};
use panels::{DETAILS_WIDTH, DetailsTab, Divider, MEDIA_WIDTH, MediaTab, Side, icon_button,
    labelled, labelled_width, tool_control};
use media_panel::{FileFacts, FolderAction, MediaFacts, MediaLook};
use settings::Settings;
use sound_output::{Outputs, SyncTest};
use film_tools::FilmAction;
use sound_tab::SoundAction;
use steady_tab::SteadyAction;
use subtitle_panel::SubtitleAction;
use theme::{button, ui_text};
use timeline_panel::{
    Action, Carried, LANE_GAP, LANE_HEIGHT, NEW_TRACK_HEIGHT, PANEL_HEIGHT, RULER_HEIGHT, SHAPE_SECONDS, View, Waveforms,
    timecode_base, timeline_panel,
};
use viewer::{Composite, YuvPicture, renderer_probe};

/// Keeps the viewer off the shader path, to try the fallback on a machine with a working GPU.
const CPU_VIEWER_FLAG: &str = "--cpu-viewer";
/// Plays without the sound card, following the system clock.
const NO_SOUND_FLAG: &str = "--no-sound";
/// Milliseconds the sound is heard later than the sound card reports; pictures wait as long.
/// Overrides the delay kept in the settings for the sound output.
const SOUND_DELAY_FLAG: &str = "--sound-delay=";
/// Exports the project to this film as soon as it is open, without asking where.
const EXPORT_FLAG: &str = "--export=";
/// Starts with the playhead on a frame, to look at a spot without touching the mouse.
const PLAYHEAD_FLAG: &str = "--at=";
/// Starts playing once the project is open, to watch it play without touching anything.
const PLAY_FLAG: &str = "--play";
/// Imports a file and adds it to the end of its track; for a project, that puts it in
/// as a clip instead of opening it.
const ADD_FLAG: &str = "--add=";
/// Saves a linked compound clip to this file without asking where.
const COMPOUND_FILE_FLAG: &str = "--compound-file=";
/// A ">" between two names in the path in the header, with the gaps around it.
const PATH_SEPARATOR_WIDTH: f32 = 20.0;
const PATH_SPACING: f32 = 4.0;
const PROJECT_EXTENSION: &str = "otio";
const FILM_EXTENSION: &str = "mp4";
const EXPORT_BAR_WIDTH: f32 = 160.0;
const DIALOG_WIDTH: f32 = 380.0;
/// How long a transition is when first put in.
const TRANSITION_SECONDS: f64 = 0.5;

/// A title as drawn, for the viewer: its words' colour is put in there, emoji bring theirs.
fn words_picture(title: &Title, drawn: cannotcut_export::TitlePicture, field: Option<Vec<f32>>) -> YuvPicture {
    if drawn.colored {
        return YuvPicture::colored_words(drawn, field);
    }
    YuvPicture::words((drawn.width, drawn.height), title.color, drawn.alpha, field)
}

/// Gives words or a shape `color`, `opacity` opaque, or the word being spoken: those that light up.
fn title_inked(title: &mut Title, ink: Ink, color: [u8; 3], opacity: u8) {
    if ink == Ink::Spoken {
        if let Some(highlight) = &mut title.highlight {
            highlight.color = color;
        }
        return;
    }
    let [red, green, blue] = color;
    title.color = [red, green, blue, opacity];
}

/// A clip's way in or out, by the end of it that is at.
pub(crate) fn way_at(clip: &cannotcut_timeline::Clip, edge: Edge) -> Option<Transition> {
    match edge {
        Edge::Start => clip.transition_in,
        Edge::End => clip.transition_out,
    }
}
/// A press on media becomes a drag once the pointer has moved this far.
const ASSET_DRAG_THRESHOLD: f32 = 4.0;
/// Two clicks on the same media within this put it on the timeline.
const ASSET_DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// How long a text clip is when first put in.
const TEXT_SECONDS: f64 = 3.0;

/// Words with their lines ended the same way everywhere: by a line feed alone.
fn plain_lines(words: &str) -> String {
    words.replace("
", "
")
}

/// A speed as the slider shows it: two figures, as 0.25, 1.5 or 12.
fn round_speed(speed: f64) -> f64 {
    let step = if speed < 1.0 { 0.01 } else { 0.05 };
    ((speed / step).round() * step).clamp(*SPEEDS.start(), *SPEEDS.end())
}
/// Titles are drawn as tall as the frame, but no smaller than this (for a frame of unknown or
/// tiny size, at `TITLE_HEIGHT`) and no bigger than the other.
const TITLE_LEAST_HEIGHT: u32 = 360;
const TITLE_HEIGHT: u32 = 1080;
const TITLE_MOST_HEIGHT: u32 = 2160;
/// Titles kept drawn for the viewer.
const DRAWN_TITLES: usize = 8;
/// A panel's own window, as it opens, and the least it is made.
const PANEL_WINDOW_SIZE: Size = Size::new(960.0, 540.0);
const PANEL_WINDOW_LEAST: Size = Size::new(320.0, 240.0);
const DIALOG_LABEL_WIDTH: f32 = 90.0;
const DIALOG_TITLE_SIZE: f32 = 20.0;
const BYTES_PER_MEGABYTE: f64 = 1_000_000.0;
const EXPORT_BAR_HEIGHT: f32 = 8.0;
/// The export's progress bar when the header is short of room.
const EXPORT_BAR_COMPACT_WIDTH: f32 = 60.0;
const EXPORT_SPACING: f32 = 8.0;
/// Between the controls along a row.
const ROW_SPACING: f32 = 12.0;
/// The button that opens a row's menu of the controls with no room in it.
const MENU_WIDTH: f32 = 200.0;
/// The menu while it lists the recent projects, with where each one is.
const RECENT_WIDTH: f32 = 340.0;
/// Between a row and its menu.
const MENU_GAP: f32 = 4.0;
/// The most of the window's height the timeline panel takes, however many tracks there are.
const PANEL_SHARE: f32 = 0.45;
/// Darkens what is behind a dialog, which cannot be used meanwhile.
const DIALOG_BACKDROP: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.45);
/// The small print of the status row.
const STATUS_TEXT_SIZE: f32 = 13.0;
const MEMORY_REFRESH: Duration = Duration::from_secs(1);
/// How long the viewer's size has to hold still before pictures are made for it. While a window
/// edge is being dragged the picture on screen is stretched instead, which costs nothing.
const RESIZE_SETTLE: Duration = Duration::from_millis(150);
const RESIZE_POLL: Duration = Duration::from_millis(50);
/// What the import dialog shows at first; "All files" there lets anything else FFmpeg reads in.
const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "m4v", "avi", "ts", "mts", "m2ts", "mpg", "mpeg", "vob", "wmv",
    "asf", "flv", "f4v", "3gp", "3g2", "ogv", "mxf", "dv",
];
const SOUND_EXTENSIONS: &[&str] = &[
    "mp3", "wav", "m4a", "aac", "flac", "ogg", "oga", "opus", "wma", "aif", "aiff", "aifc", "mp2",
    "m4b", "mka", "ac3", "eac3", "dts", "amr", "ape", "wv", "tta", "caf", "au", "w64",
];
const BYTES_PER_MB: usize = 1024 * 1024;
/// Media files kept open at once, so going back and forth across a cut stays quick without every
/// file of the project staying in memory. Those off screen rest after a moment, keeping only a
/// few pictures; the decoder and the rest of the cache are for those at work.
const MAX_OPEN_SOURCES: usize = 4;
const SOURCE_CACHE_BYTES: usize = 96 * BYTES_PER_MB;
/// How long before playback reaches a cut the decoder for the clip after it is got ready.
const WARM_UP_SECONDS: f64 = 2.0;
/// One decoder carries on across a cut when the frames either side of it are this close in the
/// same file, as after a clip was split.
const CARRY_ON_FRAMES: u64 = 2;
/// While playing, frames are asked for this long before they are due, so that each is on hand
/// when its moment comes and goes on screen then, neither early nor late.
const LEAD_SECONDS: f64 = 0.06;
/// How many requests made while playing are remembered, to tell which frame a picture is of.
const REMEMBERED_REQUESTS: usize = 16;
/// How strongly each display tick's time pulls the steady tick times towards it.
const TICK_PULL: f64 = 0.05;
/// Tick intervals the display's pace is first worked out from. A single one can be far out: a
/// tick can come early, or the app can miss one.
const PACE_SAMPLES: usize = 8;
/// A frame start this close to a display tick, as a share of a frame (about a millisecond at
/// 30 fps), could fall either side of it from one tick to the next.
const NEAR_TICK: f64 = 0.03;
/// How far such a frame start is moved away from the tick, as a share of a frame.
const TICK_NUDGE: f64 = 0.1;
/// How long playing waits for the sound card to start before following the system clock.
const SOUND_START_LIMIT: Duration = Duration::from_secs(1);
/// Either side of the play button, to set it apart from the frame steps.
const PLAY_MARGIN: f32 = 4.0;
/// Peaks a second in a waveform: enough to see words and beats.
const WAVEFORM_RATE: u32 = 100;
/// How far the volume's slider goes; a typed number, or matching loudness, can go further.
const MAX_VOLUME: f32 = 4.0;
/// How far a whole track's slider goes, so that as it is sits in the middle.
const MAX_TRACK_VOLUME: f32 = 2.0;
const TRACK_VOLUME_WIDTH: f32 = 170.0;
/// How long a file that would not open is left before it is tried again.
const OPEN_AGAIN: Duration = Duration::from_secs(4);
/// Wide enough for "200%", so the slider beside it stays put.
const VOLUME_LABEL_WIDTH: f32 = 44.0;
const VOLUME_SPACING: f32 = 8.0;
/// The track buttons left of the timeline panel.
const TRACK_BUTTONS_WIDTH: f32 = 4.0 * ICON_BUTTON_WIDTH + 3.0 * HEADER_SPACING + 8.0;
/// The column they are in, with the handles that move tracks before them.
const HEADER_WIDTH: f32 = lane_bar::TRACK_GRIP_WIDTH + TRACK_BUTTONS_WIDTH;
/// Between the buttons beside a lane.
const HEADER_SPACING: f32 = 4.0;
/// The rate of a project until its first clip sets it.
const EMPTY_PROJECT_RATE: Rate = Rate::new(30, 1);

fn main() -> iced::Result {
    // Windows of its own: the main one, opened at the start, and one for each panel taken out
    // of it.
    // The fonts chosen are known before the first word is drawn.
    theme::set_look(settings::Settings::load().look);
    let app = theme::FONTS
        .into_iter()
        .fold(iced::daemon(App::boot, App::update, App::view), |app, font| app.font(font));
    app.default_font(theme::body_font())
        .title(App::title)
        .subscription(App::subscription)
        .theme(|_: &App, _| theme::theme())
        .scale_factor(|_: &App, _| theme::ui_scale())
        .run()
}

/// The main window: maximized, as an editor wants every pixel; the size is what "restore" goes
/// back to, and fits a laptop screen.
fn main_window_settings() -> window::Settings {
    window::Settings {
        size: Size::new(1280.0, 720.0),
        maximized: true,
        min_size: Some(Size::new(640.0, 480.0)),
        // Closing asks first while there are unsaved changes.
        exit_on_close_request: false,
        ..own_title_bar()
    }
}

/// A window with no title bar from the system: the app draws its own, in its own colours, with
/// the buttons to minimise, maximise and close it. It keeps the system's shadow round it.
fn own_title_bar() -> window::Settings {
    window::Settings {
        decorations: false,
        #[cfg(windows)]
        platform_specific: window::settings::PlatformSpecific {
            undecorated_shadow: true,
            ..Default::default()
        },
        icon: window_icon(),
        ..window::Settings::default()
    }
}

/// The app's icon, for the taskbar and Alt+Tab: drawn by `assets/make_icon.py`.
fn window_icon() -> Option<window::Icon> {
    const SIDE: u32 = 64;
    let pixels = include_bytes!("../assets/window-icon.rgba");
    window::icon::from_rgba(pixels.to_vec(), SIDE, SIDE).ok()
}

/// A window for a panel taken out of the main one, to put on another screen.
fn panel_window_settings() -> window::Settings {
    window::Settings {
        size: PANEL_WINDOW_SIZE,
        min_size: Some(PANEL_WINDOW_LEAST),
        // Closing puts the panel back.
        exit_on_close_request: false,
        ..own_title_bar()
    }
}

/// A docked side panel closing or opening: the gap beside it glides to the window's edge, or
/// back from it. A closing panel leaves the dock once there.
struct PanelMotion {
    side: Side,
    hiding: bool,
    /// The split with the panel on one side, its ratio while the panel is open, and its ratio
    /// with the panel shut (0 or 1, as the panel is on its first side or its second).
    split: pane_grid::Split,
    open: f32,
    shut: f32,
    /// How far along, 0 to 1.
    progress: motion::Tween,
}

/// Where a panel window being moved by its title bar would go if let go now.
#[derive(Clone, Copy, Debug)]
enum DropTarget {
    /// Beside a docked panel of the main window, on this side of it.
    Pane(pane_grid::Pane, pane_grid::Edge),
    /// The main window, too narrow to dock in: back where it came from.
    Main,
    /// Into another panel's own window, as a tab.
    Window(window::Id),
}

/// A panel window being moved by its title bar.
#[derive(Clone, Copy, Debug)]
struct MovingAway {
    window: window::Id,
    /// Where on the window it was taken hold of, from its corner.
    grab: iced::Point,
}

/// What is open over the window, to tell when something new opens and should ease in.
#[derive(Clone, Copy, PartialEq)]
struct Overlays {
    menu: Option<Bar>,
    drawer: Option<Side>,
    /// Which dialog, by a number of its own.
    dialog: Option<u8>,
}

/// A panel in a window of its own.
struct Away {
    window: window::Id,
    /// The panel shown.
    part: Part,
    /// Where it goes back to in the main window.
    back: dock::Back,
    /// Other panels dropped into this window, shown as tabs beside it, and where each goes back
    /// to.
    tabs: Vec<(Part, dock::Back)>,
    full_screen: bool,
    /// Taken out only to fill the screen: it goes back in the main window after.
    visiting: bool,
    /// Where its window is on the screens, as last seen.
    placement: Option<placement::Placement>,
}

#[derive(Clone)]
enum Message {
    /// A request from another program, such as an AI agent (see `control`).
    Control(control::Request),
    /// One whose work beforehand is done, asked of the project numbered so.
    ControlAgain(u64, control::Request),
    /// The selected clip's media's see-through parts seen through, or not.
    TransparencyToggled(bool),
    /// What is typed in one of the number boxes in Details, as it is typed.
    NumberTyped(number_box::NumberKey, String),
    /// The number box typed in is done with (Enter, or a click elsewhere): its sum is put in.
    NumberCommitted,
    /// The number box typed in is given up (Esc).
    NumberCancelled,
    /// The viewer pressed away from the selected clip's handles, at this point of the frame
    /// (-1 to 1 across, y up): the picture on top there is selected.
    ViewerPressed([f32; 2]),
    /// The viewer zoomed by this factor about a point of it.
    ViewZoomedBy(f32, iced::Point),
    /// Zoomed to this about its middle, 1 being the frame fitted in it.
    ViewZoomedTo(f32),
    /// What it shows moved by this.
    ViewMoved(iced::Vector),
    /// All of the frame, fitted in it.
    ViewReset,
    /// A pixel of the frame for each of the screen; or fitted, if it is so.
    ViewPixels,
    AddRequested,
    FilesChosen(Vec<PathBuf>),
    /// Pick a file to play in place of another.
    ReplaceAsked(Replacing),
    ReplaceChosen(Option<PathBuf>),
    /// What the file to put in holds.
    ReplaceRead(Replacing, Result<Asset, String>),
    /// Start an empty project in place of this one.
    NewRequested,
    OpenRequested,
    /// The menu shows the recent projects, or what it did before.
    RecentShown(bool),
    RecentChosen(PathBuf),
    RecentCleared,
    ProjectChosen(Option<PathBuf>),
    ProjectLoaded(Result<(PathBuf, Timeline), String>),
    SaveRequested,
    /// Save under another name, and go on there.
    SaveAsRequested,
    /// Save as the next version beside the file, and go on there.
    SaveNextRequested,
    /// Time to write unsaved work down.
    AutosaveTick,
    AutosaveWritten(u64, Result<Vec<autosave::Kept>, String>),
    /// Open work kept from before a crash, or go without.
    RecoverChosen(PathBuf),
    RecoverDismissed,
    /// Pick one of the autosaves to open.
    AutosavesOpened,
    SaveChosen(Option<PathBuf>),
    /// Show the export choices.
    ExportOpened,
    ExportClosed,
    /// The About card opened from the menu.
    AboutOpened,
    /// A page of the About card.
    AboutShown(AboutPage),
    AboutClosed,
    /// The card to pick the sound output, from the menu.
    SoundOutputOpened,
    /// The card to choose how the app looks, opened or closed.
    AppearanceOpened,
    AppearanceClosed,
    /// An accent colour picked from those offered.
    AccentChosen(Color),
    /// What is written in the box for a colour of one's own, as it changes.
    AccentWritten(String),
    UiFontChosen(theme::UiFont),
    /// How large everything is drawn.
    UiScaleChosen(f32),
    /// How large words are drawn.
    TextScaleChosen(f32),
    /// The look put back as it starts.
    AppearanceReset,
    /// The sound outputs the system offers, listed for the card.
    SoundOutputsListed(Outputs),
    /// An output picked by name, or the system's default.
    SoundOutputChosen(Option<String>),
    SoundOutputClosed,
    /// The sync test started or stopped: a beep and a flash each second.
    SyncTestToggled,
    /// How much later the output in use is heard than the sound card says, in milliseconds.
    SyncDelayChanged(u32),
    /// The microphone to measure that with.
    SyncMeasure,
    /// A frame of the display while the sync test runs.
    SyncTick,
    ExportResolution(Resolution),
    ExportQuality(Quality),
    /// The choices are made: ask where the film goes.
    ExportRequested,
    ExportChosen(Option<PathBuf>),
    /// A media file's picture size has been read, or could not be.
    PictureSized(String, Option<(u32, u32)>),
    /// News from the export under way.
    Exported(ExportEvent),
    ExportCancelled,
    Saved(Result<SavedProject, String>),
    /// Show the choice of how to keep a compound clip of the selected clips.
    CompoundOpened,
    CompoundClosed,
    /// Make the compound clip, kept this way.
    CompoundKept(Keep),
    /// Where a linked compound clip's file goes.
    CompoundPathChosen(Option<PathBuf>),
    /// A linked compound clip's file has been saved, or could not be: its clips, its project
    /// and its file. Tagged with the step it belongs to.
    CompoundSaved(u64, Result<(Vec<ClipId>, Arc<Nested>, PathBuf), String>),
    /// Whether the window is drawn on the GPU, which decides the viewer's path.
    RendererProbed(bool),
    /// The viewer's area was laid out at this size, in logical pixels.
    ViewerResized(Size),
    /// Physical pixels per logical pixel in the window.
    /// A window's scale factor, as it opened or when it changed screens.
    Rescaled(window::Id, f32),
    ResizeTick,
    /// An event from the decode thread of the source with this generation.
    Media(u64, Media),
    /// A picture finished uploading to the GPU (or failed to) and can be shown.
    Uploaded {
        generation: u64,
        order: u64,
        picture: PictureInfo,
        allocation: Option<Allocation>,
    },
    /// Something the user did in the timeline panel.
    Timeline(Action),
    Stepped(i64),
    PlayToggled,
    /// A new display frame while playing: the playhead goes where the clock says.
    PlayTick,
    Undo,
    Redo,
    /// Cut a clip in two at the playhead.
    Split,
    /// Take the selected clip off the timeline.
    Delete,
    /// Keep copies of the selected clips, to paste.
    Copy,
    /// Keep copies of the selected clips and take them off the timeline.
    Cut,
    /// Put the copied clips in at the playhead.
    Paste,
    /// The timeline's lanes are scrolled this far down, in logical pixels.
    TracksScrolled(f32),
    /// The wheel turned to go up or down through the tracks, which can be scrolled this far.
    TracksWheel(iced::mouse::ScrollDelta, f32),
    /// A new track, on top of the others or, with true, under them.
    AddTrack(bool),
    /// Silence a track, or let it be heard again.
    ToggleMute(usize),
    /// A track's volume slider is being dragged, and then let go of.
    TrackVolumeChanged(usize, f32),
    TrackVolumeReleased,
    /// Move along what the last edit left behind on other tracks, or leave it.
    BehindMoved,
    BehindLeft,
    /// Have clips go along with those they are over, or no longer.
    ClipsAttached(Vec<ClipId>, bool),
    /// Take a track's pictures out of the film, or show them again.
    ToggleHidden(usize),
    /// A track goes, with everything on it.
    RemoveTrack(usize),
    /// What is heard of the selected clip's sound.
    VocalsChosen(Vocals),
    /// A track's clips made to keep together, or to go where they are put.
    ToggleMagnetic(usize),
    /// The volume slider of the selected clip is being dragged.
    VolumeChanged(f32),
    /// The volume slider was let go: the volume it shows is set.
    VolumeReleased,
    /// A keyframe of the selected clip's volume at the playhead, added or taken away.
    VolumeKeyToggled,
    /// The playhead to its next volume keyframe, or with false the one before.
    VolumeKeyStepped(bool),
    /// The film's width and height, chosen; None takes the first clip's.
    CanvasChosen(Option<(u32, u32)>),
    /// The film's frame rate.
    RateChosen(panels::RateChoice),
    /// The selected clip made just large enough to fill the frame, in the middle of it.
    FillFrame,
    /// The selected clip's picture placed anew, while a slider or a handle on the picture is
    /// dragged.
    TransformChanged(Transform),
    TransformReleased,
    /// The same, by the handles on the picture.
    PictureDragged(Transform),
    /// A drag of a handle on the picture given up: it stays where it was.
    TransformCancelled,
    /// Scale X and Scale Y to keep together, or not.
    ScaleLinkToggled,
    /// A shape's corners to be as round as each other, or each its own.
    CornerLinkToggled,
    /// The marks and lights of the level meter put out.
    LevelsCleared,
    /// The selected clip's picture put back as it comes: fitted, centred, covering.
    TransformReset,
    /// Which end of a clip the transitions in the list are for.
    TransitionEdge(Edge),
    /// The selected clip to come in this way over the one before it, or to go out by it.
    TransitionChosen(Recipe),
    /// One of the settings of the selected clip's way in or out, while its slider is dragged:
    /// shown, not yet an edit.
    TransitionRecipeChanged(Edge, Recipe),
    TransitionRecipeReleased,
    /// The selected clip's way in or out set to this, at once.
    TransitionRecipeSet(Edge, Recipe),
    /// The name to keep the selected clip's way in or out under, as typed.
    PresetNameChanged(Edge, String),
    /// The way in or out a name was typed for kept among the user's own, under that name.
    PresetSaved,
    /// One of the user's own ways in, by its place among them, forgotten.
    PresetDeleted(usize),
    /// How long the selected clip's transition is, in seconds, while its slider is dragged.
    TransitionLengthChanged(Edge, f32),
    TransitionLengthReleased,
    /// The selected clip to cut in or out again, with no transition.
    TransitionRemoved(Edge),
    /// A text clip put in at the playhead, over the clips there.
    TextAdded,
    ShapeAdded(Plate),
    /// A shape was pressed in its list: it may be dragged from there.
    ShapeGrabbed(Plate, String),
    /// The shape dragged is over this place of the viewer's frame, or over none.
    ShapeOver(Option<[f32; 2]>),
    /// The selected shape, while one of its sliders is dragged: shown, not yet an edit.
    PlateChanged(Plate),
    /// What a shape is filled with was chosen: its colour, or what is under it, hidden.
    PlateFilled(Plate),
    /// The colour typed for the selected shape, as far as it is.
    ColorTyped(ClipId, Ink, String),
    /// The selected clip's colour, while one of its sliders is dragged: shown, not yet an edit.
    GradeChanged(cannotcut_timeline::Grade),
    GradeReleased,
    /// The selected clip's colour set to this at once, keyed sliders keyed at the playhead.
    GradeSet(cannotcut_timeline::Grade),
    /// A keyframe of one of the selected clip's colour sliders at the playhead, added or taken
    /// away.
    GradeKeyToggled(cannotcut_timeline::GradeProperty),
    /// The playhead to that slider's next keyframe, or with false its previous one.
    GradeKeyStepped(cannotcut_timeline::GradeProperty, bool),
    /// One of the Colour tab's sections opened or closed.
    GradeSectionToggled(cannotcut_timeline::Section),
    /// Which curve the curve editor bends: master, red, green or blue.
    CurveChannelChosen(usize),
    /// Which colour band's sliders the Colour tab shows.
    BandChosen(usize),
    /// The selected clips to take this colour and filters.
    GradeChosen(cannotcut_timeline::Grade),
    /// The selected clip's speed slider, dragged: the speed's base-ten logarithm.
    SpeedChanged(f32),
    SpeedReleased,
    /// The selected clip to play at this speed.
    SpeedChosen(f64),
    /// The selected text clip's words, as typed.
    TitleTextChanged(String),
    /// Typing, moving or selecting in the selected text clip's words box.
    TitleEdited(text_editor::Action),
    Subtitles(SubtitleAction),
    Sound(SoundAction),
    Film(FilmAction),
    /// What was waited for did not come: nothing to do.
    Ignored,
    TitleFontChosen(TitleFont),
    /// The faces installed on this computer, looked through on a thread of its own.
    FontsListed(Vec<String>),
    /// A text clip's font, not installed here: its name copied, or looked up on the web.
    FontNameCopied(String),
    FontSearched(String),
    /// The selected text clip's size, while its slider is dragged.
    /// Whether the words of a text clip light up as they are spoken.
    HighlightSet(bool),
    TitleSizeChanged(f32),
    TitleSizeReleased,
    /// The width the selected text clip's lines wrap within, while its slider is dragged.
    TitleWrapChanged(f32),
    /// Whether they wrap at all.
    TitleWrapSet(bool),
    ColorChosen(Ink, [u8; 3]),
    /// The hue, saturation and brightness of a colour as they are being dragged, and let go.
    ColorChanged(Ink, [f32; 3]),
    ColorReleased(Ink),
    /// The colour wheel in Details opened or closed.
    ColorWheelToggled(Ink),
    /// The next press takes the colour on the screen there, for this; or no more.
    ColorPicking(Option<Ink>),
    ColorPicked,
    /// The selected clip's shadows and lines, while one of their sliders is dragged: shown,
    /// not yet an edit.
    StyleChanged(Style),
    StyleReleased,
    /// The selected clip's shadows and lines set to these, at once.
    StyleSet(Style),
    /// A keyframe of one of the selected clip's style's numbers at the playhead, added or
    /// taken away.
    StyleKeyToggled(StyleProperty),
    /// The playhead to that number's next keyframe, or with false its previous one.
    StyleKeyStepped(StyleProperty, bool),
    /// Which of the selected text clip's animators Details shows.
    AnimatorShown(Slot),
    /// The selected text clip's animators, while one of their sliders is dragged: shown, not
    /// yet an edit.
    AnimationChanged(TextAnimation),
    AnimationReleased,
    /// The selected text clip's animators set to these, at once.
    AnimationSet(TextAnimation),
    /// A keyframe of one of the selected text clip's animators' numbers at the playhead,
    /// added or taken away.
    AnimationKeyToggled(TextProperty),
    /// The playhead to that number's next keyframe, or with false its previous one.
    AnimationKeyStepped(TextProperty, bool),
    /// The project's light, while its slider is dragged.
    LightChanged(f32),
    LightReleased,
    /// A keyframe of the selected clip's property at the playhead, added or taken away.
    KeyToggled(Property),
    /// The playhead to the selected clip's next keyframe, or with false its previous one: of
    /// one property, or of any.
    KeyStepped(Option<Property>, bool),
    /// A media file's waveform has been read, or could not be.
    WaveformRead(String, Option<Arc<Waveform>>),
    /// What a file being imported holds, or why it cannot be.
    Imported(PathBuf, Result<Asset, String>),
    /// Files are being dragged over a window from another program, or no longer are.
    FilesOver(bool),
    /// The button went down on media in the media panel: a click, or the start of a drag.
    AssetGrabbed(Asset),
    /// The same, on a transition in its list.
    TransitionGrabbed(Recipe, String),
    AssetDragged(window::Id, iced::Point),
    AssetReleased,
    /// Clicked, not dragged; with the clips that play it.
    AssetClicked(Asset, Vec<ClipId>),
    AssetRemoved(usize),
    /// How the Media tab lists what it has.
    MediaLookChosen(MediaLook),
    /// Its zoom, while the slider is dragged; then let go.
    MediaZoomed(f32),
    MediaZoomSettled,
    /// The files in folders dropped on the window, and the folder of the Media tab for each.
    FilesFound(Vec<(PathBuf, String)>),
    ModifiersHeld(keyboard::Modifiers),
    /// Something done with the Media tab's folders.
    Folder(FolderAction),
    /// What the folders say of media files.
    FactsRead(Vec<(PathBuf, FileFacts)>),
    /// A video's picture for the grid; none when it could not be read.
    MediaPictured(PathBuf, Option<image::Handle>),
    /// The docked viewer over the whole screen.
    ViewerFullScreen,
    /// Open the project a clip plays, to edit it in place of the one it sits in.
    StepInside(ClipId),
    /// Go back to the project at this place on the path, outermost first.
    StepOut(usize),
    /// Back in a project after stepping out of one or more: the projects left that had changes
    /// are saved (named here), and those it uses are loaded afresh. Tagged with the step it
    /// belongs to.
    SteppedOut(u64, Result<(Arc<Projects>, Vec<String>), String>),
    /// The window's close button, or the like.
    CloseRequested(window::Id),
    /// Asked about unsaved changes: save them, then go on.
    LeaveSave,
    /// Where a project never saved goes, before going on.
    LeaveSaveChosen(Option<PathBuf>),
    /// The projects saved before going on, and what went wrong if one could not be.
    LeaveSaved(Vec<SavedProject>, Option<String>),
    /// Go on without saving.
    LeaveDiscard,
    /// Stay.
    LeaveCancel,
    /// Tapping clips picks several, or goes back to picking one.
    SelectToggled,
    /// Open the menu of a row's controls that have no room in it.
    MoreOpened(Bar),
    MoreClosed,
    /// Chosen from such a menu.
    FromMenu(Box<Message>),
    MediaTabChosen(MediaTab),
    DetailsTabChosen(DetailsTab),
    /// Slide a side panel out over the viewer, or put it away.
    DrawerToggled(Side),
    DrawerClosed,
    /// A docked side panel hidden from a wide window, or shown again where it was.
    SideHidden(Side),
    /// A frame drawn while something moves.
    MotionFrame,
    /// Whether things move, chosen under Appearance.
    MotionChosen(bool),
    /// A window's own title bar taken hold of, to move the window.
    WindowDragged(window::Id),
    /// The pointer over a window's title bar, from the window's corner.
    BarPointer(window::Id, iced::Point),
    /// Whether a window is maximized, as asked after it changed size.
    MaximizedIs(window::Id, bool),
    /// A window's title bar pressed: it moves the window once the pointer moves, so that a
    /// click or a double-click on it stays one.
    BarPressed(window::Id),
    BarReleased,
    /// Where a window is on the screens, and how big, as reported.
    WindowAt(window::Id, Option<iced::Point>),
    WindowSizeIs(window::Id, Size),
    /// The mouse button let go in a window: a panel window that was being moved is dropped.
    PointerReleased(window::Id),
    /// One of the panels in a panel window, shown.
    AwayTabChosen(window::Id, usize),
    /// The docked viewer's play bar taken hold of, to move the viewer.
    ViewerBarPressed,
    /// The pointer over a window while the viewer is being moved, and let go.
    ViewerDraggedTo(window::Id, iced::Point),
    ViewerReleased,
    /// A docked panel dragged out of the main window and let go there, at this place on the
    /// screens (none if it was let go inside).
    TornOff(Part, Option<iced::Point>),
    /// A window's edge or corner taken hold of, to size the window.
    WindowEdgeDragged(window::Id, window::Direction),
    WindowMinimized(window::Id),
    /// Maximized, or back from it.
    WindowMaximized(window::Id),
    /// A side panel's key pressed: hidden or shown in a wide window, slid out in a narrow one.
    SideKey(Side),
    /// The main window's size, asked for when a side panel's key was pressed.
    SideKeyAt(Side, Size),
    /// A divider between panels taken hold of, to drag.
    DividerPressed(Divider),
    /// The window's size, asked for when a divider is taken hold of.
    WindowSized(Size),
    /// The pointer or finger dragging a divider is here, in the window.
    DividerDragged(iced::Point),
    DividerReleased,
    /// Put a divider back where it started.
    DividerReset(Divider),
    /// The divider the pointer is over, if any.
    DividerHovered(Option<Divider>),
    /// A docked panel taken up by its title bar, and dropped.
    PaneDragged(pane_grid::DragEvent),
    /// The gap between docked panels dragged.
    PaneResized(pane_grid::ResizeEvent),
    /// The gap between docked panels let go of.
    DockSettled,
    /// The docked panels put back as they start.
    DockReset,
    /// A panel taken out of the main window into one of its own.
    PopOut(Part),
    /// A panel's own window closed, the panel back in the main window.
    PutBack(window::Id),
    /// A panel's own window over the whole of its screen, or back.
    FullScreenToggled(window::Id),
    /// A window moved or changed size.
    WindowMoved(window::Id),
    /// A window moved to here on the screens, or changed to this size.
    WindowMovedTo(window::Id, iced::Point),
    WindowResizedTo(window::Id, Size),
    /// Where a panel's own window is now.
    PlacementRead(window::Id, Option<placement::Placement>),
    Key(keyboard::Event),
    MemoryTick,
    Steady(SteadyAction),
    /// Files that would not open are worth another try.
    OpenAgain,
}

/// How a compound clip keeps the clips it is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Keep {
    /// In a project file of its own, which other projects can use too.
    Linked,
    /// In the file of the project it is in, for this clip alone.
    Inside,
}

/// A menu that opens from a bar.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Bar {
    /// The main menu, in the top bar: projects and clips.
    Menu,
    /// The tools above the tracks with no room in their bar.
    Tools,
}

/// What waits on the question of unsaved changes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Leave {
    /// Starting an empty project.
    New,
    /// Opening another project.
    Open,
    /// Opening the project in `App::recent_wanted`, picked from the recent ones.
    Recent,
    /// Opening one of the autosaves.
    Autosave,
    /// Closing the window, which ends the app.
    Close,
}

/// A project file that was saved: where, what was in it, and which project of the path in the
/// header it was (0 the outermost), at which step in or out.
#[derive(Clone)]
struct SavedProject {
    path: PathBuf,
    level: usize,
    step: u64,
    timeline: Timeline,
}

/// A decode event in the form the UI keeps: iced clones messages, so the pixels live behind an
/// image handle, which is cheap to clone, instead of in a plain buffer.
#[derive(Clone)]
enum Media {
    Opened(ClipInfo),
    Picture {
        picture: PictureInfo,
        surface: Surface,
    },
    Failed(String),
}

/// A picture's pixels, in the form its viewer path draws.
#[derive(Clone)]
enum Surface {
    /// Still has to be uploaded to the GPU before it can be shown.
    Image(image::Handle),
    Yuv(YuvPicture),
}

/// How pictures get from the decoder to the screen.
#[derive(Clone, Copy)]
enum ViewerPath {
    /// The decoder's YUV planes are uploaded as they are and a shader converts them.
    Shader,
    /// Pictures are converted to RGB on the decode thread; iced's software renderer can show
    /// those.
    Cpu,
}

impl ViewerPath {
    fn output(self) -> Output {
        match self {
            Self::Shader => Output::Yuv,
            Self::Cpu => Output::Rgba,
        }
    }
}

/// What the viewer wants pictures to look like.
#[derive(Clone, Copy, PartialEq)]
struct Form {
    output: Output,
    /// The viewer's area in physical pixels; pictures are scaled down to fit inside.
    max_size: (u32, u32),
    /// How many times as large as fitted there the viewer shows the frame, in steps.
    closer: f32,
}

impl Form {
    /// For a picture that `framing` shows larger than it fits: as sharp as it is seen there. It
    /// goes in steps, as pictures kept at another size are dropped.
    /// Looked at from closer by while paused, all a 4K picture has to show is there; playing,
    /// that would be too much to keep up with.
    fn showing(self, framing: &Framing, playing: bool) -> Self {
        let larger = (framing.enlarged() * self.closer * 2.0).ceil().clamp(2.0, 16.0) / 2.0;
        let most = if self.closer > 1.0 && !playing { (3840, 2160) } else { (1920, 1080) };
        let side = |side: u32| (side as f32 * larger) as u32;
        let (width, height) = self.max_size;
        Self {
            max_size: (side(width).min(width.max(most.0)), side(height).min(height.max(most.1))),
            closer: 1.0,
            ..self
        }
    }
}

#[derive(Clone, Copy)]
struct PictureInfo {
    request: u64,
    exact: bool,
    hardware: bool,
    size: (u32, u32),
}

impl From<Event> for Media {
    fn from(event: Event) -> Self {
        match event {
            Event::Opened(info) => Self::Opened(info),
            Event::Picture(picture) => Self::Picture {
                picture: PictureInfo {
                    request: picture.request,
                    exact: picture.exact,
                    hardware: picture.timing.hardware,
                    size: (picture.width, picture.height),
                },
                surface: match picture.pixels {
                    Pixels::Rgba(rgba) => Surface::Image(image::Handle::from_rgba(
                        picture.width,
                        picture.height,
                        rgba,
                    )),
                    Pixels::Nv12 {
                        luma,
                        chroma,
                        colors,
                        alpha,
                    } => Surface::Yuv(YuvPicture::with_alpha(
                        picture.width,
                        picture.height,
                        luma,
                        chroma,
                        alpha,
                        None,
                        colors,
                    )),
                },
            },
            Event::Failed(error) => Self::Failed(error),
        }
    }
}

/// A file waiting to be imported.
struct Adding {
    path: PathBuf,
    /// The folder of the media panel it goes in.
    folder: String,
    /// It goes on the timeline too, as those named on the command line do.
    placed: bool,
}

/// Media, a transition or a shape being dragged from its list towards the timeline, or for a
/// shape, the viewer.
struct AssetDrag {
    what: Carried,
    /// The window it was taken up in, and where.
    window: window::Id,
    from: Option<iced::Point>,
    /// Where the pointer is, in the window the timeline is in, and in the viewer's.
    at: iced::Point,
    at_viewer: iced::Point,
    /// Where over the viewer's frame a shape is.
    over_frame: Option<[f32; 2]>,
    /// Moved far enough to be a drag, not a click.
    moving: bool,
    /// Let go of: the timeline says next whether it was over it.
    dropped: bool,
}

/// An edit being dragged in the timeline, shown before it is made.
struct Preview {
    timeline: Timeline,
    /// The frame the viewer shows in place of the playhead's: the edge being trimmed.
    look_at: Option<i64>,
}

/// What the playhead follows while playing.
#[derive(Clone, Copy)]
enum Clock {
    /// The sound card: the playhead is wherever the sound being heard is, so pictures keep
    /// pace with the sound.
    Sound { asked_at: Instant },
    /// The system clock, from where playing started; when there is no sound card to follow.
    Wall { started: Instant, from: i64 },
}

/// Playback under way: the playhead follows the clock.
struct Playback {
    clock: Clock,
    /// The next frame on which the picture comes from another clip, once worked out, and
    /// whether the decoder for that clip has been got ready.
    cut: Option<i64>,
    warmed: bool,
    /// The timeline frame asked for last; it runs a little ahead of the clock.
    asked: i64,
    /// Requests made while playing: source, request, the timeline frame it was for and the
    /// layer (`Layer::key`) it was for.
    requests: VecDeque<(u64, u64, i64, Vec<ClipId>)>,
    /// Pictures that have arrived and wait for their frame's turn, earliest first: the frame,
    /// the layer, and the source that made it.
    ready: VecDeque<(i64, Vec<ClipId>, u64, Shown)>,
    /// When the display shows its frames, at a steady pace.
    ticks: Ticks,
    /// How far, in frames, the frame shown runs ahead of the clock: nudges that keep frame
    /// starts off the display's ticks.
    shift: f64,
}

impl Playback {
    /// The frame to show when the clock stands at `exact` frames. The sound card and the
    /// display keep slightly different time, so now and then a frame start drifts onto a
    /// display tick, where it would fall either side of it by turns. It is nudged off the tick
    /// instead, the way it already fell, so the frame shown does not change for it.
    fn frame_at(&mut self, exact: f64) -> i64 {
        let shifted = exact + self.shift;
        let near = shifted - shifted.round();
        if near.abs() < NEAR_TICK {
            self.shift += TICK_NUDGE.copysign(near);
            // Half a frame of nudges, which takes minutes: one frame shows twice or not at
            // all, and the nudging starts over.
            if self.shift.abs() > 0.5 {
                self.shift -= self.shift.signum();
            }
        }
        (exact + self.shift).floor() as i64
    }
}

/// The times of the display's frames, one refresh apart. Ticks reach the app a little early or
/// late, by a millisecond or two; a frame that starts close to a tick would then show a tick
/// early or late by turns. Which frame to show is decided at these steady times instead.
#[derive(Default)]
struct Ticks {
    last: Option<Instant>,
    /// Seconds from one display frame to the next.
    period: Option<f64>,
    /// The first intervals between ticks, until the pace is known.
    intervals: Vec<f64>,
}

impl Ticks {
    /// The steady time of the display frame a tick arriving `now` stands for.
    fn steady(&mut self, now: Instant) -> Instant {
        let since = |earlier: Instant| match now.checked_duration_since(earlier) {
            Some(after) => after.as_secs_f64(),
            None => -earlier.duration_since(now).as_secs_f64(),
        };
        let (Some(last), Some(period)) = (self.last, self.period) else {
            // The first ticks: the pace is not known yet.
            if let Some(last) = self.last {
                self.intervals.push(since(last));
                if self.intervals.len() == PACE_SAMPLES {
                    self.intervals.sort_by(f64::total_cmp);
                    let median = self.intervals[PACE_SAMPLES / 2];
                    self.period = Some(median).filter(|period| *period > 0.0);
                    self.intervals.clear();
                }
            }
            self.last = Some(now);
            return now;
        };
        // Display frames the app missed are counted in.
        let frames = (since(last) / period).round().max(1.0);
        let expected = last + Duration::from_secs_f64(frames * period);
        let error = since(expected);
        if error.abs() > period / 2.0 {
            // Out of step: the display changed, or the app stalled. Start over from here.
            *self = Self {
                last: Some(now),
                ..Self::default()
            };
            return now;
        }
        let steady = if error >= 0.0 {
            expected + Duration::from_secs_f64(error * TICK_PULL)
        } else {
            expected - Duration::from_secs_f64(-error * TICK_PULL)
        };
        self.period = Some(period + error * TICK_PULL / frames);
        self.last = Some(steady);
        steady
    }
}

/// How smoothly the last stretch of playback went.
#[derive(Clone, Copy, Default)]
struct PlayStats {
    pictures: u32,
    /// When the last picture went on screen; None across stretches where nothing plays.
    last: Option<Instant>,
    /// How many times one picture followed another, and how long that took in all.
    steps: u32,
    stepping: Duration,
    /// The longest wait between two pictures in a row.
    longest_gap: Duration,
}

struct App {
    history: History,
    /// The project's file, once it has been saved or was opened from one.
    project_path: Option<PathBuf>,
    /// Where the project file is; relative media paths start from here.
    project_folder: Option<PathBuf>,
    /// The selected clips, in the order they were picked.
    selected: Vec<ClipId>,
    /// Clips copied to paste, the earliest first.
    copied: Vec<copies::Copied>,
    /// How far down the timeline's lanes are scrolled, in logical pixels.
    tracks_scrolled: motion::Glide,
    preview: Option<Preview>,
    /// The timeline frame the viewer shows.
    playhead: i64,
    /// The media files that are open, the one used longest ago first.
    sources: Vec<Source>,
    /// Counts opened sources, so events from one that was since closed can be told apart.
    generation: u64,
    /// Files waiting to be imported, in the order they were chosen.
    autosave: autosave::Autosave,
    /// Work left behind by a cannotcut that did not end well, while it is offered.
    recovered: Vec<autosave::Kept>,
    adding: VecDeque<Adding>,
    /// What the file being picked is to take the place of.
    replacing: Option<Replacing>,
    /// The clip last right-clicked on the timeline, whose menu is shown.
    menu_clip: Option<ClipId>,
    /// The first file in `adding` is being looked into, on a thread of its own.
    importing: bool,
    /// Files are being dragged over the window from another program.
    files_over: bool,
    /// Media dragged from the media panel towards the timeline.
    asset_drag: Option<AssetDrag>,
    media_facts: MediaFacts,
    /// The colour being typed for a shape, until it is one.
    color_typed: Option<(ClipId, Ink, String)>,
    /// The open menu lists the recent projects.
    menu_recent: bool,
    recent_wanted: Option<PathBuf>,
    /// The folder the Media tab shows; gone from the project, the one it was in shows.
    media_folder: String,
    /// The folder media is being dragged over.
    folder_over: Option<String>,
    /// The media picked in the Media tab, to put in a folder together.
    media_picked: Vec<Asset>,
    /// The folder being given a name, and the name as typed so far.
    folder_naming: Option<(String, String)>,
    modifiers: keyboard::Modifiers,
    /// The media last clicked on, and when: a second click soon after puts it on the timeline.
    asset_clicked: Option<(Asset, Instant)>,
    /// The projects stepped out of to edit one they use, outermost first.
    parents: Vec<Parent>,
    /// How the project shown was when opened, stepped into or last saved: whether it has
    /// changes to save, or inside a compound clip to pass on, is told against it.
    unchanged: Timeline,
    /// Counts steps in and out, so that what was loaded for a project no longer shown is left
    /// alone.
    nest_step: u64,
    /// The rate frames are counted at, and the `nest_step` of the project that runs at it: see
    /// `follow_rate`.
    rate_followed: (u64, Rate),
    /// The pictures at the playhead, the bottom one first.
    layers: Vec<Layer>,
    /// The sources being got ready for the clips after the next cut.
    warming: Vec<u64>,
    /// Plays the timeline's sound, and keeps time while playing.
    sound: Player,
    /// Plays without sound, as asked on the command line.
    silent: bool,
    /// The sound delay asked for on the command line, in milliseconds, instead of the one in
    /// the settings.
    sound_delay: Option<u64>,
    /// How many times the sound output had been opened when playing last started or went on:
    /// when it moves on during playback, the output changed and the sound is started again.
    sound_opened: u64,
    /// The card to pick the sound output, while it is open: the outputs, once listed.
    sound_outputs: Option<Option<Outputs>>,
    /// While the card to choose how the app looks is open, what is written in its box for a
    /// colour of one's own.
    appearance: Option<String>,
    /// The sync test, while it runs.
    sync_test: Option<SyncTest>,
    settings: Settings,
    playback: Option<Playback>,
    play_stats: Option<PlayStats>,
    pending: Option<Pending>,
    /// Pictures accepted from decoders so far; gives each one its place in line.
    arrivals: u64,
    latency: Latency,
    /// Unknown until the window's renderer has been probed; chosen once.
    viewer: Option<ViewerPath>,
    /// The viewer's area in logical pixels, as last laid out.
    viewer_area: Option<Size>,
    scale_factor: Option<f32>,
    /// When the viewer last changed while the pictures have not followed yet.
    resized_at: Option<Instant>,
    /// What decoders are asked for; unknown until the viewer's path and size both are.
    form: Option<Form>,
    /// The part of the timeline its panel shows; None shows all of it.
    timeline_view: Option<View>,
    notice: Option<String>,
    memory_mb: Option<usize>,
    /// How smoothly the main window was drawn over the last second, while it was drawing.
    smoothness: Option<frame_meter::Smoothness>,
    /// Play once the project is open, as asked on the command line.
    play_on_open: bool,
    /// The waveforms of the media files the project shown uses, by their names in it, as the
    /// panel finds them.
    waveforms: Waveforms,
    /// Every waveform read so far, by file ([`file_key`]): projects stepped into and out of
    /// share them.
    waveform_files: HashMap<String, Arc<Waveform>>,
    /// Files whose waveform has been asked for, whether it has come yet or not.
    waveforms_asked: HashSet<String>,
    /// Files waiting for their waveform to be read, one at a time.
    waveform_queue: VecDeque<(String, PathBuf)>,
    reading_waveform: bool,
    /// The colour edit a slider makes, shown before it is made.
    grade_drag: Option<(cannotcut_timeline::Grade, Edit)>,
    /// The Colour tab's sections that are open.
    grade_open: Vec<cannotcut_timeline::Section>,
    /// The curve the curve editor bends, and the colour band whose sliders are shown.
    curve_channel: usize,
    band_shown: usize,
    /// The volume the slider stands at while it is dragged.
    volume_drag: Option<f32>,
    /// A track's volume while its slider is dragged.
    track_volume_drag: Option<(usize, f32)>,
    /// What the last edit left behind on other tracks, until it is moved along or left.
    behind: Option<cannotcut_timeline::LeftBehind>,
    /// The length being dragged for the selected clip's transition, in frames.
    transition_drag: Option<(Edge, i64)>,
    /// Which end of a clip the transitions in the list are for.
    transition_edge: Edge,
    /// The selected clip's way in while one of its sliders is dragged.
    recipe_drag: Option<(Edge, Recipe)>,
    /// The name typed to keep a way in under.
    preset_name: (Edge, String),
    /// The edit a text clip's size slider makes, shown before it is made.
    title_drag: Option<Edit>,
    /// The speed being dragged for the selected clip.
    speed_drag: Option<f64>,
    /// The text clip whose words were typed in last: more typing carries on that undo step.
    typing: Option<ClipId>,
    /// The words box of the selected text clip, kept with its cursor between frames.
    title_editor: Option<(ClipId, text_editor::Content)>,
    /// How much of the frame's shape the words of titles take up ([`cannotcut_export::title_content`]),
    /// the one used last at the end.
    title_contents: Vec<(Title, (u32, u32), [f32; 2])>,
    /// The faces installed on this computer, to pick a text clip's from; empty until listed.
    installed_fonts: combo_box::State<String>,
    /// Titles drawn for the viewer, at the size they were drawn; the one used last at the end.
    titles: Vec<(Title, (u32, u32), YuvPicture)>,
    /// Words drawn last as their animators had them, kept for as long as they stay so.
    posed_title: Option<(Title, (u32, u32), cannotcut_timeline::Pose, bool, YuvPicture)>,
    /// The transform being dragged on the selected clip, and the edit it makes, shown before it
    /// is made.
    transform_drag: Option<(Transform, Edit)>,
    /// Scale X and Scale Y go together in Details, keeping the picture's shape.
    scale_linked: bool,
    /// Changing how round one corner of a shape is changes them all.
    corners_linked: bool,
    /// How the viewer looks at the frame.
    frame_view: FrameView,
    /// Which colour the wheel is open for in Details, and the colour last chosen with it.
    wheel_open: Option<Ink>,
    wheel_color: [f32; 3],
    /// The next press takes a colour from the screen, for this.
    color_picking: Option<Ink>,
    /// How loud what is heard is, for the meter.
    levels: level_meter::Levels,
    /// The selected clip's shadows and lines being dragged, and the edit they make.
    style_drag: Option<(Style, Edit)>,
    /// The project's light being dragged.
    light_drag: Option<f32>,
    /// Which text animator Details shows.
    animator_shown: Slot,
    /// The selected text clip's animators being dragged, and the edit they make.
    animation_drag: Option<(TextAnimation, Edit)>,
    exporting: Option<Exporting>,
    /// What is being typed in a number box in Details, and which.
    number_draft: Option<(number_box::NumberKey, String)>,
    /// What an AI agent (see `control`) did last, shown in the status line.
    agent_note: Option<String>,
    /// How the last export ended, for a program asking.
    export_outcome: Option<serde_json::Value>,
    /// The export choices are on show.
    export_dialog: bool,
    /// The About card, while it is open.
    about: Option<AboutPage>,
    /// The choice of how to keep a compound clip is on show.
    compound_dialog: bool,
    /// The clips a linked compound clip is being made of, while its file is chosen.
    compounding: Vec<ClipId>,
    /// Where a linked compound clip goes without asking, as asked on the command line.
    compound_file: Option<PathBuf>,
    /// Waiting on the question of unsaved changes, which is on show.
    leaving: Option<Leave>,
    /// The changes are being saved before leaving.
    leave_saving: bool,
    /// A tap on a clip adds it to the selection or takes it out, as Ctrl-click does.
    selecting: bool,
    /// The menu of a row's controls that have no room in it, while open.
    more: Option<Bar>,
    /// The side panel slid out over the viewer, on a window too narrow for them beside it.
    drawer: Option<Side>,
    media_tab: MediaTab,
    details_tab: DetailsTab,
    subtitles: subtitle_panel::State,
    sound_tab: sound_tab::State,
    steady_tab: steady_tab::State,
    film_tools: film_tools::State,
    /// The tab shown before a sound clip was selected, which brings up its own: gone back to
    /// for the next clip with pictures.
    tab_before_sound: Option<DetailsTab>,
    /// The window opened at the start, with every panel not taken out of it.
    main_window: window::Id,
    /// Panels in windows of their own.
    away: Vec<Away>,
    /// Side panels hidden from the dock by their buttons in the top bar, and where each goes
    /// back to; in the order they were hidden.
    hidden: Vec<(Side, dock::Back)>,
    /// Where each window is on the screens and how big, as last heard, in the units of its
    /// own drawing.
    window_at: HashMap<window::Id, iced::Point>,
    window_size: HashMap<window::Id, Size>,
    /// The pointer over each window's title bar, as last seen.
    bar_pointer: HashMap<window::Id, iced::Point>,
    /// A window's title bar pressed, until the pointer moves (which moves the window) or the
    /// button is let go.
    bar_pressed: Option<window::Id>,
    /// The docked viewer is being moved by its play bar.
    viewer_moving: bool,
    /// The windows maximized, for the button that maximizes them or puts them back.
    maximized: HashSet<window::Id>,
    /// A panel window being moved by its title bar, and where it would go if let go now.
    moving_away: Option<MovingAway>,
    drop_target: Option<DropTarget>,

    /// A docked side panel closing or opening, while it does.
    panel_motion: Option<PanelMotion>,
    /// The side panel shown over the viewer in a narrow window, also while it slides back, and
    /// how far out it is (0 to 1).
    drawer_shown: Option<Side>,
    drawer_out: motion::Tween,
    /// The menu shown, also while it wipes away, and how far into view it is (0 to 1).
    menu_shown: Option<Bar>,
    menu_in: motion::Tween,
    /// How far into place the dialog open now is (0 to 1).
    dialog_in: motion::Tween,
    /// How the panels are docked in a wide window.
    dock: pane_grid::State<Part>,
    /// A gap between docked panels is being dragged.
    dock_resizing: bool,
    /// The panels' windows moved since the layout was last kept; kept within a second.
    layout_moved: bool,
    /// How wide the side panels slide out in a narrow window, and the share of its height the
    /// timeline was dragged to; with no share it is as tall as its tracks want.
    media_width: f32,
    details_width: f32,
    timeline_share: Option<f32>,
    /// The divider being dragged, and the window's size while it is, once known.
    dividing: Option<Divider>,
    dividing_window: Option<Size>,
    divider_hover: Option<Divider>,
    /// The picture sizes of media files, by their names in the project, as far as known.
    picture_sizes: HashMap<String, (u32, u32)>,
    /// The media files known to have see-through parts (an alpha channel), by the same names.
    see_through_files: HashSet<String>,
    /// Files whose picture size is being read.
    sizing: HashSet<String>,
}

/// An export under way.
struct Exporting {
    export: Export,
    /// The film being made.
    path: PathBuf,
    started: Instant,
    /// Frames made so far, of how many.
    done: i64,
    total: i64,
    encoder: Option<&'static str>,
}

/// An open media file: a decode thread that makes pictures of its frames.
struct Source {
    generation: u64,
    /// The file's key: its full path ([`file_key`]).
    target: String,
    name: String,
    scrubber: Scrubber,
    /// Unknown until the decode thread has opened the file.
    info: Option<ClipInfo>,
    /// The form last asked of the decoder.
    form: Option<Form>,
    /// The frame last asked for: where its decoder is, or is heading.
    last_frame: Option<u64>,
    /// Told to rest, being off screen, and not asked for a picture since.
    resting: bool,
    /// When its file was refused, another program having it: it is opened anew after a while.
    failed: Option<Instant>,
}

impl Source {
    fn request(&mut self, frame: u64, form: Form, playing: bool) -> u64 {
        self.resting = false;
        self.scrubber.set_playing(playing);
        if self.form != Some(form) {
            self.form = Some(form);
            self.scrubber.set_output(form.output);
            self.scrubber.set_max_preview(form.max_size);
        }
        self.last_frame = Some(frame);
        self.scrubber.request(frame)
    }
}

/// What another file is to take the place of.
#[derive(Clone, Debug)]
struct Replacing {
    /// This clip's file; or else the file wherever it plays, and in the media panel.
    clip: Option<ClipId>,
    /// The file as it was then.
    media: Arc<TimelineMedia>,
    /// It is only heard.
    sound: bool,
}

impl Replacing {
    /// The edit that puts `asset` there. None when it is not there any more: a clip's number may
    /// mean another one by now.
    fn edit(&self, timeline: &Timeline, asset: &Asset) -> Option<Edit> {
        let (clips, old) = match self.clip {
            Some(id) => {
                let (_, clip, _) = timeline.clip(id).filter(|(_, clip, _)| clip.media == self.media)?;
                (vec![clip.id], None)
            }
            None => {
                let clips = timeline.clips_of(&self.media);
                let at_hand = timeline.assets().iter().any(|own| own.is_same(&self.media));
                if clips.is_empty() && !at_hand {
                    return None;
                }
                (clips, Some(self.media.clone()))
            }
        };
        Some(Edit::Replace { clips, old, with: asset.clone(), start: None })
    }
}

/// A project stepped out of to edit one of the projects it uses, as it was left.
struct Parent {
    history: History,
    /// Its file; None while it has none, and for a compound clip kept inside the project
    /// around it.
    path: Option<PathBuf>,
    folder: Option<PathBuf>,
    unchanged: Timeline,
    playhead: i64,
    selected: Vec<ClipId>,
    view: Option<View>,
    /// The clip stepped into from it.
    entered: ClipId,
    /// That clip keeps its project inside this one: its edits come back as an edit of this
    /// project, not as a file of its own.
    inside: bool,
}

/// The newest request, kept to time how long its pictures take to reach the UI.
struct Pending {
    generation: u64,
    request: u64,
    at: Instant,
    seen: bool,
}

struct Shown {
    picture: Displayed,
    order: u64,
    exact: bool,
    hardware: bool,
    size: (u32, u32),
    /// How much of it there is something in, each way from its middle: the words of a title, a
    /// shape's box, all of any other picture.
    content: [f32; 2],
    /// The room a title's words are set in, for the box behind them.
    block: Option<cannotcut_export::Block>,
}

/// One of the pictures at the playhead: a clip on a video track, or one inside a nested
/// project there.
struct Layer {
    /// The clips it is seen through (`Shot::key`); the same key is the same picture source.
    key: Vec<ClipId>,
    /// Where it sits in the frame.
    framing: Framing,
    /// How much of it is seen while a transition brings it in.
    reveal: Reveal,
    /// The source decoding it; None while playing until its first picture comes.
    generation: Option<u64>,
    shown: Option<Shown>,
}

/// What a picture at a frame needs, taken out of the timeline before sources are opened.
struct Wanted {
    key: Vec<ClipId>,
    framing: Framing,
    reveal: Reveal,
    /// A text clip's words, drawn rather than decoded; how they look by their animators at
    /// this frame, and whether they have shadows or lines.
    title: Option<Title>,
    pose: Option<cannotcut_timeline::Pose>,
    styled: bool,
    media_frame: u64,
    location: Option<(String, PathBuf)>,
    name: String,
}

enum Displayed {
    /// Holding the allocation keeps the picture on the GPU, so drawing it never shows a gap.
    Image(Allocation),
    Yuv(YuvPicture),
}

#[derive(Default)]
struct Latency {
    first_picture: Option<Duration>,
    exact: Option<Duration>,
}

impl App {
    fn boot() -> (Self, Task<Message>) {
        let settings = Settings::load();
        let autosaves = cannotcut_control::settings_folder().map(|folder| folder.join("autosave"));
        let mut app = Self {
            history: History::new(Timeline::new("Untitled", EMPTY_PROJECT_RATE)),
            project_path: None,
            project_folder: None,
            selected: Vec::new(),
            copied: Vec::new(),
            tracks_scrolled: motion::Glide::at(0.0),
            preview: None,
            playhead: 0,
            sources: Vec::new(),
            generation: 0,
            autosave: autosave::Autosave::new(autosaves.clone()),
            recovered: autosaves.as_deref().map(autosave::left_behind).unwrap_or_default(),
            adding: VecDeque::new(),
            replacing: None,
            menu_clip: None,
            importing: false,
            files_over: false,
            asset_drag: None,
            asset_clicked: None,
            media_facts: MediaFacts::default(),
            color_typed: None,
            menu_recent: false,
            recent_wanted: None,
            media_folder: String::new(),
            folder_over: None,
            media_picked: Vec::new(),
            folder_naming: None,
            modifiers: keyboard::Modifiers::default(),
            parents: Vec::new(),
            unchanged: Timeline::new("Untitled", EMPTY_PROJECT_RATE),
            nest_step: 0,
            rate_followed: (0, EMPTY_PROJECT_RATE),
            layers: Vec::new(),
            warming: Vec::new(),
            sound: Player::start(settings.sound_output.clone()),
            silent: false,
            sound_delay: None,
            sound_opened: 0,
            sound_outputs: None,
            appearance: None,
            sync_test: None,
            settings,
            playback: None,
            play_stats: None,
            pending: None,
            arrivals: 0,
            latency: Latency::default(),
            viewer: None,
            viewer_area: None,
            scale_factor: None,
            resized_at: None,
            form: None,
            timeline_view: None,
            notice: None,
            memory_mb: None,
            smoothness: None,
            play_on_open: false,
            waveforms: Waveforms::new(),
            waveform_files: HashMap::new(),
            waveforms_asked: HashSet::new(),
            waveform_queue: VecDeque::new(),
            reading_waveform: false,
            volume_drag: None,
            track_volume_drag: None,
            behind: None,
            grade_drag: None,
            grade_open: vec![cannotcut_timeline::Section::Basic],
            curve_channel: 0,
            band_shown: 0,
            transform_drag: None,
            scale_linked: true,
            corners_linked: true,
            frame_view: FrameView::FIT,
            wheel_open: None,
            wheel_color: [0.0, 0.0, 1.0],
            color_picking: None,
            levels: level_meter::Levels::SILENT,
            style_drag: None,
            light_drag: None,
            animator_shown: Slot::In,
            animation_drag: None,
            transition_drag: None,
            transition_edge: Edge::Start,
            recipe_drag: None,
            preset_name: (Edge::Start, String::new()),
            title_drag: None,
            speed_drag: None,
            typing: None,
            title_editor: None,
            title_contents: Vec::new(),
            installed_fonts: combo_box::State::new(Vec::new()),
            titles: Vec::new(),
            posed_title: None,
            exporting: None,
            export_outcome: None,
            agent_note: None,
            number_draft: None,
            export_dialog: false,
            about: None,
            compound_dialog: false,
            compounding: Vec::new(),
            compound_file: None,
            leaving: None,
            leave_saving: false,
            selecting: false,
            more: None,
            drawer: None,
            media_tab: MediaTab::default(),
            details_tab: DetailsTab::default(),
            subtitles: subtitle_panel::State::default(),
            sound_tab: sound_tab::State::default(),
            steady_tab: steady_tab::State::default(),
            film_tools: film_tools::State::default(),
            tab_before_sound: None,
            // Until the window is opened, at the end of the start.
            main_window: window::Id::unique(),
            away: Vec::new(),
            hidden: Vec::new(),
            window_at: HashMap::new(),
            window_size: HashMap::new(),
            bar_pointer: HashMap::new(),
            bar_pressed: None,
            maximized: HashSet::new(),
            viewer_moving: false,
            moving_away: None,
            drop_target: None,
            panel_motion: None,
            drawer_shown: None,
            drawer_out: motion::Tween::at(0.0),
            menu_shown: None,
            menu_in: motion::Tween::at(0.0),
            dialog_in: motion::Tween::at(1.0),
            dock: dock::starting(),
            dock_resizing: false,
            layout_moved: false,
            media_width: MEDIA_WIDTH,
            details_width: DETAILS_WIDTH,
            timeline_share: None,
            dividing: None,
            dividing_window: None,
            divider_hover: None,
            picture_sizes: HashMap::new(),
            see_through_files: HashSet::new(),
            sizing: HashSet::new(),
        };
        let mut playhead = 0;
        let mut export = None;
        for argument in std::env::args_os().skip(1) {
            let path = PathBuf::from(&argument);
            let text = argument.to_string_lossy();
            if text == CPU_VIEWER_FLAG {
                app.viewer = Some(ViewerPath::Cpu);
            } else if text == PLAY_FLAG {
                app.play_on_open = true;
            } else if text == NO_SOUND_FLAG {
                app.silent = true;
            } else if let Some(milliseconds) = text.strip_prefix(SOUND_DELAY_FLAG) {
                app.sound_delay = milliseconds.parse().ok();
            } else if let Some(film) = text.strip_prefix(EXPORT_FLAG) {
                export = Some(PathBuf::from(film));
            } else if let Some(frame) = text.strip_prefix(PLAYHEAD_FLAG) {
                playhead = frame.parse().unwrap_or(0);
            } else if let Some(added) = text.strip_prefix(ADD_FLAG) {
                app.adding.push_back(Adding { path: PathBuf::from(added), folder: String::new(), placed: true });
            } else if let Some(file) = text.strip_prefix(COMPOUND_FILE_FLAG) {
                app.compound_file = Some(PathBuf::from(file));
            } else if path.extension().is_some_and(|extension| extension == PROJECT_EXTENSION) {
                match Timeline::load(&path) {
                    Ok(timeline) => drop(app.adopt_project(Some(path), timeline)),
                    Err(error) => app.notice = Some(error.to_string()),
                }
            } else {
                app.adding.push_back(Adding { path, folder: String::new(), placed: true });
            }
        }
        app.playhead = playhead;
        let layout = app.settings.layout.clone();
        if let Some(kept) = layout.dock.as_ref().and_then(dock::from_value) {
            app.dock = kept;
        }
        app.media_width = layout.media_width.unwrap_or(MEDIA_WIDTH);
        app.details_width = layout.details_width.unwrap_or(DETAILS_WIDTH);
        app.timeline_share = layout.timeline_share;
        let (main_window, opened) = window::open(main_window_settings());
        app.main_window = main_window;
        let away = app.reopen_away(layout.away.as_ref());
        for side in [Side::Media, Side::Details] {
            if layout.hidden.iter().any(|key| key == side.part().key()) {
                app.hide_side(side);
            }
        }
        let mut task = Task::batch([opened.then(title_bar::dress), away, app.add_next(), list_fonts()]);
        if let Some(film) = export {
            task = Task::batch([task, app.export(film)]);
        }
        (app, task)
    }

    /// Replaces what is being edited with a project read from `path`, or with a new one that
    /// has no file yet.
    fn adopt_project(&mut self, path: Option<PathBuf>, timeline: Timeline) -> Task<Message> {
        self.autosave.clear();
        self.history = History::new(timeline.clone());
        // Whatever projects were stepped out of are left behind with the old project.
        self.parents.clear();
        self.unchanged = timeline;
        self.nest_step += 1;
        self.project_folder = path.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        self.project_path = path;
        if let Some(path) = &self.project_path {
            self.settings.remember_project(path);
        }
        self.selected.clear();
        self.frame_view = FrameView::FIT;
        self.compound_dialog = false;
        self.selecting = false;
        self.preview = None;
        self.stop_playing();
        self.warming.clear();
        self.playhead = 0;
        self.rate_followed = (self.nest_step, self.history.timeline().rate());
        // The old project's files are closed; the new one's open as the playhead reaches them.
        self.sources.clear();
        self.adding.clear();
        self.replacing = None;
        self.menu_clip = None;
        self.importing = false;
        self.asset_drag = None;
        self.media_folder.clear();
        self.media_picked.clear();
        self.subtitles = subtitle_panel::State::default();
        self.film_tools = film_tools::State::default();
        (self.sound_tab.clip, self.sound_tab.film, self.sound_tab.drag) = (None, None, None);
        self.steady_tab.drag = None;
        self.folder_naming = None;
        self.layers.clear();
        self.pending = None;
        self.notice = None;
        self.show_playhead()
    }

    /// Saves the project shown; inside a compound clip kept in a project, that project's file,
    /// with the clip's edits so far put in place. To `chosen`, or else to its file, or else to
    /// where the user says.
    fn save_project(&mut self, chosen: Option<PathBuf>) -> Task<Message> {
        let (level, timeline) = self.file_level();
        let Some(path) = chosen.or_else(|| self.level_path(level).map(Path::to_path_buf)) else {
            let name = timeline.name.clone();
            return ask(
                self.main_window,
                move |dialog| pick_save_path(dialog, name),
                Message::SaveChosen,
            );
        };
        // Relative paths start from the project's folder: in another one they would lead nowhere.
        let folder = self.level_path(level).and_then(Path::parent).map(Path::to_path_buf);
        let (level, timeline) = match folder {
            Some(folder) if path.parent() != Some(&folder) => {
                self.history.anchor(&folder);
                for parent in &mut self.parents[level..] {
                    parent.history.anchor(&folder);
                }
                self.file_level()
            }
            _ => (level, timeline),
        };
        let step = self.nest_step;
        // Tracks are shared, so the copy handed to the background is cheap.
        let saving = async move {
            match timeline.save(&path) {
                Ok(()) => Ok(SavedProject {
                    path,
                    level,
                    step,
                    timeline,
                }),
                Err(error) => Err(error.to_string()),
            }
        };
        Task::perform(saving, Message::Saved)
    }

    /// Asks where to save the project shown, whether or not it has a file.
    fn save_as(&mut self) -> Task<Message> {
        let (level, timeline) = self.file_level();
        let path = self.level_path(level);
        let name = project_name(path, &timeline);
        let folder = path.and_then(Path::parent).map(Path::to_path_buf);
        let pick = move |dialog: rfd::AsyncFileDialog| {
            let dialog = match folder {
                Some(folder) => dialog.set_directory(folder),
                None => dialog,
            };
            pick_save_path(dialog, name)
        };
        ask(self.main_window, pick, Message::SaveChosen)
    }

    /// Writes unsaved work to files of its own, if there is any new, in the background.
    fn autosave(&mut self) -> Task<Message> {
        let work = self
            .unsaved()
            .into_iter()
            .map(|(level, timeline)| {
                let path = self.level_path(level).map(Path::to_path_buf);
                autosave::Unsaved { name: project_name(path.as_deref(), &timeline), path, timeline }
            })
            .collect();
        let Some(job) = self.autosave.due(work) else {
            return Task::none();
        };
        let round = job.round;
        let (sender, written) = oneshot::channel();
        let _ = std::thread::Builder::new().name("cannotcut-autosave".to_string()).spawn(move || {
            let _ = sender.send(job.run());
        });
        let written =
            async move { written.await.unwrap_or_else(|_| Err("the autosave could not be written".to_string())) };
        Task::perform(written, move |kept| Message::AutosaveWritten(round, kept))
    }

    /// Goes on with work from an autosave, as unsaved work on the project it is of.
    fn recover(&mut self, mut timeline: Timeline) -> Task<Message> {
        let path = autosave::take_origin(&mut timeline);
        let shown = self.adopt_project(path, timeline);
        // Unlike anything in a file.
        self.unchanged = Timeline::new("", Rate::new(1, 1));
        self.notice = Some("Opened from an autosave: save to keep it".to_string());
        Task::batch([shown, self.autosave()])
    }

    /// The project of the path in the header that the one shown is saved in: itself, unless
    /// it is a compound clip kept inside another, which goes for that one in turn.
    fn file_level_index(&self) -> usize {
        let mut level = self.parents.len();
        while level > 0 && self.parents[level - 1].inside {
            level -= 1;
        }
        level
    }

    /// That project, as it is saved: with the edits made inside the compound clips stepped
    /// into from it put in place, as stepping out will put them.
    fn file_level(&self) -> (usize, Timeline) {
        self.fold_up(self.parents.len(), self.history.timeline().clone())
    }

    /// `timeline`, the project at `level` of the path, put in place in the projects around
    /// it for as long as it is a compound clip kept inside one: the project whose file holds
    /// it, at the level given back.
    fn fold_up(&self, mut level: usize, mut timeline: Timeline) -> (usize, Timeline) {
        while level > 0 && self.parents[level - 1].inside {
            let parent = &self.parents[level - 1];
            let mut outer = parent.history.timeline().clone();
            let media = Arc::new(TimelineMedia::inside(timeline));
            // The clip stepped into is still there: a project waiting on the path is not
            // edited.
            let _ = outer.apply(&Edit::SetMedia {
                clip: parent.entered,
                media,
            });
            timeline = outer;
            level -= 1;
        }
        (level, timeline)
    }

    /// The file of the project at `level` of the path in the header (the one shown at the end).
    fn level_path(&self, level: usize) -> Option<&Path> {
        if level == self.parents.len() {
            self.project_path.as_deref()
        } else {
            self.parents.get(level)?.path.as_deref()
        }
    }

    /// The file the project shown is saved in: see [`file_level_index`](Self::file_level_index).
    fn own_file(&self) -> Option<&Path> {
        self.level_path(self.file_level_index())
    }

    /// The projects of the path in the header whose files are not as they would be saved now,
    /// innermost first: which project of the path each is, and what would be saved. A project
    /// never saved counts once it has anything in it.
    fn unsaved(&self) -> Vec<(usize, Timeline)> {
        let mut found = Vec::new();
        let (mut level, mut timeline) = self.file_level();
        loop {
            let unchanged = match self.parents.get(level) {
                Some(parent) => &parent.unchanged,
                None => &self.unchanged,
            };
            if !unchanged.same_as(&timeline) {
                found.push((level, timeline));
            }
            if level == 0 {
                return found;
            }
            let parent = self.parents[level - 1].history.timeline().clone();
            (level, timeline) = self.fold_up(level - 1, parent);
        }
    }

    /// Saves the projects that have changes before leaving them, then leaves as asked. A
    /// project never saved needs a file first, which `chosen` is once picked.
    fn save_and_leave(&mut self, chosen: Option<PathBuf>) -> Task<Message> {
        let mut saves = Vec::new();
        for (level, timeline) in self.unsaved() {
            let path = match self.level_path(level) {
                Some(path) => path.to_path_buf(),
                None => match &chosen {
                    Some(path) => path.clone(),
                    None => {
                        let name = timeline.name.clone();
                        return ask(
                            self.main_window,
                            move |dialog| pick_save_path(dialog, name),
                            Message::LeaveSaveChosen,
                        );
                    }
                },
            };
            saves.push((level, timeline, path));
        }
        self.leave_saving = true;
        let step = self.nest_step;
        let saving = async move {
            let mut saved = Vec::new();
            for (level, timeline, path) in saves {
                if let Err(error) = timeline.save(&path) {
                    return (saved, Some(format!("{}: {error}", file_name(&path))));
                }
                saved.push(SavedProject {
                    path,
                    level,
                    step,
                    timeline,
                });
            }
            (saved, None)
        };
        Task::perform(saving, |(saved, error)| Message::LeaveSaved(saved, error))
    }

    /// Does what was waiting on the question of unsaved changes.
    fn leave(&mut self) -> Task<Message> {
        self.leave_saving = false;
        match self.leaving.take() {
            Some(Leave::New) => {
                let task = self.adopt_project(None, Timeline::new("Untitled", EMPTY_PROJECT_RATE));
                self.timeline_view = None;
                task
            }
            Some(Leave::Open) => ask(self.main_window, pick_project, Message::ProjectChosen),
            Some(Leave::Autosave) => {
                let folder = self.autosave.folder().map(Path::to_path_buf).unwrap_or_default();
                if !folder.is_dir() {
                    self.notice = Some("there are no autosaves yet".to_string());
                    return Task::none();
                }
                let pick = move |dialog: rfd::AsyncFileDialog| pick_project(dialog.set_directory(folder));
                ask(self.main_window, pick, Message::ProjectChosen)
            }
            Some(Leave::Recent) => match self.recent_wanted.take() {
                Some(path) => Task::perform(load_project(path), Message::ProjectLoaded),
                None => Task::none(),
            },
            Some(Leave::Close) => {
                if std::mem::take(&mut self.layout_moved) {
                    self.keep_layout();
                }
                settings::finish_writing();
                control::forget_contact();
                self.autosave.clear();
                iced::exit()
            }
            None => Task::none(),
        }
    }

    /// Leaves now if nothing would be lost, or else asks first.
    fn ask_to_leave(&mut self, leave: Leave) -> Task<Message> {
        if self.leave_saving {
            return Task::none();
        }
        self.leaving = Some(leave);
        if self.unsaved().is_empty() {
            return self.leave();
        }
        self.export_dialog = false;
        self.compound_dialog = false;
        Task::none()
    }

    /// A window's title: the project's file, marked while it has changes not saved; for a
    /// panel's own window, the panel's name first.
    fn title(&self, window: window::Id) -> String {
        let outermost = match self.parents.first() {
            Some(parent) => project_name(parent.path.as_deref(), parent.history.timeline()),
            None => project_name(self.project_path.as_deref(), self.history.timeline()),
        };
        let mark = if self.unsaved().is_empty() { "" } else { "*" };
        match self.away.iter().find(|away| away.window == window) {
            Some(away) => format!("{} - {mark}{outermost} - cannotcut", away.part.name()),
            None => format!("{mark}{outermost} - cannotcut"),
        }
    }

    /// Starts on the next file waiting to be imported. What it holds is found out on a thread of
    /// its own, one file at a time so they keep the order they were chosen in.
    fn add_next(&mut self) -> Task<Message> {
        let Some(Adding { path, .. }) = self.adding.front().filter(|_| !self.importing) else {
            return Task::none();
        };
        self.importing = true;
        let (path, rate) = (path.clone(), self.history.timeline().rate());
        let (sender, read) = oneshot::channel();
        let file = path.clone();
        let _ = std::thread::Builder::new()
            .name("cannotcut-import".to_string())
            .spawn(move || {
                let _ = sender.send(cannotcut_control::import(&file, rate));
            });
        // Were the thread not to start, the sender is dropped with it.
        let read = async move {
            read.await.unwrap_or_else(|_| Err("the file could not be looked into".to_string()))
        };
        Task::perform(read, move |asset| Message::Imported(path.clone(), asset))
    }

    /// Takes in what a file being imported holds: into the media panel, and onto the timeline
    /// too for one that is to go there.
    fn imported(&mut self, path: &Path, asset: Result<Asset, String>) -> Task<Message> {
        // Another project may have been opened since.
        if !self.importing || self.adding.front().is_none_or(|front| front.path != path) {
            return Task::none();
        }
        self.importing = false;
        let Some(Adding { folder, placed, .. }) = self.adding.pop_front() else {
            return Task::none();
        };
        let asset = asset.map(|asset| Asset { folder, ..asset });
        let mut shown = Task::none();
        match asset {
            Ok(asset) if placed => shown = self.append_asset(&asset),
            Ok(asset) => {
                let known = self.history.timeline().assets().iter().any(|own| own.is_same(&asset.media));
                self.notice = known.then(|| format!("{} is in the media panel already", file_name(path)));
                if !known {
                    self.typing = None;
                    // The tracks stay as they are, so whatever plays plays on.
                    if let Err(error) = self.history.apply(&Edit::AddAssets { assets: vec![asset] }) {
                        self.notice = Some(error.to_string());
                    }
                }
            }
            Err(error) => self.notice = Some(error),
        }
        Task::batch([shown, self.add_next()])
    }

    /// Puts all of `asset` on the timeline, after what is on the track it goes on by itself.
    fn append_asset(&mut self, asset: &Asset) -> Task<Message> {
        match self.history.timeline().append_asset(asset) {
            Some(edit) => self.place_asset(asset, &edit),
            None => {
                self.notice = Some("that media could not be read, or has no length".to_string());
                Task::none()
            }
        }
    }

    /// Makes the edit that puts `asset` on the timeline, unless it is a project that holds the
    /// one being edited: a project cannot go inside itself.
    fn place_asset(&mut self, asset: &Asset, edit: &Edit) -> Task<Message> {
        if self.uses_this_project(asset) {
            let path = asset.media.path().unwrap_or_default();
            let name = file_name(&path);
            self.preview = None;
            self.notice = Some(format!("{name} uses this project, so it cannot go inside it"));
            return self.show_playhead();
        }
        self.edit(edit)
    }

    fn uses_this_project(&self, asset: &Asset) -> bool {
        match (self.own_file(), &asset.media.project) {
            (Some(own), Some(nested)) => nested.holds(own),
            _ => false,
        }
    }

    /// The menu of the clip last right-clicked. Words, shapes and compound clips play no file,
    /// so they have none to replace.
    fn clip_menu(&self) -> Option<Element<'_, Message>> {
        if let Some(at) = self.film_tools.menu_at {
            return Some(self.ruler_menu(at));
        }
        let timeline = self.history.timeline();
        let (track, clip, _) = timeline.clip(self.menu_clip?)?;
        let sound = timeline.track(track)?.kind == TrackKind::Audio;
        let replace = (clip.media.title.is_none() && !clip.media.is_inside()).then(|| {
            Message::ReplaceAsked(Replacing { clip: Some(clip.id), media: clip.media.clone(), sound })
        });
        let look = (!self.copied.is_empty()).then(|| FilmAction::PasteLookAsked.into());
        // On all that are selected, when it is one of them.
        let clips: Vec<ClipId> = if self.selected.contains(&clip.id) { self.selected.clone() } else { vec![clip.id] };
        let of = |on: bool| -> Vec<ClipId> {
            let fits = |id: &ClipId| {
                timeline.clip(*id).is_some_and(|(_, clip, _)| clip.attached != on) && (!on || timeline.host_of(*id).is_some())
            };
            clips.iter().copied().filter(fits).collect()
        };
        let (attach, detach) = (of(true), of(false));
        let count = |clips: &[ClipId]| if clips.len() > 1 { format!(" ({})", clips.len()) } else { String::new() };
        let mut entries = vec![("Replace file...".to_string(), replace), ("Paste look...".to_string(), look)];
        if !detach.is_empty() {
            entries.push((format!("Detach{}", count(&detach)), Some(Message::ClipsAttached(detach.clone(), false))));
        }
        if !attach.is_empty() || detach.is_empty() {
            let words = format!("Attach to the clip below{}", count(&attach));
            entries.push((words, (!attach.is_empty()).then(|| Message::ClipsAttached(attach, true))));
        }
        Some(more_menu(entries))
    }

    /// Finds out, on a thread of its own, what the file at `path` holds that is to play instead.
    fn read_replacement(&mut self, replacing: Replacing, path: PathBuf) -> Task<Message> {
        let rate = self.history.timeline().rate();
        let (sender, read) = oneshot::channel();
        let _ = std::thread::Builder::new()
            .name("cannotcut-import".to_string())
            .spawn(move || {
                let _ = sender.send(cannotcut_control::import(&path, rate));
            });
        let read = async move {
            read.await.unwrap_or_else(|_| Err("the file could not be looked into".to_string()))
        };
        Task::perform(read, move |asset| Message::ReplaceRead(replacing.clone(), asset))
    }

    /// Plays `asset` in place of a clip's file, or of a file wherever it plays.
    fn replace_file(&mut self, replacing: &Replacing, asset: &Asset) -> Task<Message> {
        if self.uses_this_project(asset) {
            let name = file_name(&asset.media.path().unwrap_or_default());
            self.notice = Some(format!("{name} uses this project, so it cannot go inside it"));
            return Task::none();
        }
        let Some(edit) = replacing.edit(self.history.timeline(), asset) else {
            // Another project was opened meanwhile, or it was taken out.
            self.notice = Some("what was to be replaced is no longer there".to_string());
            return Task::none();
        };
        // The file may be the same one, written anew: nothing known of it before counts.
        if let Some(path) = asset.media.file(self.project_folder.as_deref()) {
            let key = file_key(&path);
            self.sources.retain(|source| source.target != key);
            self.waveform_files.remove(&key);
            self.waveforms_asked.remove(&key);
            self.picture_sizes.remove(&key);
            self.forget_file(&path);
        }
        self.edit(&edit)
    }

    /// The window the timeline is in.
    fn timeline_window(&self) -> window::Id {
        let away = self.away.iter().find(|away| away.part == Part::Timeline);
        away.map_or(self.main_window, |away| away.window)
    }

    /// Follows media being dragged to `at` in `window`, which hears of the pointer outside it
    /// too while the button is down.
    fn drag_asset(&mut self, window: window::Id, at: iced::Point) {
        let shift = |over: window::Id| match (self.window_at.get(&window), self.window_at.get(&over)) {
            (Some(from), Some(to)) if window != over => *from - *to,
            _ => iced::Vector::ZERO,
        };
        let (at_timeline, at_viewer) = (at + shift(self.timeline_window()), at + shift(self.viewer_window()));
        if let Some(drag) = &mut self.asset_drag
            && drag.window == window
            && !drag.dropped
        {
            // The press itself does not say where it was; the first move does.
            let from = *drag.from.get_or_insert(at);
            drag.moving |= from.distance(at) >= ASSET_DRAG_THRESHOLD;
            drag.at = at_timeline;
            drag.at_viewer = at_viewer;
            // Slid out over the viewer, the list makes way for it.
            if drag.moving && matches!(drag.what, Carried::Shape(..)) {
                self.drawer = None;
            }
        }
    }

    /// Makes the edit that adds a shape, and selects it.
    fn shape_added(&mut self, edit: &Edit) -> Task<Message> {
        self.typing = None;
        match self.history.apply(edit) {
            Ok(created) => {
                self.notice = None;
                self.selected = created.into_iter().collect();
                self.details_tab = DetailsTab::Clip;
                self.tab_before_sound = None;
            }
            Err(error) => self.notice = Some(error.to_string()),
        }
        self.timeline_changed()
    }

    /// Adds a shape at the playhead, over everything, with its middle at `at` of the frame, in
    /// the frame's units: one step to undo.
    fn drop_shape(&mut self, plate: Plate, at: [f32; 2]) -> Task<Message> {
        let timeline = self.history.timeline();
        let length = (SHAPE_SECONDS * timeline.rate().as_f64()).round() as i64;
        let add = timeline.add_shape_on_top(Title::shape(plate), self.playhead, length);
        // Which clip it will be, for the same edit to place it.
        let Ok(Some(clip)) = timeline.clone().apply(&add) else {
            return self.shape_added(&add);
        };
        let place = Edit::SetTransform { clip, transform: shape_drop::placed(at) };
        self.shape_added(&Edit::Many { label: "Add shape", edits: vec![add, place] })
    }

    /// Opens the project a clip plays in place of the one it sits in, which waits on the path
    /// in the header. The playhead goes to the frame of that project it stood on.
    fn step_inside(&mut self, id: ClipId) -> Task<Message> {
        let timeline = self.history.timeline();
        let Some((_, clip, start)) = timeline.clip(id) else {
            return Task::none();
        };
        let Some(nested) = clip.media.project.clone() else {
            if clip.media.is_project() {
                self.notice = Some(format!("the project of \"{}\" could not be read", clip.name));
            }
            return Task::none();
        };
        let offset = (self.playhead - start).clamp(0, clip.duration - 1);
        let frame = clip.media_frame(offset, timeline.rate());
        self.stop_playing();
        self.preview = None;
        self.compound_dialog = false;
        self.selecting = false;
        // A linked project's paths start at its file; those of one kept inside start where
        // this project's do, and it has no file to save.
        let inside = nested.path.is_none();
        let (path, folder) = match &nested.path {
            Some(path) => (Some(path.clone()), nested.folder.clone()),
            None => (None, self.project_folder.clone()),
        };
        let parent = Parent {
            history: std::mem::replace(&mut self.history, History::new(nested.timeline.clone())),
            path: std::mem::replace(&mut self.project_path, path),
            folder: std::mem::replace(&mut self.project_folder, folder),
            unchanged: std::mem::replace(&mut self.unchanged, nested.timeline.clone()),
            playhead: self.playhead,
            selected: std::mem::take(&mut self.selected),
            view: self.timeline_view.take(),
            entered: id,
            inside,
        };
        self.parents.push(parent);
        self.nest_step += 1;
        self.notice = None;
        self.playhead = frame;
        self.rate_followed = (self.nest_step, self.history.timeline().rate());
        // Decoders stay open: they are known by file, so the pictures inside carry on.
        self.timeline_changed()
    }

    /// Goes back to the project at `level` of the path. Each project stepped out of that has
    /// changes passes them on: a linked one is saved, so the projects using it show them; a
    /// compound clip kept inside gives the project around it an edit to undo. The project
    /// arrived at loads the projects it uses afresh; saving and loading are off the UI thread.
    fn step_out(&mut self, level: usize) -> Task<Message> {
        if level >= self.parents.len() {
            return Task::none();
        }
        self.stop_playing();
        self.preview = None;
        self.compound_dialog = false;
        self.selecting = false;
        // Innermost first, so that what changed inside reaches the project around it before
        // that one is passed on or read.
        let mut saves = Vec::new();
        while self.parents.len() > level {
            let parent = self.parents.pop().expect("there are parents left");
            let left = std::mem::replace(&mut self.history, parent.history);
            let changed = !self.unchanged.same_as(left.timeline());
            if parent.inside {
                if changed {
                    let media = Arc::new(TimelineMedia::inside(left.timeline().clone()));
                    let edit = Edit::SetMedia {
                        clip: parent.entered,
                        media,
                    };
                    if let Err(error) = self.history.apply(&edit) {
                        self.notice = Some(error.to_string());
                    }
                }
            } else if changed && let Some(path) = self.project_path.clone() {
                saves.push((left.timeline().clone(), path));
            }
            self.project_path = parent.path;
            self.project_folder = parent.folder;
            self.unchanged = parent.unchanged;
            self.playhead = parent.playhead;
            self.selected = parent.selected;
            self.timeline_view = parent.view;
        }
        self.nest_step += 1;
        let step = self.nest_step;
        let timeline = self.history.timeline().clone();
        let folder = self.project_folder.clone().unwrap_or_default();
        let work = async move {
            let mut saved = Vec::new();
            for (timeline, path) in saves {
                timeline.save(&path).map_err(|error| error.to_string())?;
                saved.push(file_name(&path));
            }
            let projects = Projects::load(&timeline, &folder).map_err(|error| error.to_string())?;
            Ok((Arc::new(projects), saved))
        };
        let shown = self.timeline_changed();
        Task::batch([
            Task::perform(work, move |result| Message::SteppedOut(step, result)),
            shown,
        ])
    }

    /// An open source for a media file to show `frame` from, opening one if need be. `target`
    /// is the file's key ([`file_key`]). A file can be open more than once; the source whose
    /// decoder is nearest that frame is taken, other than those in `avoid`, which are at work
    /// on other pictures. Returns the source's place in `sources` and the task that brings in
    /// its events.
    fn source(
        &mut self,
        target: &str,
        path: &Path,
        frame: u64,
        avoid: &[u64],
    ) -> Result<(usize, Task<Message>), String> {
        let mut task = Task::none();
        self.sources.retain(|source| source.failed.is_none_or(|at| at.elapsed() < OPEN_AGAIN));
        let nearest = (0..self.sources.len())
            .filter(|index| {
                let source = &self.sources[*index];
                source.target == target && !avoid.contains(&source.generation)
            })
            .min_by_key(|index| {
                let last = self.sources[*index].last_frame;
                last.map_or(u64::MAX, |last| last.abs_diff(frame))
            });
        match nearest {
            Some(index) => {
                let source = self.sources.remove(index);
                self.sources.push(source);
            }
            None => {
                self.generation += 1;
                let generation = self.generation;
                let (sender, events) = mpsc::unbounded();
                let options = Options {
                    cache_bytes: SOURCE_CACHE_BYTES,
                    ..Options::default()
                };
                let scrubber = Scrubber::open(path, options, move |event| {
                    let _ = sender.unbounded_send(event);
                })
                .map_err(|error| error.to_string())?;
                self.sources.push(Source {
                    generation,
                    target: target.to_string(),
                    name: path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    scrubber,
                    info: None,
                    form: None,
                    last_frame: None,
                    resting: false,
                    failed: None,
                });
                task = Task::run(events, move |event| Message::Media(generation, event.into()));
                // Closing a source ends its decode thread and frees its pictures. Those at work
                // stay open, however many that takes.
                let mut at_work = self.layers_at_work();
                at_work.extend(self.warming.iter().copied());
                at_work.extend(avoid.iter().copied());
                at_work.push(generation);
                while self.sources.len() > MAX_OPEN_SOURCES {
                    let idle = self
                        .sources
                        .iter()
                        .position(|source| !at_work.contains(&source.generation));
                    match idle {
                        Some(index) => drop(self.sources.remove(index)),
                        None => break,
                    }
                }
            }
        }
        Ok((self.sources.len() - 1, task))
    }

    /// Asks for the picture of the frame under the playhead; while an edit is being dragged, of
    /// the frame that edit wants looked at.
    fn show_playhead(&mut self) -> Task<Message> {
        let look_at = self.preview.as_ref().and_then(|preview| preview.look_at);
        self.show_frame(look_at.unwrap_or(self.playhead))
    }

    /// Asks for the pictures of timeline frame `at`, one for each layer; while an edit is being
    /// dragged, of the timeline as that edit would leave it. While playing, the layers on
    /// screen are left to the clock (`play_tick`): this only asks ahead.
    fn show_frame(&mut self, at: i64) -> Task<Message> {
        let Some(form) = self.form else {
            // The first picture waits until the viewer knows what it wants.
            return Task::none();
        };
        let timeline = match &self.preview {
            Some(preview) => &preview.timeline,
            None => self.history.timeline(),
        };
        let wanted: Vec<Wanted> = timeline
            .shots_at(at)
            .iter()
            .map(|shot| Wanted {
                key: shot.key.clone(),
                framing: shot.framing.clone(),
                reveal: shot.reveal,
                title: shot.title(),
                pose: shot.pose.clone(),
                styled: shot.framing.2.has_edges(),
                media_frame: shot.media_frame.max(0) as u64,
                location: self.location(shot),
                name: shot.clip.name.clone(),
            })
            .collect();
        let playing = self.playback.is_some();
        if wanted.is_empty() {
            // Nothing plays here: the viewer goes black. While playing that waits for the
            // clock to get there.
            self.pending = None;
            if !playing {
                self.layers.clear();
            }
            return Task::none();
        }
        let top = wanted.len() - 1;
        let mut tasks = Vec::new();
        let mut layers = Vec::new();
        let mut used: Vec<u64> = Vec::new();
        for (place, wanted) in wanted.into_iter().enumerate() {
            if let Some(title) = &wanted.title {
                let shown = self.title_shown(title, wanted.pose.as_ref(), wanted.styled);
                if !playing {
                    layers.push(Layer {
                        key: wanted.key,
                        framing: wanted.framing,
                        reveal: wanted.reveal,
                        generation: None,
                        shown: Some(shown),
                    });
                }
                continue;
            }
            let Some((target, path)) = wanted.location else {
                self.notice = Some(format!("the media of \"{}\" is missing", wanted.name));
                continue;
            };
            let (index, task) = match self.source(&target, &path, wanted.media_frame, &used) {
                Ok(found) => found,
                Err(error) => {
                    self.notice = Some(error);
                    continue;
                }
            };
            tasks.push(task);
            let source = &mut self.sources[index];
            let generation = source.generation;
            let request = source.request(wanted.media_frame, form.showing(&wanted.framing, playing), playing);
            used.push(generation);
            self.warming.retain(|warming| *warming != generation);
            if let Some(playback) = &mut self.playback {
                playback
                    .requests
                    .push_back((generation, request, at, wanted.key.clone()));
                while playback.requests.len() > REMEMBERED_REQUESTS {
                    playback.requests.pop_front();
                }
            }
            // The top picture's arrival is what the readout times.
            if place == top {
                self.pending = Some(Pending {
                    generation,
                    request,
                    at: Instant::now(),
                    seen: false,
                });
            }
            if !playing {
                // Until its new picture comes, a layer shows the one it had, or else the one
                // that was in its place: never a gap.
                let held = self
                    .layers
                    .iter()
                    .position(|layer| layer.key == wanted.key)
                    .or((place < self.layers.len()).then_some(place))
                    .and_then(|index| self.layers[index].shown.take());
                layers.push(Layer {
                    key: wanted.key,
                    framing: wanted.framing,
                    reveal: wanted.reveal,
                    generation: Some(generation),
                    shown: held,
                });
            }
        }
        if !playing {
            self.layers = layers;
        }
        Task::batch(tasks)
    }

    /// Where the media file of a picture is: its key ([`file_key`]) and its path on disk. None
    /// when it is missing.
    fn location(&self, shot: &Shot) -> Option<(String, PathBuf)> {
        let path = shot.file(self.project_folder.as_deref())?;
        Some((file_key(&path), path))
    }

    /// While playing, gets the decoder for the clip after the next cut ready a little ahead of
    /// time: opened, and on that clip's first frame. Without this the picture would stand still
    /// at every cut for as long as opening and seeking take.
    fn warm_up(&mut self) -> Task<Message> {
        let (Some(form), Some(playback)) = (self.form, &mut self.playback) else {
            return Task::none();
        };
        let timeline = self.history.timeline();
        let rate = timeline.rate();
        if playback.cut.is_none_or(|cut| cut <= self.playhead) {
            playback.cut = timeline.next_picture_change(self.playhead);
            playback.warmed = false;
        }
        let Some(cut) = playback.cut else {
            return Task::none();
        };
        let ahead = (WARM_UP_SECONDS * rate.as_f64()) as i64;
        if playback.warmed || cut - self.playhead > ahead {
            return Task::none();
        }
        playback.warmed = true;
        let pictures = |frame: i64| -> Vec<(Vec<ClipId>, u64, Option<(String, PathBuf)>)> {
            timeline
                .shots_at(frame)
                .iter()
                .map(|shot| {
                    let media_frame = shot.media_frame.max(0) as u64;
                    (shot.key.clone(), media_frame, self.location(shot))
                })
                .collect()
        };
        let after = pictures(cut);
        let before = pictures(cut - 1);
        // As they will be asked for once shown: another size would drop what is got ready here.
        let playing = self.playback.is_some();
        let forms: Vec<Form> = timeline.shots_at(cut).iter().map(|shot| form.showing(&shot.framing, playing)).collect();
        let mut at_work = self.layers_at_work();
        let mut tasks = Vec::new();
        for ((key, frame, location), form) in after.into_iter().zip(forms) {
            let Some((target, path)) = location else {
                continue;
            };
            // A layer going on past the cut needs nothing. Where the next clip goes on in the
            // file from where one before stops, the decoder at work simply carries on.
            let carries_on = before.iter().any(|(before_key, stops_at, before_location)| {
                *before_key == key
                    || before_location.as_ref().is_some_and(|(before_target, _)| {
                        *before_target == target
                            && (*stops_at..=stops_at + CARRY_ON_FRAMES).contains(&frame)
                    })
            });
            if carries_on {
                continue;
            }
            if let Ok((index, task)) = self.source(&target, &path, frame, &at_work) {
                let source = &mut self.sources[index];
                at_work.push(source.generation);
                self.warming.push(source.generation);
                // Its picture is not shown; asking for it is what puts the decoder in place.
                source.request(frame, form, playing);
                tasks.push(task);
            }
        }
        Task::batch(tasks)
    }

    /// A display frame while playing: the clock says which timeline frame is due, the picture
    /// for it goes on screen if it has arrived, and the frame a little further on is asked for.
    /// A decoder that cannot keep up leaves frames out; it does not slow the film down.
    fn play_tick(&mut self) -> Task<Message> {
        self.follow_sound_output();
        let rate = self.history.timeline().rate().as_f64();
        let last_frame = self.last_frame();
        let Some(playback) = &mut self.playback else {
            return Task::none();
        };
        // Not the time the display frame was stamped with: the tick arrives one or two display
        // frames after that, and which of the two changes from run to run, which would move
        // the pictures against the sound by as much. What is drawn now goes up next.
        let now = playback.ticks.steady(Instant::now());
        self.levels.hear(self.sound.levels(now), now);
        let frame = match playback.clock {
            Clock::Sound { asked_at } => match self.sound.position(now) {
                Some(seconds) => playback.frame_at(seconds * rate),
                // The sound card does not answer: the system clock takes over from here.
                None if now.saturating_duration_since(asked_at) > SOUND_START_LIMIT => {
                    self.sound.stop();
                    playback.clock = Clock::Wall {
                        started: now,
                        from: self.playhead,
                    };
                    self.playhead
                }
                // The pictures wait for the sound to start.
                None => self.playhead,
            },
            Clock::Wall { started, from } => {
                let elapsed = now.saturating_duration_since(started).as_secs_f64();
                playback.frame_at(from as f64 + elapsed * rate)
            }
        };
        // The sound card's first guesses at its delay can be a few milliseconds out; the
        // playhead never steps back for that.
        let frame = frame.clamp(self.playhead, last_frame);
        self.playhead = frame;

        // The newest picture that is due for each layer; older ones it overtook are dropped.
        let mut due: Vec<(Vec<ClipId>, u64, Shown)> = Vec::new();
        while playback.ready.front().is_some_and(|(at, ..)| *at <= frame) {
            if let Some((_, key, generation, shown)) = playback.ready.pop_front() {
                due.retain(|(due_key, ..)| *due_key != key);
                due.push((key, generation, shown));
            }
        }
        let ahead = (frame + (LEAD_SECONDS * rate).ceil() as i64).min(last_frame);
        let ask = (ahead > playback.asked).then(|| playback.asked = ahead);
        let any_due = !due.is_empty();
        self.place_layers(frame, due);
        if any_due {
            if let Some(stats) = &mut self.play_stats {
                if let Some(last) = stats.last {
                    let gap = now.saturating_duration_since(last);
                    stats.steps += 1;
                    stats.stepping += gap;
                    // The picture on screen when play was pressed does not count: what follows
                    // it is the start-up, not a stutter.
                    if stats.pictures > 1 {
                        stats.longest_gap = stats.longest_gap.max(gap);
                    }
                }
                stats.pictures += 1;
                stats.last = Some(now);
            }
        }
        if self.layers.is_empty() {
            // Nothing plays here. The wait for the next picture is no stutter.
            if let Some(stats) = &mut self.play_stats {
                stats.last = None;
            }
        }
        if frame >= last_frame {
            self.stop_playing();
            return self.show_playhead();
        }
        let asked = if ask.is_some() {
            self.show_frame(ahead)
        } else {
            Task::none()
        };
        Task::batch([asked, self.warm_up()])
    }

    /// The layers at timeline frame `frame` while playing, with the pictures `due` for them
    /// (layer, source, picture). A layer whose picture is not due yet shows the one it had, or
    /// else the one that was in its place.
    fn place_layers(&mut self, frame: i64, mut due: Vec<(Vec<ClipId>, u64, Shown)>) {
        type Words = Option<(Title, Option<cannotcut_timeline::Pose>, bool)>;
        let (at_frame, titles): (Vec<(Vec<ClipId>, Framing, Reveal)>, Vec<Words>) = self
            .history
            .timeline()
            .shots_at(frame)
            .iter()
            .map(|shot| {
                let placed = (shot.key.clone(), shot.framing.clone(), shot.reveal);
                let words = shot
                    .title()
                    .map(|title| (title, shot.pose.clone(), shot.framing.2.has_edges()));
                (placed, words)
            })
            .unzip();
        let mut drawn: Vec<Option<Shown>> = titles
            .iter()
            .map(|words| {
                words
                    .as_ref()
                    .map(|(title, pose, styled)| self.title_shown(title, pose.as_ref(), *styled))
            })
            .collect();
        let mut before: Vec<Option<Layer>> = self.layers.drain(..).map(Some).collect();
        let mut layers: Vec<Layer> = at_frame
            .iter()
            .enumerate()
            .map(|(place, (key, framing, reveal))| {
                if let Some(shown) = drawn[place].take() {
                    return Layer {
                        key: key.clone(),
                        framing: framing.clone(),
                        reveal: *reveal,
                        generation: None,
                        shown: Some(shown),
                    };
                }
                let kept = before
                    .iter()
                    .position(|layer| layer.as_ref().is_some_and(|layer| layer.key == *key))
                    .and_then(|index| before[index].take());
                let arrived = due
                    .iter()
                    .position(|(due_key, ..)| due_key == key)
                    .map(|index| due.swap_remove(index));
                match (arrived, kept) {
                    (Some((_, generation, shown)), _) => Layer {
                        key: key.clone(),
                        framing: framing.clone(),
                        reveal: *reveal,
                        generation: Some(generation),
                        shown: Some(shown),
                    },
                    (None, Some(layer)) => Layer {
                        // The picture it had, held steady as that one is.
                        framing: Framing(
                            framing.0.clone(),
                            framing.1.clone(),
                            cannotcut_timeline::Drawn { steady: layer.framing.2.steady, ..framing.2 },
                        ),
                        reveal: *reveal,
                        ..layer
                    },
                    (None, None) => Layer {
                        key: key.clone(),
                        framing: framing.clone(),
                        reveal: *reveal,
                        generation: None,
                        shown: None,
                    },
                }
            })
            .collect();
        for (place, layer) in layers.iter_mut().enumerate() {
            if layer.shown.is_none() {
                layer.shown = before
                    .get_mut(place)
                    .and_then(|old| old.as_mut())
                    .and_then(|old| old.shown.take());
            }
        }
        self.layers = layers;
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let before = self.overlays();
        let selected = self.selected_clip();
        let task = self.handle(message);
        if self.selected_clip() != selected {
            self.follow_selection();
            self.follow_dips();
        }
        self.rest_idle_sources();
        // Whatever opened eases in.
        self.ease_in(before);
        self.follow_title_editor();
        self.follow_film_tools();
        // Whatever happened may have put a new file on the timeline.
        Task::batch([task, self.read_waveforms(), self.look_into_media(), self.follow_subtitles(), self.listen_to_clip()])
    }

    /// Brings up the Audio tab for a sound clip just selected, as the others have little for it;
    /// a clip with pictures selected after it gets the tab that was open before.
    fn follow_selection(&mut self) {
        let timeline = self.history.timeline();
        let Some((track, ..)) = self.selected_clip().and_then(|id| timeline.clip(id)) else {
            return;
        };
        if timeline.track(track).is_some_and(|track| track.kind == TrackKind::Audio) {
            self.tab_before_sound.get_or_insert(self.details_tab);
            self.details_tab = DetailsTab::Audio;
        } else if let Some(tab) = self.tab_before_sound.take() {
            self.details_tab = tab;
        }
    }

    /// Keeps the words box showing the selected text clip's words: a fresh box when another
    /// clip is selected, or when its words changed other than by typing there (undo, redo).
    fn follow_title_editor(&mut self) {
        let wanted = self.sole_clip().and_then(|id| {
            let (_, clip, _) = self.history.timeline().clip(id)?;
            Some((id, clip.media.title.as_ref()?.text.clone()))
        });
        let Some((id, words)) = wanted else {
            self.title_editor = None;
            return;
        };
        let stale = self.title_editor.as_ref().is_none_or(|(held, content)| {
            *held != id || plain_lines(&content.text()) != words
        });
        if stale {
            self.title_editor = Some((id, text_editor::Content::with_text(&words)));
        }
    }

    /// Asks for the waveform of every media file on the timeline that has none yet.
    fn read_waveforms(&mut self) -> Task<Message> {
        let mut wanted = Vec::new();
        let mut shown = Waveforms::new();
        let folder = self.project_folder.as_deref();
        for track in self.history.timeline().tracks() {
            // Photos have no sound.
            for (_, clip) in track.clips().filter(|(_, clip)| !clip.media.is_photo()) {
                let (Some(target), Some(path)) = (&clip.media.target, clip.media.file(folder))
                else {
                    continue;
                };
                // Read by file, found by the panel by the media's name in the project.
                let key = file_key(&path);
                match self.waveform_files.get(&key) {
                    Some(waveform) => drop(shown.insert(target.clone(), waveform.clone())),
                    None if !self.waveforms_asked.contains(&key) => wanted.push((key, path)),
                    None => {}
                }
            }
        }
        self.waveforms = shown;
        for (key, path) in wanted {
            if self.waveforms_asked.insert(key.clone()) {
                self.waveform_queue.push_back((key, path));
            }
        }
        self.next_waveform()
    }

    /// Reads the next waveform waiting, on a thread of its own: it takes reading the file's
    /// whole sound. One at a time, so the files being played from keep the disk to themselves.
    fn next_waveform(&mut self) -> Task<Message> {
        if self.reading_waveform {
            return Task::none();
        }
        let Some((target, path)) = self.waveform_queue.pop_front() else {
            return Task::none();
        };
        let (sender, read) = oneshot::channel();
        let started = std::thread::Builder::new()
            .name("cannotcut-waveform".to_string())
            .spawn(move || {
                let _ = sender.send(Waveform::read(&path, WAVEFORM_RATE));
            });
        if started.is_err() {
            return Task::none();
        }
        self.reading_waveform = true;
        Task::perform(
            async move { read.await.ok().and_then(Result::ok).flatten().map(Arc::new) },
            move |waveform| Message::WaveformRead(target.clone(), waveform),
        )
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::AddRequested => return ask(self.main_window, pick_clips, Message::FilesChosen),
            Message::FilesChosen(paths) => {
                self.files_over = false;
                self.media_tab = MediaTab::Media;
                return self.add_files(paths);
            }
            Message::ReplaceAsked(replacing) => {
                let old = replacing.media.path().map(|path| {
                    self.project_folder.as_deref().map_or_else(|| path.clone(), |folder| folder.join(&path))
                });
                let sound = replacing.sound;
                self.replacing = Some(replacing);
                let pick = move |dialog| pick_replacement(dialog, old, sound);
                return ask(self.main_window, pick, Message::ReplaceChosen);
            }
            Message::ReplaceChosen(path) => {
                if let (Some(replacing), Some(path)) = (self.replacing.take(), path) {
                    return self.read_replacement(replacing, path);
                }
            }
            Message::ReplaceRead(replacing, Ok(asset)) => return self.replace_file(&replacing, &asset),
            Message::ReplaceRead(_, Err(error)) => self.notice = Some(error),
            Message::FilesFound(files) => {
                if files.is_empty() {
                    self.notice = Some("there is no video, sound or project in that folder".to_string());
                }
                let files = files.into_iter();
                self.adding.extend(files.map(|(path, folder)| Adding { path, folder, placed: false }));
                return self.add_next();
            }
            Message::RendererProbed(on_gpu) => {
                if self.viewer.is_none() {
                    self.viewer = Some(if on_gpu {
                        ViewerPath::Shader
                    } else {
                        ViewerPath::Cpu
                    });
                    return self.viewer_changed();
                }
            }
            Message::ViewerResized(area) => {
                self.viewer_area = Some(area);
                if self.scale_factor.is_none() {
                    let window = self.viewer_window();
                    return window::scale_factor(window)
                        .map(move |scale_factor| Message::Rescaled(window, scale_factor));
                }
                return self.viewer_changed();
            }
            Message::Rescaled(window, scale_factor) => {
                // The picture is made for the screen the viewer is on.
                if window == self.viewer_window() {
                    self.scale_factor = Some(scale_factor);
                    return self.viewer_changed();
                }
            }
            Message::ResizeTick => {
                if self
                    .resized_at
                    .is_some_and(|at| at.elapsed() >= RESIZE_SETTLE)
                {
                    self.resized_at = None;
                    return self.adopt_form();
                }
            }
            Message::Media(generation, event) => return self.media_event(generation, event),
            Message::Uploaded {
                generation,
                order,
                picture,
                allocation,
            } => match allocation {
                Some(allocation) => {
                    self.show(generation, order, picture, Displayed::Image(allocation));
                }
                None => self.notice = Some("could not upload a picture to the GPU".to_string()),
            },
            Message::NewRequested => return self.ask_to_leave(Leave::New),
            Message::OpenRequested => return self.ask_to_leave(Leave::Open),
            Message::RecentShown(shown) => self.menu_recent = shown,
            Message::RecentChosen(path) => {
                // Moved or deleted since: it is no use on the list.
                if !path.is_file() {
                    self.notice = Some(format!("{} is not there any more", path.display()));
                    self.settings.forget_project(&path);
                    return Task::none();
                }
                if !self.leave_saving {
                    self.recent_wanted = Some(path);
                }
                return self.ask_to_leave(Leave::Recent);
            }
            Message::RecentCleared => {
                self.settings.recent.clear();
                self.settings.save_recent();
            }
            Message::CloseRequested(window) if window == self.main_window => {
                return self.ask_to_leave(Leave::Close);
            }
            Message::CloseRequested(window) => return self.put_back(window),
            Message::LeaveSave => return self.save_and_leave(None),
            Message::LeaveSaveChosen(Some(path)) => return self.save_and_leave(Some(path)),
            Message::LeaveSaveChosen(None) => {}
            Message::LeaveSaved(saved, error) => {
                let names: Vec<String> = saved.iter().map(|saved| file_name(&saved.path)).collect();
                for saved in saved {
                    if saved.step == self.nest_step {
                        self.project_saved(saved);
                    }
                }
                if let Some(error) = error {
                    // The question stays, to go on without saving or to stay.
                    self.leave_saving = false;
                    self.notice = Some(error);
                    return Task::none();
                }
                self.notice = Some(format!("Saved {}", names.join(", ")));
                return self.leave();
            }
            Message::LeaveDiscard => return self.leave(),
            Message::LeaveCancel => self.leaving = None,
            Message::SelectToggled => self.selecting = !self.selecting,
            Message::MoreOpened(bar) => {
                self.more = Some(bar);
                self.menu_recent = false;
            }
            Message::MoreClosed => self.more = None,
            Message::FromMenu(message) => {
                // Turning to another page of the menu leaves it open.
                if !matches!(*message, Message::RecentShown(_)) {
                    self.more = None;
                }
                return self.update(*message);
            }
            Message::MediaTabChosen(tab) => self.media_tab = tab,
            Message::DetailsTabChosen(tab) => self.details_tab = tab,
            Message::DrawerToggled(side) => {
                self.drawer = (self.drawer != Some(side)).then_some(side);
            }
            Message::DrawerClosed => self.drawer = None,
            Message::SideHidden(side) => {
                self.finish_panel_motion();
                if self.is_hidden(side) {
                    self.show_side(side);
                    self.start_panel_motion(side, false);
                } else if !self.start_panel_motion(side, true) {
                    self.hide_side(side);
                }
                if self.panel_motion.is_none() {
                    self.keep_layout();
                }
            }
            Message::MotionFrame => {
                let now = Instant::now();
                self.tracks_scrolled.step(now);
                if let Some(motion) = &self.panel_motion {
                    let along = motion.progress.value(now);
                    let (from, to) = if motion.hiding {
                        (motion.open, motion.shut)
                    } else {
                        (motion.shut, motion.open)
                    };
                    self.dock.resize(motion.split, from + (to - from) * along);
                    if !motion.progress.moving(now) {
                        self.finish_panel_motion();
                    }
                }
                if self.drawer.is_none() && !self.drawer_out.moving(now) {
                    self.drawer_shown = None;
                }
                if self.more.is_none() && !self.menu_in.moving(now) {
                    self.menu_shown = None;
                }
            }
            Message::WindowDragged(window) => {
                if !self.away.iter().any(|away| away.window == window) {
                    return window::drag(window);
                }
                // A panel's window: it can be dropped on another window, to dock there.
                let grab = self.bar_pointer.get(&window).copied().unwrap_or_default();
                self.moving_away = Some(MovingAway { window, grab });
                self.drop_target = None;
                let mut tasks = vec![window::drag(window)];
                let others = std::iter::once(self.main_window)
                    .chain(self.away.iter().map(|away| away.window));
                for other in others {
                    tasks.push(window::position(other).map(move |at| Message::WindowAt(other, at)));
                    tasks.push(window::size(other).map(move |size| Message::WindowSizeIs(other, size)));
                }
                return Task::batch(tasks);
            }
            Message::BarPointer(window, at) => {
                self.bar_pointer.insert(window, at);
                if self.bar_pressed.take_if(|pressed| *pressed == window).is_some() {
                    return self.update(Message::WindowDragged(window));
                }
            }
            Message::BarPressed(window) => self.bar_pressed = Some(window),
            Message::BarReleased => self.bar_pressed = None,
            Message::WindowAt(window, at) => {
                // Asked for, it comes without the UI's own scale; reported as it moves, with.
                if let Some(at) = at {
                    let scale = theme::ui_scale();
                    self.window_at.insert(window, iced::Point::new(at.x / scale, at.y / scale));
                }
            }
            Message::WindowSizeIs(window, size) => {
                self.window_size.insert(window, size);
            }
            Message::PointerReleased(window) => {
                if self.moving_away.is_some_and(|moving| moving.window == window) {
                    self.moving_away = None;
                    return match self.drop_target.take() {
                        Some(target) => self.drop_away(window, target),
                        None => Task::none(),
                    };
                }
            }
            Message::AwayTabChosen(window, index) => {
                if let Some(away) = self.away.iter_mut().find(|away| away.window == window)
                    && let Some((part, back)) = away.tabs.get_mut(index)
                {
                    std::mem::swap(&mut away.part, part);
                    std::mem::swap(&mut away.back, back);
                    self.scale_factor = None;
                    self.keep_layout();
                }
            }
            Message::ViewerBarPressed => {
                self.viewer_moving = true;
                self.drop_target = None;
                let main = self.main_window;
                return window::size(main).map(move |size| Message::WindowSizeIs(main, size));
            }
            Message::ViewerDraggedTo(window, at) => {
                if self.viewer_moving && window == self.main_window {
                    let viewer = self.viewer_pane();
                    self.drop_target = self
                        .window_size
                        .get(&self.main_window)
                        .and_then(|size| self.dock_region_at(*size, at))
                        .filter(|(pane, _)| Some(*pane) != viewer)
                        .map(|(pane, edge)| DropTarget::Pane(pane, edge));
                }
            }
            Message::ViewerReleased => {
                if !std::mem::take(&mut self.viewer_moving) {
                    return Task::none();
                }
                match (self.drop_target.take(), self.viewer_pane()) {
                    (Some(DropTarget::Pane(target, edge)), Some(viewer)) => {
                        let region = pane_grid::Region::Edge(edge);
                        self.dock.drop(viewer, pane_grid::Target::Pane(target, region));
                        self.scale_factor = None;
                        self.keep_layout();
                    }
                    // Let go outside the window: the viewer in a window of its own, there.
                    _ => {
                        return placement::pointer_outside(self.main_window)
                            .map(|at| Message::TornOff(Part::Viewer, at));
                    }
                }
            }
            Message::TornOff(part, at) => {
                if let Some(at) = at {
                    return self.pop_out(part, Some(at));
                }
            }
            Message::WindowEdgeDragged(window, edge) => return window::drag_resize(window, edge),
            Message::WindowMinimized(window) => return window::minimize(window, true),
            Message::WindowMaximized(window) => return window::toggle_maximize(window),
            Message::MotionChosen(on) => {
                self.set_look(theme::Look {
                    motion: on,
                    ..theme::look()
                });
            }
            Message::SideKey(side) => {
                return window::size(self.main_window)
                    .map(move |size| Message::SideKeyAt(side, size));
            }
            Message::SideKeyAt(side, size) => {
                if self.is_away(side.part()) {
                    return Task::none();
                }
                return self.update(if size.width >= panels::DOCKED_WIDTH {
                    Message::SideHidden(side)
                } else {
                    Message::DrawerToggled(side)
                });
            }
            Message::DividerPressed(divider) => {
                self.dividing = Some(divider);
                self.dividing_window = None;
                return window::size(self.main_window).map(Message::WindowSized);
            }
            Message::WindowSized(size) => {
                if self.dividing.is_some() {
                    self.dividing_window = Some(size);
                }
            }
            Message::DividerDragged(at) => {
                if let (Some(divider), Some(window)) = (self.dividing, self.dividing_window) {
                    self.divider_dragged(divider, at, window);
                }
            }
            Message::DividerReleased => {
                if self.dividing.take().is_some() {
                    self.keep_layout();
                }
            }
            Message::DividerReset(divider) => {
                self.dividing = None;
                match divider {
                    Divider::Timeline => self.timeline_share = None,
                }
                self.keep_layout();
            }
            Message::DividerHovered(divider) => self.divider_hover = divider,
            Message::PaneDragged(pane_grid::DragEvent::Picked { .. }) => {}
            Message::PaneDragged(pane_grid::DragEvent::Canceled { pane }) => {
                // Let go outside the main window: torn off into a window of its own, there.
                if let Some(part) = self.dock.get(pane).copied() {
                    return placement::pointer_outside(self.main_window)
                        .map(move |at| Message::TornOff(part, at));
                }
            }
            Message::PaneDragged(pane_grid::DragEvent::Dropped { pane, target }) => {
                self.finish_panel_motion();
                self.dock.drop(pane, target);
                self.keep_layout();
            }
            Message::PaneResized(resized) => {
                self.dock.resize(resized.split, resized.ratio);
                self.dock_resizing = true;
            }
            Message::DockSettled => {
                if std::mem::take(&mut self.dock_resizing) {
                    self.keep_layout();
                }
            }
            Message::DockReset => {
                self.panel_motion = None;
                self.more = None;
                let closing: Vec<Task<Message>> =
                    self.away.drain(..).map(|away| window::close(away.window)).collect();
                self.scale_factor = None;
                self.hidden.clear();
                self.dock = dock::starting();
                self.keep_layout();
                return Task::batch(closing);
            }
            Message::PopOut(part) => return self.pop_out(part, None),
            Message::PutBack(window) => return self.put_back(window),
            Message::ViewerFullScreen => return self.fill_screen(),
            Message::FullScreenToggled(window) => {
                if self.away.iter().any(|away| away.window == window && away.visiting) {
                    // Back to the main window, not to whichever program was used before it.
                    let main = window::gain_focus(self.main_window);
                    return main.chain(self.put_back(window));
                }
                if let Some(away) = self.away.iter_mut().find(|away| away.window == window) {
                    away.full_screen = !away.full_screen;
                    self.layout_moved = true;
                    let mode = if away.full_screen {
                        window::Mode::Fullscreen
                    } else {
                        window::Mode::Windowed
                    };
                    return window::set_mode(window, mode);
                }
            }
            Message::ProjectChosen(Some(path)) => {
                return Task::perform(load_project(path), Message::ProjectLoaded);
            }
            Message::ProjectLoaded(Ok((path, timeline))) => {
                if self.autosave.holds(&path) {
                    return self.recover(timeline);
                }
                return self.adopt_project(Some(path), timeline);
            }
            Message::SaveRequested => return self.save_project(None),
            Message::SaveAsRequested => return self.save_as(),
            Message::SaveNextRequested => {
                let (level, _) = self.file_level();
                return match self.level_path(level).map(cannotcut_control::next_version) {
                    Some(path) => self.save_project(Some(path)),
                    None => self.save_as(),
                };
            }
            Message::AutosaveTick => return self.autosave(),
            Message::AutosaveWritten(round, kept) => {
                if let Err(error) = self.autosave.written(round, kept) {
                    self.notice = Some(error);
                }
            }
            Message::RecoverChosen(path) => {
                self.recovered.clear();
                return Task::perform(load_project(path), Message::ProjectLoaded);
            }
            Message::RecoverDismissed => self.recovered.clear(),
            Message::AutosavesOpened => return self.ask_to_leave(Leave::Autosave),
            Message::SaveChosen(Some(path)) => return self.save_project(Some(path)),
            Message::ExportOpened => {
                if self.exporting.is_none() {
                    self.export_dialog = true;
                    return self.read_film_size();
                }
            }
            Message::ExportClosed => self.export_dialog = false,
            Message::AboutOpened => {
                self.more = None;
                self.about = Some(AboutPage::List);
            }
            Message::AboutShown(page) => {
                self.about = Some(page);
                return iced_runtime::widget::operation::snap_to(
                    ABOUT_SCROLL,
                    iced_runtime::widget::operation::RelativeOffset::START,
                );
            }
            Message::AboutClosed => self.about = None,
            Message::AppearanceOpened => {
                self.more = None;
                self.appearance = Some(theme::hex(theme::accent()));
            }
            Message::AppearanceClosed => self.appearance = None,
            Message::AccentChosen(accent) => {
                self.appearance = Some(theme::hex(accent));
                self.set_look(theme::Look {
                    accent,
                    ..theme::look()
                });
            }
            Message::AccentWritten(written) => {
                if let Some(accent) = theme::from_hex(&written) {
                    self.set_look(theme::Look {
                        accent,
                        ..theme::look()
                    });
                }
                self.appearance = Some(written);
            }
            Message::UiFontChosen(font) => {
                self.set_look(theme::Look {
                    font,
                    ..theme::look()
                });
            }
            Message::UiScaleChosen(ui_scale) => {
                self.set_look(theme::Look {
                    ui_scale,
                    ..theme::look()
                });
                // The viewer's pictures are made for its size on screen.
                return self.viewer_changed();
            }
            Message::TextScaleChosen(text_scale) => {
                self.set_look(theme::Look {
                    text_scale,
                    ..theme::look()
                });
            }
            Message::AppearanceReset => {
                self.appearance = Some(theme::hex(theme::DEFAULT_ACCENT));
                self.set_look(theme::Look::default());
                return self.viewer_changed();
            }
            Message::SoundOutputOpened => {
                self.more = None;
                self.sound_outputs = Some(None);
                return Task::perform(sound_output::list_outputs(), Message::SoundOutputsListed);
            }
            Message::SoundOutputsListed(outputs) => {
                if self.sound_outputs.is_some() {
                    self.sound_outputs = Some(Some(outputs));
                }
            }
            Message::SoundOutputChosen(device) => {
                if device != self.settings.sound_output {
                    self.settings.sound_output = device.clone();
                    self.settings.save_sound_output();
                    // Playing goes on through the new output once it is open (`play_tick`).
                    self.sound.choose(device);
                }
            }
            Message::SoundOutputClosed => {
                self.sound_outputs = None;
                if self.sync_test.take().is_some() {
                    self.sound.stop();
                }
            }
            Message::SyncTestToggled => {
                if self.sync_test.take().is_some() {
                    self.sound.stop();
                } else {
                    self.start_sync_test();
                }
            }
            Message::SyncDelayChanged(delay) => {
                if let SoundStatus::Ready { device, .. } = self.sound.status() {
                    self.settings.sound_delays.insert(device, u64::from(delay));
                    self.settings.save_sound_delays();
                    self.sound.set_delay(Duration::from_millis(u64::from(delay)));
                }
            }
            Message::SyncMeasure => {
                if self.sync_test.is_none() {
                    self.start_sync_test();
                }
                if let Some(test) = &mut self.sync_test {
                    test.listen();
                }
            }
            Message::SyncTick => {
                let measured = self.sync_test.as_mut().and_then(|test| {
                    test.finished(|frame| self.sound.reported_heard_at(frame))
                });
                if let Some(lag) = measured {
                    let delay = sound_output::delay_for(lag);
                    if let Some(test) = &mut self.sync_test {
                        test.note_result(lag, delay);
                    }
                    return self.update(Message::SyncDelayChanged(delay));
                }
            }
            Message::ExportResolution(resolution) => self.settings.export.resolution = resolution,
            Message::ExportQuality(quality) => self.settings.export.quality = quality,
            Message::PictureSized(target, size) => {
                self.sizing.remove(&target);
                if let Some(size) = size {
                    self.picture_sizes.insert(target, size);
                }
            }
            Message::ExportRequested => {
                let name = self.history.timeline().name.clone();
                return ask(
                    self.main_window,
                    move |dialog| pick_film_path(dialog, name),
                    Message::ExportChosen,
                );
            }
            Message::ExportChosen(Some(path)) => {
                self.export_dialog = false;
                self.settings.save_export();
                return self.export(path);
            }
            Message::Exported(event) => self.export_event(event),
            Message::Control(request) => return self.control(request),
            Message::ControlAgain(project, request) => return self.control_again(project, request),
            Message::TransparencyToggled(on) => {
                let edit = self.each_selected("Transparency", |clip, _| Some(Edit::SetTransparency { clip: clip.id, on }));
                if let Some(edit) = edit {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::NumberTyped(key, words) => self.number_draft = Some((key, words)),
            Message::NumberCancelled => self.number_draft = None,
            Message::NumberCommitted => {
                let Some((key, words)) = self.number_draft.take() else {
                    return Task::none();
                };
                let Some(number) = number_box::evaluate(&words) else {
                    return Task::none();
                };
                return self.number_set(key, (number / f64::from(key.factor())) as f32);
            }
            Message::ViewZoomedBy(by, at) => {
                if let Some(size) = self.viewer_area {
                    let zoom = self.frame_view.zoom * by;
                    self.frame_view = self.frame_view.zoomed(zoom, at, size, self.frame_shape());
                    return self.viewer_changed();
                }
            }
            Message::ViewZoomedTo(zoom) => {
                if zoom == 1.0 {
                    return self.update(Message::ViewReset);
                }
                if let Some(size) = self.viewer_area {
                    let middle = iced::Point::new(size.width / 2.0, size.height / 2.0);
                    self.frame_view = self.frame_view.zoomed(zoom, middle, size, self.frame_shape());
                    return self.viewer_changed();
                }
            }
            Message::ViewMoved(by) => {
                if let Some(size) = self.viewer_area {
                    self.frame_view = self.frame_view.moved(by, size, self.frame_shape());
                }
            }
            Message::ViewReset => {
                self.frame_view = FrameView::FIT;
                return self.viewer_changed();
            }
            Message::ViewPixels => {
                let zoom = self.pixel_zoom().filter(|zoom| !self.is_pixel_zoomed(*zoom));
                return self.update(zoom.map_or(Message::ViewReset, Message::ViewZoomedTo));
            }
            Message::ViewerPressed(at) => {
                self.typing = None;
                self.selected = self.picture_at(at).into_iter().collect();
            }
            Message::ExportCancelled => {
                if let Some(exporting) = &self.exporting {
                    exporting.export.cancel();
                }
            }
            Message::Saved(Ok(saved)) => {
                self.notice = Some(format!("Saved {}", saved.path.display()));
                if saved.step == self.nest_step {
                    self.project_saved(saved);
                }
            }
            Message::ProjectLoaded(Err(error)) | Message::Saved(Err(error)) => {
                self.notice = Some(error);
            }
            Message::ProjectChosen(None)
            | Message::SaveChosen(None)
            | Message::ExportChosen(None) => {}
            Message::Timeline(action) => match action {
                Action::Scrub(frame) => return self.move_playhead(frame),
                Action::View(view) => self.timeline_view = view,
                Action::Lanes(delta, most) => return self.update(Message::TracksWheel(delta, most)),
                Action::Select(clips) => self.selected = clips,
                Action::Preview(edit) => {
                    let mut timeline = self.history.timeline().clone();
                    if timeline.apply(&edit).is_ok() {
                        // While an edge is trimmed the viewer shows the frame it now stands on.
                        let look_at = match edit {
                            Edit::Trim { clip, edge, .. } => {
                                timeline.clip(clip).map(|(_, clip, start)| match edge {
                                    Edge::Start => start,
                                    Edge::End => start + clip.duration - 1,
                                })
                            }
                            _ => None,
                        };
                        self.preview = Some(Preview { timeline, look_at });
                        return self.show_playhead();
                    }
                }
                Action::Commit(edit) => return self.edit(&edit),
                Action::Bring(Some(edit)) if self.asset_drag.is_some() => {
                    return self.update(Message::Timeline(Action::Preview(edit)));
                }
                Action::Bring(_) => return self.update(Message::Timeline(Action::Cancel)),
                Action::Drop(edit) => {
                    self.preview = None;
                    if let (Some(drag), Some(edit)) = (self.asset_drag.take(), edit) {
                        return match &drag.what {
                            Carried::Media(asset) => self.place_asset(asset, &edit),
                            Carried::Shape(..) => self.shape_added(&edit),
                            Carried::Transition(..) => {
                                let task = self.edit(&edit);
                                self.place_again();
                                task
                            }
                        };
                    }
                    return self.show_playhead();
                }
                Action::Open(clip) => return self.step_inside(clip),
                Action::Ruler(frame) => return self.film_action(FilmAction::Ruler(frame)),
                Action::NameMarker(frame) => return self.film_action(FilmAction::NameMarker(frame)),
                Action::Range(range) => return self.film_action(FilmAction::Range(range)),
                Action::Band(index) => return self.film_action(FilmAction::BandPressed(index)),
                Action::Menu(clip) => {
                    self.menu_clip = clip;
                    self.film_tools.menu_at = None;
                    // The menu is about that clip: it is shown selected.
                    if let Some(clip) = clip.filter(|clip| !self.selected.contains(clip)) {
                        self.selected = vec![clip];
                    }
                }
                Action::Cancel => {
                    if self.preview.take().is_some() {
                        return self.show_playhead();
                    }
                }
            },
            Message::Stepped(frames) => {
                return self.move_playhead(self.playhead.saturating_add(frames));
            }
            Message::PlayToggled => {
                if self.sync_test.take().is_some() {
                    self.sound.stop();
                }
                let was_playing = self.playback.is_some();
                self.stop_playing();
                if !was_playing && self.history.timeline().duration() > 0 {
                    // From the end, playing starts over.
                    if self.playhead >= self.last_frame() {
                        self.playhead = 0;
                    }
                    self.preview = None;
                    self.sound_opened = self.sound.opened();
                    self.levels = level_meter::Levels::SILENT;
                    let clock = match self.sound.status() {
                        SoundStatus::Ready { .. } if !self.silent => {
                            let delay = self.output_delay().unwrap_or(0);
                            self.sound.set_delay(Duration::from_millis(delay));
                            // Tracks are shared, so the copy for the sound thread is cheap.
                            let timeline = self.heard_timeline();
                            let folder = self.project_folder.clone();
                            self.sound.play(timeline, self.playhead, folder);
                            Clock::Sound {
                                asked_at: Instant::now(),
                            }
                        }
                        _ => Clock::Wall {
                            started: Instant::now(),
                            from: self.playhead,
                        },
                    };
                    self.playback = Some(Playback {
                        clock,
                        cut: None,
                        warmed: false,
                        asked: self.playhead,
                        requests: VecDeque::new(),
                        ready: VecDeque::new(),
                        ticks: Ticks::default(),
                        shift: 0.0,
                    });
                    self.play_stats = Some(PlayStats::default());
                    return self.warm_up();
                }
                // Paused: the frame the playhead stopped on, exactly.
                return self.show_playhead();
            }
            Message::PlayTick => return self.play_tick(),
            Message::Undo => {
                if self.history.undo() {
                    return self.timeline_changed();
                }
            }
            Message::Redo => {
                if self.history.redo() {
                    return self.timeline_changed();
                }
            }
            Message::Split => {
                if let Some(edit) = self.split_edit() {
                    return self.edit(&edit);
                }
            }
            Message::Delete => {
                if let Some(edit) = self.delete_edit() {
                    return self.edit(&edit);
                }
            }
            Message::Copy => {
                let copied = copies::copy(self.history.timeline(), &self.selected);
                if !copied.is_empty() {
                    self.copied = copied;
                }
            }
            Message::Cut => {
                let copied = copies::copy(self.history.timeline(), &self.selected);
                if let Some(edit) = self.delete_edit().filter(|_| !copied.is_empty()) {
                    self.copied = copied;
                    let cut = Edit::Many {
                        label: "Cut",
                        edits: vec![edit],
                    };
                    let task = self.edit(&cut);
                    self.selected.clear();
                    return task;
                }
            }
            Message::TracksScrolled(down) => self.tracks_scrolled = motion::Glide::at(down),
            Message::TracksWheel(delta, most) => {
                let from = self.tracks_scrolled.end().min(most);
                let to = (from + timeline_panel::wheel_down(delta)).clamp(0.0, most);
                // A touchpad already moves smoothly, and is to be followed closely.
                match delta {
                    iced::mouse::ScrollDelta::Pixels { .. } => {
                        self.tracks_scrolled = motion::Glide::at(to);
                    }
                    iced::mouse::ScrollDelta::Lines { .. } => {
                        self.tracks_scrolled.go(to, Instant::now());
                    }
                }
            }
            Message::Paste => {
                let pasted = copies::paste(self.history.timeline(), &self.copied, self.playhead);
                if let Some((edit, made)) = pasted {
                    self.typing = None;
                    match self.history.apply(&edit) {
                        Ok(_) => {
                            self.notice = None;
                            self.selected = made;
                        }
                        Err(error) => {
                            self.notice = Some(error.to_string());
                            return self.timeline_changed();
                        }
                    }
                    let task = self.timeline_changed();
                    self.behind = self.history.left_behind();
                    return task;
                }
            }
            Message::AddTrack(under) => {
                let tracks = self.history.timeline().tracks().len();
                // Scrolled to where it goes: no further than there is to scroll.
                self.tracks_scrolled = motion::Glide::at(if under { f32::MAX } else { 0.0 });
                return self.edit(&Edit::AddTrack {
                    index: if under { 0 } else { tracks },
                    kind: TrackKind::Video,
                    name: format!("Video {}", tracks + 1),
                });
            }
            Message::ToggleMagnetic(track) => {
                let magnetic = self.history.timeline().track(track).map(|track| !track.magnetic);
                if let Some(magnetic) = magnetic {
                    return self.edit(&Edit::SetMagnetic { track, magnetic });
                }
            }
            Message::VocalsChosen(vocals) => {
                let edit = self.each_selected("Vocals", |clip, _| {
                    clip.media.title.is_none().then_some(Edit::SetVocals { clip: clip.id, vocals })
                });
                if let Some(edit) = edit {
                    return self.sound_edit(&edit);
                }
            }
            Message::ToggleMute(track) => {
                let muted = self.history.timeline().track(track).map(|track| !track.muted);
                if let Some(muted) = muted {
                    return self.sound_edit(&Edit::SetMuted { track, muted });
                }
            }
            Message::TrackVolumeChanged(track, volume) => {
                // Shown on the track while dragging; heard once let go.
                let mut timeline = self.history.timeline().clone();
                if timeline.apply(&Edit::SetTrackVolume { track, volume }).is_ok() {
                    self.track_volume_drag = Some((track, volume));
                    self.preview = Some(Preview { timeline, look_at: None });
                }
            }
            Message::TrackVolumeReleased => {
                self.preview = None;
                if let Some((track, volume)) = self.track_volume_drag.take() {
                    return self.sound_edit(&Edit::SetTrackVolume { track, volume });
                }
            }
            Message::BehindMoved => {
                if let Some(behind) = self.behind.take() {
                    let task = self.edit(&behind.edit);
                    if behind.short > 0 && self.notice.is_none() {
                        let what = if behind.short == 1 { "clip" } else { "clips" };
                        self.notice = Some(format!("{} {what} had no room to go all the way", behind.short));
                    }
                    return task;
                }
            }
            Message::BehindLeft => self.behind = None,
            Message::ClipsAttached(clips, on) => {
                let edits: Vec<Edit> = clips.into_iter().map(|clip| Edit::SetAttached { clip, on }).collect();
                return self.edit(&Edit::Many { label: if on { "Attach" } else { "Detach" }, edits });
            }
            Message::RemoveTrack(index) => return self.edit(&Edit::RemoveTrack { index }),
            Message::ToggleHidden(track) => {
                let hidden = self.history.timeline().track(track).map(|track| track.is_seen());
                if let Some(hidden) = hidden {
                    return self.edit(&Edit::SetHidden { track, hidden });
                }
            }
            Message::VolumeChanged(volume) => {
                // Shown on the clip while dragging; heard once let go.
                if self.selected_clip().is_some() {
                    let mut timeline = self.history.timeline().clone();
                    if self.volume_edit(volume).is_some_and(|edit| timeline.apply(&edit).is_ok()) {
                        self.volume_drag = Some(volume);
                        self.preview = Some(Preview {
                            timeline,
                            look_at: None,
                        });
                    }
                }
            }
            Message::VolumeReleased => {
                self.preview = None;
                if let Some(edit) = self.volume_drag.take().and_then(|volume| self.volume_edit(volume)) {
                    return self.sound_edit(&edit);
                }
            }
            Message::VolumeKeyToggled => {
                if let Some(edit) = self.volume_key_toggle() {
                    return self.sound_edit(&edit);
                }
            }
            Message::VolumeKeyStepped(forward) => {
                if let Some(frame) = self.next_volume_key(forward) {
                    return self.move_playhead(frame);
                }
            }
            Message::RateChosen(choice) => {
                let timeline = self.history.timeline();
                let edit = match choice {
                    panels::RateChoice::Rate(rate) => Edit::SetRate { rate, chosen: true },
                    panels::RateChoice::FirstClip(rate) => {
                        Edit::SetRate { rate: rate.unwrap_or(timeline.rate()), chosen: false }
                    }
                };
                return self.edit(&edit);
            }
            Message::CanvasChosen(size) => return self.edit(&Edit::SetCanvas { size }),
            Message::FillFrame => {
                let filled = self.clip_at_playhead().and_then(|(clip, _, offset)| {
                    let layer = self.layers.iter().find(|layer| layer.key.first() == Some(&clip.id))?;
                    let picture = if layer.key.len() == 1 { layer.shown.as_ref()?.size } else { self.frame_shape() };
                    let fitted = Transform::IDENTITY.corners(self.frame_shape(), picture).0;
                    let scale = (1.0 / fitted[0].min(fitted[3]).max(0.01)).min(gizmo::MOST_SCALE);
                    let now = clip.transform_at(offset);
                    Some(Transform { x: 0.0, y: 0.0, scale_x: scale, scale_y: scale, ..now })
                });
                if let Some(edit) = filled.and_then(|transform| self.transform_edit(transform)) {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::PictureDragged(transform) => {
                // A shape made larger is a larger shape, not a stretched one: its corners stay
                // as round.
                let Some(edit) = self.resized_shape(transform) else {
                    return self.update(Message::TransformChanged(transform));
                };
                let mut timeline = self.history.timeline().clone();
                if timeline.apply(&edit).is_ok() {
                    self.transform_drag = Some((transform, edit));
                    self.preview = Some(Preview { timeline, look_at: None });
                    return self.title_again();
                }
            }
            Message::TransformChanged(transform) => {
                // Shown in the viewer while dragging; made an edit once let go.
                if let Some(edit) = self.transform_edit(transform) {
                    let mut timeline = self.history.timeline().clone();
                    if timeline.apply(&edit).is_ok() {
                        self.transform_drag = Some((transform, edit));
                        self.preview = Some(Preview {
                            timeline,
                            look_at: None,
                        });
                        self.place_again();
                    }
                }
            }
            Message::TransformReleased => {
                self.preview = None;
                if let Some((_, edit)) = self.transform_drag.take() {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::TransformCancelled => {
                self.preview = None;
                self.transform_drag = None;
                self.place_again();
                return self.show_frame(self.playhead);
            }
            Message::ScaleLinkToggled => self.scale_linked = !self.scale_linked,
            Message::LevelsCleared => self.levels = level_meter::Levels::SILENT,
            Message::CornerLinkToggled => self.corners_linked = !self.corners_linked,
            Message::StyleChanged(style) => {
                // Shown in the viewer while dragging; made an edit once let go.
                if let Some(edit) = self.style_edit(style) {
                    let mut timeline = self.history.timeline().clone();
                    if timeline.apply(&edit).is_ok() {
                        self.style_drag = Some((style, edit));
                        self.preview = Some(Preview {
                            timeline,
                            look_at: None,
                        });
                        self.place_again();
                    }
                }
            }
            Message::StyleReleased => {
                self.preview = None;
                if let Some((_, edit)) = self.style_drag.take() {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::StyleSet(style) => {
                if let Some(edit) = self.style_edit(style) {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::StyleKeyToggled(property) => {
                if let Some(edit) = self.style_key_toggle(property) {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::StyleKeyStepped(property, forward) => {
                if let Some(frame) = self.next_style_key(property, forward) {
                    return self.move_playhead(frame);
                }
            }
            Message::AnimatorShown(slot) => self.animator_shown = slot,
            Message::AnimationChanged(animation) => {
                // Shown in the viewer while dragging; made an edit once let go.
                if let Some(edit) = self.animation_edit(animation) {
                    let mut timeline = self.history.timeline().clone();
                    if timeline.apply(&edit).is_ok() {
                        self.animation_drag = Some((animation, edit));
                        self.preview = Some(Preview {
                            timeline,
                            look_at: None,
                        });
                        return self.show_playhead();
                    }
                }
            }
            Message::AnimationReleased => {
                self.preview = None;
                if let Some((_, edit)) = self.animation_drag.take() {
                    let task = self.edit(&edit);
                    return Task::batch([task, self.show_playhead()]);
                }
            }
            Message::AnimationSet(animation) => {
                if let Some(edit) = self.animation_edit(animation) {
                    let task = self.edit(&edit);
                    return Task::batch([task, self.show_playhead()]);
                }
            }
            Message::AnimationKeyToggled(property) => {
                if let Some(edit) = self.animation_key_toggle(property) {
                    let task = self.edit(&edit);
                    return Task::batch([task, self.show_playhead()]);
                }
            }
            Message::AnimationKeyStepped(property, forward) => {
                if let Some(frame) = self.next_animation_key(property, forward) {
                    return self.move_playhead(frame);
                }
            }
            Message::LightChanged(angle) => {
                let mut timeline = self.history.timeline().clone();
                if timeline.apply(&Edit::SetLight { angle }).is_ok() {
                    self.light_drag = Some(angle);
                    self.preview = Some(Preview {
                        timeline,
                        look_at: None,
                    });
                    self.place_again();
                }
            }
            Message::LightReleased => {
                self.preview = None;
                if let Some(angle) = self.light_drag.take() {
                    let task = self.edit(&Edit::SetLight { angle });
                    self.place_again();
                    return task;
                }
            }
            Message::TransitionEdge(edge) => self.transition_edge = edge,
            Message::TransitionChosen(recipe) => {
                let edge = self.transition_edge;
                let timeline = self.history.timeline();
                let usual = (TRANSITION_SECONDS * timeline.rate().as_f64()).round() as i64;
                // Only pictures and crossfades have a way in.
                let pictured = |id: ClipId| {
                    let track = timeline.clip(id).and_then(|(track, ..)| timeline.track(track));
                    track.is_some_and(|track| track.kind == TrackKind::Video)
                };
                let only = self.selected.len() == 1;
                let edit = self.each_selected("Transition", |clip, _| {
                    let way = way_at(clip, edge);
                    let can = way.is_some() || pictured(clip.id) || (only && edge == Edge::Start);
                    can.then(|| Edit::SetTransition {
                        clip: clip.id,
                        edge,
                        transition: Some(Transition {
                            recipe,
                            duration: way.map_or(usual, |way| way.duration).clamp(1, clip.duration.max(1)),
                            overlap: way.is_some_and(|way| way.overlap),
                        }),
                    })
                });
                let Some(edit) = edit else {
                    let what = match edge {
                        Edge::Start => "Select the clip a transition brings in, then pick it again",
                        Edge::End => "Select the clip a transition takes out, then pick it again",
                    };
                    self.notice = Some(what.to_string());
                    return Task::none();
                };
                let task = self.edit(&edit);
                self.place_again();
                return task;
            }
            Message::TransitionRecipeChanged(edge, recipe) => {
                // Shown in the viewer while dragging; made an edit once let go.
                if let Some(edit) = self.recipe_edit(edge, recipe) {
                    let mut timeline = self.history.timeline().clone();
                    if timeline.apply(&edit).is_ok() {
                        self.recipe_drag = Some((edge, recipe));
                        self.preview = Some(Preview {
                            timeline,
                            look_at: None,
                        });
                        self.place_again();
                    }
                }
            }
            Message::TransitionRecipeReleased => {
                self.preview = None;
                if let Some(edit) = self.recipe_drag.take().and_then(|(edge, recipe)| self.recipe_edit(edge, recipe)) {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
                self.place_again();
            }
            Message::TransitionRecipeSet(edge, recipe) => {
                if let Some(edit) = self.recipe_edit(edge, recipe) {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::PresetNameChanged(edge, name) => self.preset_name = (edge, name),
            Message::PresetSaved => {
                let edge = self.preset_name.0;
                let name = self.preset_name.1.trim().to_string();
                let recipe = self
                    .clip_at_playhead()
                    .and_then(|(clip, ..)| way_at(clip, edge))
                    .map(|way| way.recipe);
                if let (false, Some(recipe)) = (name.is_empty(), recipe) {
                    // A name kept again is the newer one.
                    let presets = &mut self.settings.transition_presets;
                    presets.retain(|(kept, _)| *kept != name);
                    presets.push((name, recipe));
                    self.settings.save_transition_presets();
                    self.preset_name.1.clear();
                }
            }
            Message::PresetDeleted(place) => {
                if place < self.settings.transition_presets.len() {
                    self.settings.transition_presets.remove(place);
                    self.settings.save_transition_presets();
                }
            }
            Message::TransitionLengthChanged(edge, seconds) => {
                let rate = self.history.timeline().rate().as_f64();
                self.transition_drag = Some((edge, (f64::from(seconds) * rate).round().max(1.0) as i64));
            }
            Message::TransitionLengthReleased => {
                let Some((edge, length)) = self.transition_drag.take() else {
                    return Task::none();
                };
                let edit = self.each_selected("Transition", |clip, _| {
                    let way = way_at(clip, edge)?;
                    let transition = Some(Transition { duration: length.clamp(1, clip.duration), ..way });
                    Some(Edit::SetTransition { clip: clip.id, edge, transition })
                });
                if let Some(edit) = edit {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::TextAdded => return self.add_text(),
            Message::ShapeAdded(plate) => {
                let timeline = self.history.timeline();
                let length = (SHAPE_SECONDS * timeline.rate().as_f64()).round() as i64;
                // One that hides what is under it has to be over all of it.
                let edit = if plate.hides.is_some() {
                    timeline.add_shape_on_top(Title::shape(plate), self.playhead, length)
                } else {
                    timeline.add_shape(Title::shape(plate), self.playhead, length)
                };
                return self.shape_added(&edit);
            }
            Message::PlateFilled(plate) => {
                if let Some(edit) = self.plate_edit(plate.within()) {
                    return self.edit(&edit);
                }
            }
            Message::PlateChanged(plate) => {
                if let Some(edit) = self.plate_edit(plate.within()) {
                    let mut timeline = self.history.timeline().clone();
                    if timeline.apply(&edit).is_ok() {
                        self.title_drag = Some(edit);
                        self.preview = Some(Preview { timeline, look_at: None });
                        return self.title_again();
                    }
                }
            }
            Message::ColorTyped(clip, ink, typed) => {
                let digits = typed.trim().trim_start_matches('#').len();
                let color = theme::from_hex(&typed).filter(|_| digits == 6);
                self.color_typed = color.is_none().then_some((clip, ink, typed));
                if let Some(color) = color {
                    let [red, green, blue, _] = color.into_rgba8();
                    return self.color_set(ink, [red, green, blue]);
                }
            }
            Message::GradeChanged(grade) => {
                // Shown in the viewer while dragging; made an edit once let go.
                if let Some(edit) = self.grade_edit(grade) {
                    let mut timeline = self.history.timeline().clone();
                    if timeline.apply(&edit).is_ok() {
                        self.grade_drag = Some((grade, edit));
                        self.preview = Some(Preview {
                            timeline,
                            look_at: None,
                        });
                        self.place_again();
                    }
                }
            }
            Message::GradeReleased => {
                self.preview = None;
                if let Some((_, edit)) = self.grade_drag.take() {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
                self.place_again();
            }
            Message::GradeSet(grade) => {
                self.preview = None;
                self.grade_drag = None;
                if let Some(edit) = self.grade_edit(grade) {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::GradeKeyToggled(property) => {
                if let Some(edit) = self.grade_key_toggle(property) {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::GradeKeyStepped(property, forward) => {
                if let Some(frame) = self.next_grade_key(property, forward) {
                    return self.move_playhead(frame);
                }
            }
            Message::GradeSectionToggled(section) => {
                match self.grade_open.iter().position(|open| *open == section) {
                    Some(place) => {
                        self.grade_open.remove(place);
                    }
                    None => self.grade_open.push(section),
                }
            }
            Message::CurveChannelChosen(channel) => self.curve_channel = channel.min(3),
            Message::BandChosen(band) => self.band_shown = band.min(7),
            Message::GradeChosen(grade) => {
                let timeline = self.history.timeline();
                // Every selected clip with a picture of its own; words keep their colour.
                let edits: Vec<Edit> = self
                    .selected
                    .iter()
                    .filter(|id| {
                        timeline
                            .clip(**id)
                            .is_some_and(|(_, clip, _)| clip.media.title.is_none())
                    })
                    .map(|&clip| Edit::SetGrade { clip, grade })
                    .collect();
                if edits.is_empty() {
                    self.notice = Some("Select a clip first, then pick its look".to_string());
                    return Task::none();
                }
                let task = self.edit(&Edit::Many {
                    label: "Colour",
                    edits,
                });
                self.place_again();
                return task;
            }
            Message::SpeedChanged(power) => {
                let speed = 10f64.powf(f64::from(power));
                self.speed_drag = Some(round_speed(speed));
            }
            Message::SpeedReleased => {
                if let Some(speed) = self.speed_drag.take() {
                    return self.update(Message::SpeedChosen(speed));
                }
            }
            Message::SpeedChosen(speed) => {
                let speed = speed.clamp(*SPEEDS.start(), *SPEEDS.end());
                // Words go at a speed only along with other words.
                let words = self.clip_at_playhead().is_some_and(|(clip, ..)| clip.media.title.is_some());
                let edit = self.each_that_can("Speed", |clip, _| {
                    (words || clip.media.title.is_none()).then_some(Edit::SetSpeed { clip: clip.id, speed })
                });
                if let Some(edit) = edit {
                    let task = self.edit(&edit);
                    return Task::batch([task, self.show_playhead()]);
                }
            }
            Message::Subtitles(action) => return self.subtitle_action(action),
            Message::Ignored => {}
            Message::Sound(action) => return self.sound_action(action),
            Message::Film(action) => return self.film_action(action),
            Message::TitleEdited(action) => {
                let Some((_, content)) = &mut self.title_editor else {
                    return Task::none();
                };
                let typed = action.is_edit();
                content.perform(action);
                if typed {
                    let words = plain_lines(&content.text());
                    return self.handle(Message::TitleTextChanged(words));
                }
            }
            Message::TitleTextChanged(text) => {
                let typing = self.sole_clip();
                if typing.is_none() {
                    return Task::none();
                }
                if let Some(edit) = self.title_edit(|title| *title = title.with_text(text.clone())) {
                    let carries_on = typing.is_some() && self.typing == typing;
                    let applied = if carries_on {
                        self.history.apply_onto_last(&edit)
                    } else {
                        self.history.apply(&edit)
                    };
                    if let Err(error) = applied {
                        self.notice = Some(error.to_string());
                    }
                    let task = self.timeline_changed();
                    self.typing = typing;
                    return task;
                }
            }
            Message::TitleFontChosen(font) => {
                if let Some(edit) = self.title_edit(|title| title.font = font.clone()) {
                    return self.edit(&edit);
                }
            }
            Message::HighlightSet(on) => {
                let edit = self.title_edit(|title| {
                    if title.plate.is_none() {
                        let highlight = title.highlight.take().unwrap_or_default();
                        title.highlight = Some(Highlight { on, ..highlight });
                    }
                });
                if let Some(edit) = edit {
                    return self.edit(&edit);
                }
            }
            Message::FontsListed(names) => self.installed_fonts = combo_box::State::new(names),
            Message::FontNameCopied(name) => {
                self.notice = Some(format!("Copied \"{name}\""));
                return iced::clipboard::write(name);
            }
            Message::FontSearched(name) => web_search::search(format!("\"{name}\" font")),
            Message::ColorChosen(ink, color) => {
                self.color_typed = None;
                return self.color_set(ink, color);
            }
            Message::ColorChanged(ink, hsv) => {
                self.wheel_color = hsv;
                self.color_typed = None;
                let color = color_wheel::from_hsv(hsv);
                if !matches!(ink, Ink::Fill | Ink::Spoken) {
                    return match self.style_inked(ink, color) {
                        Some(style) => self.update(Message::StyleChanged(style)),
                        None => Task::none(),
                    };
                }
                if let Some(edit) = self.title_edit(|title| title_inked(title, ink, color, title.color[3])) {
                    let mut timeline = self.history.timeline().clone();
                    if timeline.apply(&edit).is_ok() {
                        self.title_drag = Some(edit);
                        self.preview = Some(Preview { timeline, look_at: None });
                        return self.title_again();
                    }
                }
            }
            Message::ColorReleased(Ink::Fill | Ink::Spoken) => return self.update(Message::TitleSizeReleased),
            Message::ColorReleased(_) => return self.update(Message::StyleReleased),
            // One at a time: opening it for a colour closes it for another.
            Message::ColorWheelToggled(ink) => {
                self.wheel_open = (self.wheel_open != Some(ink)).then_some(ink);
            }
            Message::ColorPicking(ink) => self.color_picking = ink,
            Message::ColorPicked => {
                let Some(ink) = self.color_picking.take() else {
                    return Task::none();
                };
                match color_wheel::under_pointer() {
                    Some(color) => return self.update(Message::ColorChosen(ink, color)),
                    None => self.notice = Some("the colour there could not be read".to_string()),
                }
            }
            Message::TitleSizeChanged(size) => {
                if let Some(edit) = self.title_edit(|title| title.size = size) {
                    let mut timeline = self.history.timeline().clone();
                    if timeline.apply(&edit).is_ok() {
                        self.title_drag = Some(edit);
                        self.preview = Some(Preview {
                            timeline,
                            look_at: None,
                        });
                        return self.show_frame(self.playhead);
                    }
                }
            }
            Message::TitleWrapSet(on) => {
                let edit = self.title_edit(|title| title.wrap = on.then_some(Title::DEFAULT_WRAP));
                if let Some(edit) = edit {
                    return self.edit(&edit);
                }
            }
            Message::TitleWrapChanged(wrap) => {
                if let Some(edit) = self.title_edit(|title| title.wrap = Some(wrap)) {
                    let mut timeline = self.history.timeline().clone();
                    if timeline.apply(&edit).is_ok() {
                        self.title_drag = Some(edit);
                        self.preview = Some(Preview {
                            timeline,
                            look_at: None,
                        });
                        return self.show_frame(self.playhead);
                    }
                }
            }
            Message::TitleSizeReleased => {
                self.preview = None;
                if let Some(edit) = self.title_drag.take() {
                    return self.edit(&edit);
                }
            }
            Message::TransitionRemoved(edge) => {
                let edit = self.each_selected("Transition", |clip, _| {
                    way_at(clip, edge)?;
                    Some(Edit::SetTransition { clip: clip.id, edge, transition: None })
                });
                if let Some(edit) = edit {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::TransformReset => {
                let reset = self.each_selected("Reset transform", |clip, _| {
                    Some(placement_edit(clip.id, "Reset transform", Transform::IDENTITY, Keyframes::default()))
                });
                if let Some(reset) = reset {
                    let task = self.edit(&reset);
                    self.place_again();
                    return task;
                }
            }
            Message::KeyToggled(property) => {
                // Scale keyed together while its width and height are.
                let scale = [Property::ScaleX, Property::ScaleY];
                let properties = if self.scale_linked && scale.contains(&property) {
                    &scale[..]
                } else {
                    &[property][..]
                };
                if let Some(edit) = self.key_toggle(property, properties) {
                    let task = self.edit(&edit);
                    self.place_again();
                    return task;
                }
            }
            Message::KeyStepped(property, forward) => {
                if let Some(frame) = self.next_key(property, forward) {
                    return self.move_playhead(frame);
                }
            }
            Message::CompoundOpened => match self.compound_problem() {
                Some(problem) => self.notice = Some(problem),
                None => {
                    self.export_dialog = false;
                    self.compound_dialog = true;
                }
            },
            Message::CompoundClosed => self.compound_dialog = false,
            Message::CompoundKept(keep) => {
                self.compound_dialog = false;
                self.selecting = false;
                self.compounding = self.selected.clone();
                let name = self.compound_name();
                match keep {
                    Keep::Inside => {
                        let clips = std::mem::take(&mut self.compounding);
                        return match self.history.timeline().compound(&clips, name) {
                            Ok(inner) => {
                                let media = Arc::new(TimelineMedia::inside(inner));
                                self.compound_edit(&Edit::Compound { clips, media })
                            }
                            Err(error) => {
                                self.notice = Some(error.to_string());
                                Task::none()
                            }
                        };
                    }
                    Keep::Linked => {
                        if let Some(path) = self.compound_file.clone() {
                            return self.save_compound(path);
                        }
                        let folder = self.own_file().and_then(Path::parent).map(Path::to_path_buf);
                        return ask(
                            self.main_window,
                            move |dialog| pick_compound_path(dialog, name, folder),
                            Message::CompoundPathChosen,
                        );
                    }
                }
            }
            Message::CompoundPathChosen(Some(path)) => return self.save_compound(path),
            Message::CompoundPathChosen(None) => self.compounding.clear(),
            Message::CompoundSaved(step, result) => match result {
                Ok((clips, nested, path)) if step == self.nest_step => {
                    let media = Arc::new(TimelineMedia::from_project(&path, nested));
                    let task = self.compound_edit(&Edit::Compound { clips, media });
                    if self.notice.is_none() {
                        self.notice = Some(format!("Saved {}", file_name(&path)));
                    }
                    return task;
                }
                // Made for a project no longer shown.
                Ok(_) => {}
                Err(error) => self.notice = Some(error),
            },
            Message::StepInside(clip) => return self.step_inside(clip),
            Message::StepOut(level) => return self.step_out(level),
            Message::SteppedOut(step, result) => match result {
                Ok((projects, saved)) => {
                    if !saved.is_empty() {
                        self.notice = Some(format!("Saved {}", saved.join(", ")));
                    }
                    if step == self.nest_step {
                        let folder = self.project_folder.clone().unwrap_or_default();
                        self.history.adopt_projects(&projects, &folder);
                        self.unchanged.adopt_projects(&projects, &folder);
                        return self.timeline_changed();
                    }
                }
                Err(error) => self.notice = Some(error),
            },
            Message::Imported(path, asset) => return self.imported(&path, asset),
            Message::FilesOver(over) => self.files_over = over,
            Message::ModifiersHeld(modifiers) => self.modifiers = modifiers,
            Message::Folder(action) => return self.folder_action(action),
            Message::AssetGrabbed(asset) => {
                self.name_folder();
                self.folder_over = None;
                self.asset_drag = Some(AssetDrag {
                    what: Carried::Media(asset),
                    window: self.main_window,
                    from: None,
                    at: iced::Point::ORIGIN,
                    at_viewer: iced::Point::ORIGIN,
                    over_frame: None,
                    moving: false,
                    dropped: false,
                });
            }
            Message::TransitionGrabbed(recipe, name) => {
                self.folder_over = None;
                self.asset_drag = Some(AssetDrag {
                    what: Carried::Transition(recipe, name),
                    window: self.main_window,
                    from: None,
                    at: iced::Point::ORIGIN,
                    at_viewer: iced::Point::ORIGIN,
                    over_frame: None,
                    moving: false,
                    dropped: false,
                });
            }
            Message::ShapeGrabbed(plate, name) => {
                self.folder_over = None;
                self.asset_drag = Some(AssetDrag {
                    what: Carried::Shape(plate, name),
                    window: self.main_window,
                    from: None,
                    at: iced::Point::ORIGIN,
                    at_viewer: iced::Point::ORIGIN,
                    over_frame: None,
                    moving: false,
                    dropped: false,
                });
            }
            Message::ShapeOver(over) => {
                if let Some(drag) = &mut self.asset_drag {
                    drag.over_frame = over;
                }
            }
            Message::AssetDragged(window, at) => {
                // Wherever the press was, the moves that follow come from that window.
                if let Some(drag) = self.asset_drag.as_mut().filter(|drag| drag.from.is_none()) {
                    drag.window = window;
                }
                self.drag_asset(window, at);
            }
            Message::AssetReleased => match &mut self.asset_drag {
                Some(AssetDrag { what: Carried::Shape(plate, _), over_frame: Some(at), .. }) => {
                    let (plate, at) = (*plate, *at);
                    self.asset_drag = None;
                    return self.drop_shape(plate, at);
                }
                Some(drag) if drag.moving => {
                    drag.dropped = true;
                    self.asset_clicked = None;
                    if let Some(folder) = self.folder_over.take() {
                        self.drop_in_folder(folder);
                    }
                }
                _ => self.asset_drag = None,
            },
            Message::AssetClicked(asset, _) if self.modifiers.command() || self.modifiers.shift() => {
                self.pick_media(asset);
            }
            Message::AssetClicked(asset, clips) => {
                self.media_picked = vec![asset.clone()];
                let again = self.asset_clicked.take().is_some_and(|(last, at)| {
                    last.is_same(&asset.media) && at.elapsed() <= ASSET_DOUBLE_CLICK
                });
                if again {
                    return self.append_asset(&asset);
                }
                self.asset_clicked = Some((asset, Instant::now()));
                self.selected = clips;
            }
            Message::MediaZoomed(zoom) => self.settings.media_look.zoom = zoom,
            Message::MediaZoomSettled => self.settings.save_media_look(),
            Message::MediaLookChosen(look) => {
                self.settings.media_look = look;
                self.settings.save_media_look();
            }
            Message::FactsRead(facts) => self.facts_read(facts),
            Message::MediaPictured(path, picture) => self.media_pictured(path, picture),
            Message::AssetRemoved(index) => {
                self.typing = None;
                if let Err(error) = self.history.apply(&Edit::RemoveAsset { index }) {
                    self.notice = Some(error.to_string());
                }
            }
            Message::WaveformRead(target, waveform) => {
                self.reading_waveform = false;
                if let Some(waveform) = waveform {
                    // Shown once `read_waveforms` has gone over the timeline again.
                    self.waveform_files.insert(target, waveform);
                }
                return self.next_waveform();
            }
            Message::Key(keyboard::Event::KeyPressed {
                key: pressed,
                modifiers,
                ..
            }) => {
                // With Shift held a letter arrives as its capital.
                let letter = |letter: &str| {
                    matches!(pressed.as_ref(), keyboard::Key::Character(character)
                        if modifiers.command() && character.eq_ignore_ascii_case(letter))
                };
                let plain = |letter: &str| {
                    matches!(pressed.as_ref(), keyboard::Key::Character(character)
                        if modifiers.is_empty() && character.eq_ignore_ascii_case(letter))
                };
                let named = match pressed.as_ref() {
                    keyboard::Key::Named(named) => Some(named),
                    _ => None,
                };
                let meant = match named {
                    Some(key::Named::ArrowLeft) => Some(Message::Stepped(-1)),
                    Some(key::Named::ArrowRight) => Some(Message::Stepped(1)),
                    Some(key::Named::Home) => Some(Message::Timeline(Action::Scrub(0))),
                    Some(key::Named::End) => {
                        Some(Message::Timeline(Action::Scrub(self.last_frame())))
                    }
                    Some(key::Named::Delete | key::Named::Backspace) => Some(Message::Delete),
                    Some(key::Named::Space) => Some(Message::PlayToggled),
                    Some(key::Named::F11) => self
                        .away
                        .iter()
                        .find(|away| away.part == Part::Viewer)
                        .map(|away| Message::FullScreenToggled(away.window))
                        .or(Some(Message::ViewerFullScreen)),
                    Some(key::Named::Escape) if self.away.iter().any(|away| away.full_screen) => {
                        self.away
                            .iter()
                            .find(|away| away.full_screen)
                            .map(|away| Message::FullScreenToggled(away.window))
                    }
                    Some(key::Named::Escape) if self.folder_naming.take().is_some() => None,
                    Some(key::Named::Escape) if self.typing_given_up() => None,
                    Some(key::Named::Escape) if self.asset_drag.is_some() => {
                        self.asset_drag = None;
                        Some(Message::Timeline(Action::Cancel))
                    }
                    Some(key::Named::Escape) if self.leaving.is_some() && !self.leave_saving => {
                        Some(Message::LeaveCancel)
                    }
                    Some(key::Named::Escape) if self.more.is_some() => Some(Message::MoreClosed),
                    Some(key::Named::Escape) if self.drawer.is_some() => {
                        Some(Message::DrawerClosed)
                    }
                    Some(key::Named::Escape) if self.film_tools.asking.is_some() => Some(FilmAction::Closed.into()),
                    Some(key::Named::Escape) if self.export_dialog => Some(Message::ExportClosed),
                    Some(key::Named::Escape) if self.about.is_some() => Some(Message::AboutClosed),
                    Some(key::Named::Escape) if self.appearance.is_some() => {
                        Some(Message::AppearanceClosed)
                    }
                    Some(key::Named::Escape) if self.sound_outputs.is_some() => {
                        Some(Message::SoundOutputClosed)
                    }
                    Some(key::Named::Escape) if self.compound_dialog => {
                        Some(Message::CompoundClosed)
                    }
                    Some(key::Named::Escape) if self.color_picking.is_some() => Some(Message::ColorPicking(None)),
                    Some(key::Named::Escape) if self.film_marks_cleared() => None,
                    Some(key::Named::Escape) if self.selecting => Some(Message::SelectToggled),
                    // Back out of a nested project, one level at a time.
                    Some(key::Named::Escape) if !self.parents.is_empty() => {
                        Some(Message::StepOut(self.parents.len() - 1))
                    }
                    _ if plain("m") => Some(FilmAction::MarkerKey.into()),
                    _ if plain("i") => Some(FilmAction::RangeKey(Edge::Start).into()),
                    _ if plain("o") => Some(FilmAction::RangeKey(Edge::End).into()),
                    _ if letter("z") && !modifiers.shift() => Some(Message::Undo),
                    _ if letter("z") || letter("y") => Some(Message::Redo),
                    _ if letter("0") => Some(Message::ViewReset),
                    _ if letter("b") => Some(Message::Split),
                    _ if letter("c") => Some(Message::Copy),
                    _ if letter("x") => Some(Message::Cut),
                    _ if letter("v") => Some(Message::Paste),
                    _ if letter("s") && modifiers.shift() => Some(Message::SaveNextRequested),
                    _ if letter("s") => Some(Message::SaveRequested),
                    _ if letter("o") => Some(Message::OpenRequested),
                    _ if letter("n") => Some(Message::NewRequested),
                    _ if letter("[") => Some(Message::SideKey(Side::Media)),
                    _ if letter("]") => Some(Message::SideKey(Side::Details)),
                    _ => None,
                };
                if let Some(message) = meant {
                    return self.update(message);
                }
            }
            Message::Key(_) => {}
            Message::WindowMovedTo(window, at) => {
                self.window_at.insert(window, at);
                if self.moving_away.is_some_and(|moving| moving.window == window) {
                    self.drop_target = self.drop_target_at(window, at);
                }
                return self.update(Message::WindowMoved(window));
            }
            Message::WindowResizedTo(window, size) => {
                self.window_size.insert(window, size);
                let moved = self.update(Message::WindowMoved(window));
                let maximized = window::is_maximized(window)
                    .map(move |maximized| Message::MaximizedIs(window, maximized));
                return Task::batch([moved, maximized]);
            }
            Message::MaximizedIs(window, maximized) => {
                if maximized {
                    self.maximized.insert(window);
                } else {
                    self.maximized.remove(&window);
                }
            }
            Message::WindowMoved(window) => {
                // Over the whole screen it is where it was before; that is what is kept.
                let moving = self
                    .away
                    .iter()
                    .any(|away| away.window == window && !away.full_screen);
                if moving {
                    return placement::read(window)
                        .map(move |placement| Message::PlacementRead(window, placement));
                }
            }
            Message::PlacementRead(window, Some(placement)) => {
                if let Some(away) = self.away.iter_mut().find(|away| away.window == window)
                    && away.placement != Some(placement)
                {
                    away.placement = Some(placement);
                    self.layout_moved = true;
                }
            }
            Message::PlacementRead(_, None) => {}
            Message::OpenAgain => {
                let waiting = self.sources.iter().any(|source| source.failed.is_some());
                if waiting && self.playback.is_none() {
                    return self.show_playhead();
                }
            }
            Message::Steady(action) => return self.steady_action(action),
            Message::MemoryTick => {
                // Dropped with no timeline on screen to take it.
                if self.asset_drag.as_ref().is_some_and(|drag| drag.dropped) {
                    self.asset_drag = None;
                }
                self.memory_mb =
                    memory_stats::memory_stats().map(|usage| usage.physical_mem / BYTES_PER_MB);
                self.smoothness = frame_meter::smoothness();
                if std::mem::take(&mut self.layout_moved) {
                    self.keep_layout();
                }
                let ready = self.history.timeline().duration() > 0
                    && self.adding.is_empty()
                    && !self.importing;
                if self.play_on_open && ready && self.playback.is_none() {
                    self.play_on_open = false;
                    return self.update(Message::PlayToggled);
                }
            }
        }
        Task::none()
    }

    fn media_event(&mut self, generation: u64, event: Media) -> Task<Message> {
        let Some(source) = self
            .sources
            .iter_mut()
            .find(|source| source.generation == generation)
        else {
            // The source was closed since.
            return Task::none();
        };
        match event {
            Media::Opened(info) => {
                source.info = Some(info.clone());
                // It would not open before, and that was said.
                if self.notice.as_ref().is_some_and(|told| told.starts_with(&format!("{}: open clip", source.name))) {
                    self.notice = None;
                }
                let target = source.target.clone();
                if info.has_alpha {
                    self.see_through_files.insert(target.clone());
                }
                self.picture_sizes.insert(target, (info.width, info.height));
            }
            Media::Picture { picture, surface } => {
                // While playing, pictures are told apart by the request they answer, as the
                // clip before a cut and the one after it are both at work around it.
                let at_work = self
                    .layers
                    .iter()
                    .any(|layer| layer.generation == Some(generation));
                if !at_work && self.playback.is_none() {
                    return Task::none();
                }
                self.arrivals += 1;
                let order = self.arrivals;
                match surface {
                    // The shader uploads the planes in the frame that first draws them.
                    Surface::Yuv(planes) => {
                        self.show(generation, order, picture, Displayed::Yuv(planes));
                    }
                    // iced uploads images in the background; swapping to a picture before its
                    // upload finishes would flash the empty viewer.
                    Surface::Image(handle) => {
                        return allocate(handle).map(move |allocation| Message::Uploaded {
                            generation,
                            order,
                            picture,
                            allocation: allocation.ok(),
                        });
                    }
                }
            }
            Media::Failed(error) => {
                self.notice = Some(format!("{}: {error}", source.name));
                if source.info.is_none() && error.contains(cannotcut_media::IN_USE) {
                    source.failed = Some(Instant::now());
                    // Whatever held on to the file may have let go by then.
                    let wait = || std::thread::sleep(OPEN_AGAIN + Duration::from_millis(100));
                    return sound_tab::off_thread(wait, |()| Message::OpenAgain);
                }
            }
        }
        Task::none()
    }

    fn show(&mut self, generation: u64, order: u64, info: PictureInfo, picture: Displayed) {
        if let Some(playback) = &mut self.playback {
            // While playing, a picture waits for the clock to reach its frame. Keyframes on
            // the way to a frame, and pictures nobody asked for while playing, are left out.
            let asked = playback
                .requests
                .iter()
                .find(|(source, request, ..)| (*source, *request) == (generation, info.request));
            if let Some((_, _, frame, key)) = asked.filter(|_| info.exact) {
                let (frame, key) = (*frame, key.clone());
                let shown = Shown {
                    picture,
                    order,
                    exact: true,
                    hardware: info.hardware,
                    size: info.size,
                    content: [1.0, 1.0],
                    block: None,
                };
                let place = playback.ready.partition_point(|(at, ..)| *at <= frame);
                playback.ready.insert(place, (frame, key, generation, shown));
                if let Some(pending) = self.pending.take_if(|pending| {
                    pending.generation == generation && pending.request == info.request
                }) {
                    self.latency.first_picture = Some(pending.at.elapsed());
                    self.latency.exact = self.latency.first_picture;
                }
            }
            return;
        }
        // The playhead may have left the clip while the picture was on its way, and uploads
        // finish independently, so an older picture can complete after a newer one.
        let Some(place) = self
            .layers
            .iter()
            .position(|layer| layer.generation == Some(generation))
        else {
            return;
        };
        if self.layers[place]
            .shown
            .as_ref()
            .is_some_and(|shown| shown.order > order)
        {
            return;
        }
        // Pictures for requests that were since replaced are still the freshest image we have, so
        // they are shown too; only the newest request is timed.
        if let Some(pending) = self.pending.as_mut().filter(|pending| {
            pending.generation == generation && pending.request == info.request
        }) {
            let elapsed = pending.at.elapsed();
            if !pending.seen {
                pending.seen = true;
                self.latency.first_picture = Some(elapsed);
                self.latency.exact = None;
            }
            if info.exact {
                self.latency.exact = Some(elapsed);
                self.pending = None;
            }
        }
        self.layers[place].shown = Some(Shown {
            picture,
            order,
            exact: info.exact,
            hardware: info.hardware,
            size: info.size,
            content: [1.0, 1.0],
            block: None,
        });
    }

    /// The layers on screen placed as the timeline now has them, as while a transform is being
    /// dragged: their pictures stay, so nothing is decoded again.
    fn place_again(&mut self) {
        let timeline = match &self.preview {
            Some(preview) => &preview.timeline,
            None => self.history.timeline(),
        };
        let at = self
            .preview
            .as_ref()
            .and_then(|preview| preview.look_at)
            .unwrap_or(self.playhead);
        let placed: Vec<(Vec<ClipId>, Framing, Reveal)> = timeline
            .shots_at(at)
            .iter()
            .map(|shot| (shot.key.clone(), shot.framing.clone(), shot.reveal))
            .collect();
        for layer in &mut self.layers {
            if let Some((_, framing, reveal)) = placed.iter().find(|(key, ..)| *key == layer.key) {
                layer.framing = framing.clone();
                layer.reveal = *reveal;
            }
        }
    }

    /// Shows the selected words or shape as they are in the preview, the other pictures left alone: asking
    /// for them again at every step of a drag would make it stutter.
    fn title_again(&mut self) -> Task<Message> {
        let shots = match &self.preview {
            Some(preview) => preview.timeline.shots_at(self.playhead),
            None => Vec::new(),
        };
        let found: Vec<_> = (self.layers.iter().enumerate())
            .filter_map(|(place, layer)| {
                let [id] = layer.key.as_slice() else { return None };
                let shot = shots.iter().find(|shot| shot.key == layer.key).filter(|_| self.selected.contains(id))?;
                Some((place, shot.title()?, shot.pose.clone(), shot.framing.2.has_edges()))
            })
            .collect();
        if found.is_empty() {
            return self.show_frame(self.playhead);
        }
        for (place, title, pose, styled) in found {
            let shown = self.title_shown(&title, pose.as_ref(), styled);
            self.layers[place].shown = Some(shown);
        }
        self.place_again();
        Task::none()
    }

    /// The selected clip, where it starts, and how far into it the playhead is (inside it).
    fn clip_at_playhead(&self) -> Option<(&cannotcut_timeline::Clip, i64, i64)> {
        let (_, clip, start) = self.history.timeline().clip(self.selected_clip()?)?;
        let offset = (self.playhead - start).clamp(0, (clip.duration - 1).max(0));
        Some((clip, start, offset))
    }

    /// The edit that gives the selected clip `transform` at the playhead. Each number that
    /// changes goes in a keyframe there if it has keyframes, else in the clip's own transform.
    fn transform_edit(&self, transform: Transform) -> Option<Edit> {
        let (lead, _, offset) = self.clip_at_playhead()?;
        let was = lead.transform_at(offset);
        self.each_selected("Transform", |clip, offset| {
            transform_edit_on(clip, offset, together::with_transform(&was, &transform, clip.transform_at(offset)))
        })
    }

    /// The edit a drag of the selected shape's handles to `transform` makes when it changes its
    /// size: that of its box, the scale staying. None for what is no shape, or not that, or when
    /// the scale has keyframes.
    fn resized_shape(&self, transform: Transform) -> Option<Edit> {
        let (clip, _, offset) = self.clip_at_playhead()?;
        let mut title = clip.media.title.clone()?;
        let plate = title.plate?;
        let now = clip.transform_at(offset);
        let keyed = [Property::ScaleX, Property::ScaleY].iter().any(|scale| clip.keyframes.is_keyed(*scale));
        if keyed || (transform.scale_x, transform.scale_y) == (now.scale_x, now.scale_y) {
            return None;
        }
        let (wide, high) = (transform.scale_x / now.scale_x, transform.scale_y / now.scale_y);
        title.plate = Some(Plate { width: plate.width * wide, height: plate.height * high, ..plate }.within());
        Some(Edit::SetMedia { clip: clip.id, media: Arc::new(clip.media.with_title(title)) })
    }

    /// How much of a frame of `size` the words or shape of `title` take up: see
    /// [`gizmo::Gizmo::content`].
    fn title_content(&mut self, title: &Title, size: (u32, u32)) -> [f32; 2] {
        // Whatever their colours.
        let title = Title { color: [255; 4], highlight: None, ..title.clone() };
        let place = self.title_contents.iter().position(|(kept, at, _)| *at == size && *kept == title);
        let entry = match place {
            Some(place) => self.title_contents.remove(place),
            None => {
                let content = cannotcut_export::title_content(&title, size);
                (title, size, content)
            }
        };
        let content = entry.2;
        self.title_contents.push(entry);
        if self.title_contents.len() > DRAWN_TITLES {
            self.title_contents.remove(0);
        }
        content
    }

    /// The edit that puts keyframes of `properties` at the playhead on the selected clip,
    /// holding their values there, or takes away those there: which, `first` decides. A
    /// property whose last keyframe goes keeps the value it had there.
    fn key_toggle(&self, first: Property, properties: &[Property]) -> Option<Edit> {
        let (clip, _, offset) = self.clip_at_playhead()?;
        let at = clip.source_at(offset);
        let now = clip.transform_at(offset);
        let (mut own, mut keyframes) = (clip.transform, clip.keyframes.clone());
        let taking = keyframes.key_at(first, at).is_some();
        for &property in properties {
            if !taking {
                keyframes.put(property, at, property.of(&now));
            } else if let Some(value) = keyframes.take(property, at)
                && !keyframes.is_keyed(property)
            {
                property.set(&mut own, value);
            }
        }
        Some(placement_edit(clip.id, "Keyframes", own, keyframes))
    }

    /// The timeline frame of the selected clip's next keyframe after the playhead, or with
    /// `forward` false the one before it: of `property`, or of any with None.
    fn next_key(&self, property: Option<Property>, forward: bool) -> Option<i64> {
        let (clip, start, _) = self.clip_at_playhead()?;
        let times = match property {
            Some(property) => clip.keyframes.of(property).iter().map(|key| key.at).collect(),
            None => clip.keyframes.times(),
        };
        let frames = times
            .into_iter()
            .map(|at| start + clip.offset_of(at))
            .filter(|frame| (start..start + clip.duration).contains(frame));
        if forward {
            frames.filter(|frame| *frame > self.playhead).min()
        } else {
            frames.filter(|frame| *frame < self.playhead).max()
        }
    }

    /// The selected clip's style at the playhead with the colour of `ink` there `color`; none for
    /// words' and shapes' own.
    fn style_inked(&self, ink: Ink, color: [u8; 3]) -> Option<Style> {
        let (clip, _, offset) = self.clip_at_playhead()?;
        let mut style = clip.style_at(offset);
        *ink.in_style(&mut style)? = color;
        Some(style)
    }

    /// Gives one of the selected clip's colours `color`: one step to undo.
    fn color_set(&mut self, ink: Ink, color: [u8; 3]) -> Task<Message> {
        // On all of them, also when the first has it already.
        let edit = if matches!(ink, Ink::Fill | Ink::Spoken) {
            self.title_edit(|title| title_inked(title, ink, color, 255))
        } else {
            self.each_selected("Shadow and lines", |clip, offset| {
                let mut style = clip.style_at(offset);
                *ink.in_style(&mut style)? = color;
                style_edit_on(clip, offset, style)
            })
        };
        let Some(edit) = edit else {
            return Task::none();
        };
        let task = self.edit(&edit);
        self.place_again();
        task
    }

    /// One of the selected clip's colours as it is.
    fn color_of(&self, ink: Ink) -> Option<[u8; 3]> {
        let (clip, _, offset) = self.clip_at_playhead()?;
        if ink == Ink::Fill {
            let [red, green, blue, _] = clip.media.title.as_ref()?.color;
            return Some([red, green, blue]);
        }
        if ink == Ink::Spoken {
            return Some(clip.media.title.as_ref()?.highlight.as_ref()?.color);
        }
        ink.in_style(&mut clip.style_at(offset)).copied()
    }

    /// The edit that gives the selected clip `style` at the playhead. Each number that changes
    /// goes in a keyframe there if it has keyframes, else in the clip's own style; the rest
    /// (what is on, colours, which way shadows follow) in the clip's own.
    fn style_edit(&self, style: Style) -> Option<Edit> {
        let (lead, _, offset) = self.clip_at_playhead()?;
        let was = lead.style_at(offset);
        self.each_selected("Shadow and lines", |clip, offset| {
            style_edit_on(clip, offset, together::with_style(&was, &style, clip.style_at(offset)))
        })
    }

    /// The edit that gives the selected text clip `animation` at the playhead: each number
    /// that changes goes in a keyframe there if it has keyframes, else in the clip's own
    /// animators, as does the rest (which animators there are, their units, orders and curves).
    fn animation_edit(&self, animation: TextAnimation) -> Option<Edit> {
        let (lead, _, offset) = self.clip_at_playhead()?;
        let was = lead.animation_at(offset);
        self.each_selected("Text animation", |clip, offset| {
            animation_edit_on(clip, offset, together::with_animation(&was, &animation, clip.animation_at(offset)))
        })
    }

    /// The edit that puts a keyframe of `property` at the playhead on the selected text clip,
    /// holding its value there, or takes away the one there.
    fn animation_key_toggle(&self, property: TextProperty) -> Option<Edit> {
        let (clip, _, offset) = self.clip_at_playhead()?;
        let at = clip.source_at(offset);
        let (mut own, mut keyframes) = (clip.animation, clip.animation_keys.clone());
        let mut animator = own.get(property.slot)?;
        match keyframes.take(property, at) {
            Some(value) => {
                if !keyframes.is_keyed(property) {
                    property.field.set(&mut animator, value);
                    own.set(property.slot, Some(animator));
                }
            }
            None => {
                let now = clip.animation_at(offset).get(property.slot)?;
                keyframes.put(property, at, property.field.of(&now));
            }
        }
        Some(Edit::SetAnimation {
            clip: clip.id,
            animation: own,
            keyframes,
        })
    }

    /// The timeline frame of the selected clip's next keyframe of `property` after the
    /// playhead, or with `forward` false the one before it.
    fn next_animation_key(&self, property: TextProperty, forward: bool) -> Option<i64> {
        let (clip, start, _) = self.clip_at_playhead()?;
        let frames = clip
            .animation_keys
            .of(property)
            .iter()
            .map(|key| start + clip.offset_of(key.at))
            .filter(|frame| (start..start + clip.duration).contains(frame));
        if forward {
            frames.filter(|frame| *frame > self.playhead).min()
        } else {
            frames.filter(|frame| *frame < self.playhead).max()
        }
    }

    /// The edit that gives the selected clip `grade` at the playhead: each slider that changes
    /// goes in a keyframe there if it has keyframes, else in the clip's own colour, as does
    /// what is not on a slider (the wheels' colours, the curves).
    fn grade_edit(&self, grade: cannotcut_timeline::Grade) -> Option<Edit> {
        let (lead, _, offset) = self.clip_at_playhead()?;
        let was = lead.grade_at(offset);
        self.each_selected("Colour", |clip, offset| {
            // Words keep the colour picked for them.
            if clip.media.title.is_some() {
                return None;
            }
            grade_edit_on(clip, offset, together::with_grade(&was, &grade, clip.grade_at(offset)))
        })
    }

    /// The edit that puts a keyframe of a colour slider at the playhead on the selected clip,
    /// holding its value there, or takes away the one there; the last one gone, the clip keeps
    /// the value it had there.
    fn grade_key_toggle(&self, property: cannotcut_timeline::GradeProperty) -> Option<Edit> {
        let (clip, _, offset) = self.clip_at_playhead()?;
        let at = clip.source_at(offset);
        let setting = property.setting();
        let (mut own, mut keyframes) = (clip.grade, clip.grade_keys.clone());
        match keyframes.take(property, at) {
            Some(value) => {
                if !keyframes.is_keyed(property) {
                    own = setting.set(&own, value);
                }
            }
            None => keyframes.put(property, at, setting.get(&clip.grade_at(offset))),
        }
        Some(Edit::Many {
            label: "Colour keyframes",
            edits: vec![
                Edit::SetGrade {
                    clip: clip.id,
                    grade: own,
                },
                Edit::SetGradeKeys {
                    clip: clip.id,
                    keyframes,
                },
            ],
        })
    }

    /// The timeline frame of the selected clip's next keyframe of a colour slider after the
    /// playhead, or with `forward` false the one before it.
    fn next_grade_key(&self, property: cannotcut_timeline::GradeProperty, forward: bool) -> Option<i64> {
        let (clip, start, _) = self.clip_at_playhead()?;
        let frames = clip
            .grade_keys
            .of(property)
            .iter()
            .map(|key| start + clip.offset_of(key.at))
            .filter(|frame| (start..start + clip.duration).contains(frame));
        if forward {
            frames.filter(|frame| *frame > self.playhead).min()
        } else {
            frames.filter(|frame| *frame < self.playhead).max()
        }
    }

    /// The edit that makes the selected clip as loud as `volume` at the playhead: in a keyframe
    /// there when its volume has keyframes, else throughout.
    fn volume_edit(&self, volume: f32) -> Option<Edit> {
        self.each_selected("Volume", |clip, offset| {
            if clip.media.title.is_some() {
                return None;
            }
            if !clip.volume_keys.is_keyed(VolumeProperty) {
                return Some(Edit::SetVolume { clip: clip.id, volume });
            }
            let mut keyframes = clip.volume_keys.clone();
            keyframes.put(VolumeProperty, clip.source_at(offset), volume);
            Some(Edit::SetVolumeKeys { clip: clip.id, keyframes })
        })
    }

    /// The edit that puts a keyframe of the selected clip's volume at the playhead, holding it as
    /// it is there, or takes away the one there; the last one gone, the clip keeps that volume.
    fn volume_key_toggle(&self) -> Option<Edit> {
        let (clip, _, offset) = self.clip_at_playhead()?;
        let at = clip.source_at(offset);
        let (mut volume, mut keyframes) = (clip.volume, clip.volume_keys.clone());
        match keyframes.take(VolumeProperty, at) {
            Some(value) if keyframes.is_empty() => volume = value,
            Some(_) => {}
            None => keyframes.put(VolumeProperty, at, clip.volume_at(offset)),
        }
        Some(Edit::Many {
            label: "Volume keyframes",
            edits: vec![
                Edit::SetVolume { clip: clip.id, volume },
                Edit::SetVolumeKeys { clip: clip.id, keyframes },
            ],
        })
    }

    /// The timeline frame of the selected clip's next volume keyframe after the playhead, or
    /// with `forward` false the one before it.
    fn next_volume_key(&self, forward: bool) -> Option<i64> {
        let (clip, start, _) = self.clip_at_playhead()?;
        let frames = clip
            .volume_keys
            .of(VolumeProperty)
            .iter()
            .map(|key| start + clip.offset_of(key.at))
            .filter(|frame| (start..start + clip.duration).contains(frame));
        if forward {
            frames.filter(|frame| *frame > self.playhead).min()
        } else {
            frames.filter(|frame| *frame < self.playhead).max()
        }
    }

    /// The edit that puts a keyframe of `property` at the playhead on the selected clip,
    /// holding its value there, or takes away the one there; the last one gone, the clip keeps
    /// the value it had there.
    fn style_key_toggle(&self, property: StyleProperty) -> Option<Edit> {
        let (clip, _, offset) = self.clip_at_playhead()?;
        let at = clip.source_at(offset);
        let (mut own, mut keyframes) = (clip.style, clip.style_keys.clone());
        match keyframes.take(property, at) {
            Some(value) => {
                if !keyframes.is_keyed(property) {
                    property.set(&mut own, value);
                }
            }
            None => keyframes.put(property, at, property.of(&clip.style_at(offset))),
        }
        Some(Edit::SetStyle {
            clip: clip.id,
            style: own,
            keyframes,
        })
    }

    /// The timeline frame of the selected clip's next keyframe of `property` after the
    /// playhead, or with `forward` false the one before it.
    fn next_style_key(&self, property: StyleProperty, forward: bool) -> Option<i64> {
        let (clip, start, _) = self.clip_at_playhead()?;
        let frames = clip
            .style_keys
            .of(property)
            .iter()
            .map(|key| start + clip.offset_of(key.at))
            .filter(|frame| (start..start + clip.duration).contains(frame));
        if forward {
            frames.filter(|frame| *frame > self.playhead).min()
        } else {
            frames.filter(|frame| *frame < self.playhead).max()
        }
    }

    /// The edit that gives the selected clip's way in or out `recipe`, keeping its length; None
    /// when it has none.
    fn recipe_edit(&self, edge: Edge, recipe: Recipe) -> Option<Edit> {
        self.each_selected("Transition", |clip, _| {
            let way = way_at(clip, edge)?;
            Some(Edit::SetTransition {
                clip: clip.id,
                edge,
                // One set before the clip was trimmed can be longer than the clip is now.
                transition: Some(Transition { recipe, duration: way.duration.min(clip.duration), ..way }),
            })
        })
    }

    /// What is over the viewer: the handles over the selected clip's picture while it is on
    /// screen and not playing, and a way to pick a picture by pressing on it.
    fn gizmo(&self) -> gizmo::Gizmo {
        let picker = gizmo::Gizmo {
            frame: self.frame_shape(),
            view: self.frame_view,
            picture: self.frame_shape(),
            transform: Transform::IDENTITY,
            content: [1.0, 1.0],
            apart: false,
            handles: false,
            above: Vec::new(),
        };
        self.handles().unwrap_or(picker)
    }

    /// Where `layer`'s picture is in the frame, if it is seen at all.
    fn layer_placement(&self, layer: &Layer) -> Option<Affine> {
        let picture = layer.shown.as_ref()?.size;
        if layer.framing.opacity() * layer.reveal.fade <= 0.0 {
            return None;
        }
        Some(layer.framing.corners(self.frame_shape(), picture))
    }

    /// Gives the value of a number box in Details `value` (in its own units, not as shown),
    /// as its slider would, kept within what it can be: one step to undo.
    fn number_set(&mut self, key: number_box::NumberKey, value: f32) -> Task<Message> {
        use number_box::NumberKey;
        if !value.is_finite() {
            return Task::none();
        }
        let then = |app: &mut Self, first: Message, second: Message| {
            let one = app.update(first);
            let two = app.update(second);
            Task::batch([one, two])
        };
        if let NumberKey::CanvasWidth | NumberKey::CanvasHeight = key {
            let side = value.round().clamp(*CANVAS_SIDES.start() as f32, *CANVAS_SIDES.end() as f32) as u32;
            let (width, height) = self.frame_shape();
            let size = if key == NumberKey::CanvasWidth { (side, height) } else { (width, side) };
            return self.update(Message::CanvasChosen(Some(size)));
        }
        let Some((clip, _, offset)) = self.clip_at_playhead() else {
            return match key {
                NumberKey::Light => then(self, Message::LightChanged(wrap_degrees(value)), Message::LightReleased),
                _ => Task::none(),
            };
        };
        let clip = clip.clone();
        match key {
            NumberKey::Transform(property) => {
                let now = clip.transform_at(offset);
                let mut made = now;
                let value = match property {
                    Property::ScaleX | Property::ScaleY => value.clamp(Transform::LEAST_SCALE, gizmo::MOST_SCALE),
                    Property::SkewX | Property::SkewY => value.clamp(-Transform::MOST_SKEW, Transform::MOST_SKEW),
                    Property::Opacity => value.clamp(0.0, 1.0),
                    Property::Rotation => value,
                    Property::X | Property::Y => value.clamp(-10.0, 10.0),
                };
                property.set(&mut made, value);
                let other = match property {
                    Property::ScaleX => Some(Property::ScaleY),
                    Property::ScaleY => Some(Property::ScaleX),
                    _ => None,
                };
                if let Some(other) = other.filter(|_| self.scale_linked) {
                    let ratio = value / property.of(&now).max(Transform::LEAST_SCALE);
                    let kept = (other.of(&now) * ratio).clamp(Transform::LEAST_SCALE, gizmo::MOST_SCALE);
                    other.set(&mut made, kept);
                }
                if !made.is_valid() {
                    return Task::none();
                }
                then(self, Message::TransformChanged(made), Message::TransformReleased)
            }
            NumberKey::Grade(property) => {
                let setting = property.setting();
                let grade = setting.set(&clip.grade_at(offset), value.clamp(setting.min, setting.max));
                self.update(Message::GradeSet(grade))
            }
            NumberKey::Style(property) => {
                let (low, high) = property.range();
                let mut style = clip.style_at(offset);
                property.set(&mut style, value.clamp(low, high));
                self.update(Message::StyleSet(style))
            }
            NumberKey::Text(property) => {
                let mut animation = clip.animation_at(offset);
                let Some(mut animator) = animation.get(property.slot) else {
                    return Task::none();
                };
                let (low, high) = property.field.range();
                property.field.set(&mut animator, value.clamp(low, high));
                animation.set(property.slot, Some(animator));
                self.update(Message::AnimationSet(animation))
            }
            NumberKey::TitleSize => then(
                self,
                Message::TitleSizeChanged(value.clamp(*Title::SIZES.start(), *Title::SIZES.end())),
                Message::TitleSizeReleased,
            ),
            NumberKey::TitleWrap => then(
                self,
                Message::TitleWrapChanged(value.clamp(*Title::WRAPS.start(), *Title::WRAPS.end())),
                Message::TitleSizeReleased,
            ),
            NumberKey::PlateWidth | NumberKey::PlateHeight | NumberKey::PlateRound(_) => {
                let Some(mut plate) = clip.media.title.as_ref().and_then(|title| title.plate) else {
                    return Task::none();
                };
                match key {
                    NumberKey::PlateWidth => plate.width = value,
                    NumberKey::PlateHeight => plate.height = value,
                    NumberKey::PlateRound(Some(corner)) if !self.corners_linked => plate.round[corner] = value,
                    _ => plate.round = [value; 4],
                }
                then(self, Message::PlateChanged(plate), Message::TitleSizeReleased)
            }
            NumberKey::Channel(ink, channel) => {
                let Some(mut color) = self.color_of(ink) else {
                    return Task::none();
                };
                color[channel] = value.round().clamp(0.0, 255.0) as u8;
                self.update(Message::ColorChosen(ink, color))
            }
            NumberKey::Saturation(ink) | NumberKey::Brightness(ink) => {
                let Some(color) = self.color_of(ink) else {
                    return Task::none();
                };
                let mut hsv = color_wheel::chosen(color, self.wheel_color);
                hsv[if key == NumberKey::Saturation(ink) { 1 } else { 2 }] = value.clamp(0.0, 1.0);
                then(self, Message::ColorChanged(ink, hsv), Message::ColorReleased(ink))
            }
            NumberKey::Volume => {
                then(self, Message::VolumeChanged(value.clamp(0.0, MOST_VOLUME)), Message::VolumeReleased)
            }
            NumberKey::TrackVolume(track) => then(
                self,
                Message::TrackVolumeChanged(track, value.clamp(0.0, MOST_VOLUME)),
                Message::TrackVolumeReleased,
            ),
            NumberKey::SoftenS => then(self, SoundAction::SoftenS(value).into(), SoundAction::Released.into()),
            NumberKey::SoftenP => then(self, SoundAction::SoftenP(value).into(), SoundAction::Released.into()),
            NumberKey::Pitch => then(self, SoundAction::Pitch(value).into(), SoundAction::Released.into()),
            NumberKey::FadeIn => then(self, SoundAction::Fade(Edge::Start, value).into(), SoundAction::Released.into()),
            NumberKey::FadeOut => then(self, SoundAction::Fade(Edge::End, value).into(), SoundAction::Released.into()),
            NumberKey::Pause(which) => self.update(FilmAction::PauseSet(which, value).into()),
            NumberKey::Loudness => self.update(SoundAction::TargetSet(value).into()),
            NumberKey::Dip(which) => self.update(SoundAction::DipSet(which, value).into()),
            NumberKey::CanvasWidth | NumberKey::CanvasHeight => Task::none(),
            NumberKey::Speed => {
                let speed = f64::from(value).clamp(*cannotcut_timeline::SPEEDS.start(), *cannotcut_timeline::SPEEDS.end());
                self.update(Message::SpeedChosen(speed))
            }
            NumberKey::TransitionLength(edge) => {
                then(self, Message::TransitionLengthChanged(edge, value.max(0.0)), Message::TransitionLengthReleased)
            }
            NumberKey::Softness(edge) | NumberKey::Flash(edge) | NumberKey::TransitionBlur(edge) => {
                let Some(way) = way_at(&clip, edge) else {
                    return Task::none();
                };
                let recipe = match key {
                    NumberKey::Softness(_) => Recipe { softness: value.clamp(0.0, 1.0), ..way.recipe },
                    NumberKey::Flash(_) => Recipe { flash: value.clamp(0.0, 1.0), ..way.recipe },
                    _ => Recipe { blur: value.clamp(0.0, cannotcut_timeline::MOST_BLUR), ..way.recipe },
                };
                self.update(Message::TransitionRecipeSet(edge, recipe))
            }
            NumberKey::Light => then(self, Message::LightChanged(wrap_degrees(value)), Message::LightReleased),
        }
    }

    /// How much of a layer's picture there is something in, the box behind its words too.
    fn content_of(&self, layer: &Layer) -> Option<[f32; 2]> {
        let shown = layer.shown.as_ref()?;
        let (width, height) = self.frame_shape();
        let aspect = width as f32 / height.max(1) as f32;
        let behind = shown.block.and_then(|block| block.backdrop(&layer.framing.2.style.backdrop, aspect));
        Some(behind.map_or(shown.content, |(plate, _)| {
            [shown.content[0].max(plate.width), shown.content[1].max(plate.height)]
        }))
    }

    /// The clip on top at `at`, a point of the frame (-1 to 1 across, y up), as the viewer shows
    /// it at the playhead: a layer inside a nested project is its clip on this timeline.
    fn picture_at(&self, at: [f32; 2]) -> Option<ClipId> {
        self.layers.iter().rev().find_map(|layer| {
            let clip = *layer.key.first()?;
            let placement = gizmo::part_of(self.layer_placement(layer)?, self.content_of(layer)?);
            let [x, y] = gizmo::on_picture(&placement, at)?;
            (x.abs() <= 1.0 && y.abs() <= 1.0).then_some(clip)
        })
    }

    fn handles(&self) -> Option<gizmo::Gizmo> {
        if self.playback.is_some() {
            return None;
        }
        self.sole_clip()?;
        let (clip, _, offset) = self.clip_at_playhead()?;
        // Its picture, or that of a clip in the project it plays: on screen at the playhead.
        let place = self.layers.iter().position(|layer| layer.key.first() == Some(&clip.id))?;
        let layer = &self.layers[place];
        let above = self.layers[place + 1..]
            .iter()
            .filter(|over| over.key.first() != Some(&clip.id))
            .filter_map(|over| {
                Some(gizmo::part_of(self.layer_placement(over)?, self.content_of(over)?))
            })
            .collect();
        let frame = self.frame_shape();
        let (picture, content) = if layer.key.len() == 1 {
            let shown = layer.shown.as_ref()?;
            (shown.size, self.content_of(layer)?)
        } else {
            // A nested project is placed whole, as a picture the shape of the frame.
            (frame, [1.0, 1.0])
        };
        let transform = self
            .transform_drag
            .as_ref()
            .map_or_else(|| clip.transform_at(offset), |(transform, _)| *transform);
        Some(gizmo::Gizmo {
            frame,
            view: self.frame_view,
            picture,
            transform,
            content,
            apart: clip.media.title.as_ref().is_some_and(|title| title.plate.is_some()),
            handles: true,
            above,
        })
    }

    /// Lets the sources that are off screen give up their decoders and most of their pictures,
    /// which they do after a moment unless asked for a picture again.
    fn rest_idle_sources(&mut self) {
        let mut at_work = self.layers_at_work();
        // Got ready for a cut that playback is heading for; once it stops, they wait like the
        // rest.
        if self.playback.is_some() {
            at_work.extend(self.warming.iter().copied());
        }
        for source in &mut self.sources {
            if !source.resting && !at_work.contains(&source.generation) {
                source.resting = true;
                source.scrubber.rest();
            }
        }
    }

    /// The sources at work on the layers on screen.
    fn layers_at_work(&self) -> Vec<u64> {
        self.layers.iter().filter_map(|layer| layer.generation).collect()
    }

    /// The top picture on screen, which the readout tells about.
    fn top_shown(&self) -> Option<&Shown> {
        self.layers.iter().rev().find_map(|layer| layer.shown.as_ref())
    }

    /// The pictures on screen as the GPU viewer draws them, bottom first; None when one of them
    /// is drawn another way, or there are none.
    fn composite(&self) -> Option<Composite> {
        let mut layers = Vec::new();
        for layer in &self.layers {
            match layer.shown.as_ref().map(|shown| &shown.picture) {
                Some(Displayed::Yuv(picture)) => {
                    if let Some(block) = layer.shown.as_ref().and_then(|shown| shown.block) {
                        let (framing, frame) = (&layer.framing, self.frame_shape());
                        layers.extend(viewer::backdrop_layer(&block, picture.size(), frame, framing, layer.reveal));
                    }
                    layers.push((picture.clone(), layer.framing.clone(), layer.reveal));
                }
                Some(Displayed::Image(_)) => return None,
                None => {}
            }
        }
        (!layers.is_empty()).then(|| Composite {
            frame: self.frame_shape(),
            view: self.frame_view,
            layers,
        })
    }

    /// The zoom at which the viewer shows a pixel of the frame for each of the screen.
    fn pixel_zoom(&self) -> Option<f32> {
        let scale = self.scale_factor? * theme::ui_scale();
        Some(FrameView::pixel_zoom(self.viewer_area?, self.frame_shape(), scale))
    }

    fn is_pixel_zoomed(&self, zoom: f32) -> bool {
        (self.frame_view.zoom / zoom - 1.0).abs() < 0.0005
    }

    /// The shape of the frame the pictures are placed in: that of the film, which is the canvas
    /// chosen, or else the first clip's picture's, as far as known.
    fn frame_shape(&self) -> (u32, u32) {
        if let Some(canvas) = self.history.timeline().canvas() {
            return canvas;
        }
        self.film_source()
            .and_then(|(target, _)| self.picture_sizes.get(&target).copied())
            .or_else(|| self.top_shown().map(|shown| shown.size))
            .unwrap_or((16, 9))
    }

    fn last_frame(&self) -> i64 {
        (self.history.timeline().duration() - 1).max(0)
    }

    /// After a project file was saved: its project knows the file, and inside a nested
    /// project, what was saved is nothing to save on the way out.
    fn project_saved(&mut self, saved: SavedProject) {
        let folder = saved.path.parent().map(Path::to_path_buf);
        let shown = self.parents.len();
        // The film itself, not a project inside it.
        if saved.level == 0 {
            self.settings.remember_project(&saved.path);
        }
        if saved.level == shown {
            self.unchanged = saved.timeline;
            self.project_path = Some(saved.path);
            self.project_folder = folder;
            return;
        }
        let Some(parent) = self.parents.get_mut(saved.level) else {
            return;
        };
        parent.unchanged = saved.timeline;
        parent.path = Some(saved.path);
        parent.folder = folder.clone();
        // The compound clips kept inside it, down to the one shown, start their paths there
        // too.
        for parent in &mut self.parents[saved.level + 1..] {
            parent.folder = folder.clone();
        }
        self.project_folder = folder;
    }

    /// The edit that changes the selected clips' titles by `change`; None when no text clip or
    /// shape is selected.
    fn title_edit(&self, change: impl Fn(&mut Title)) -> Option<Edit> {
        self.each_selected("Text", |clip, _| {
            let mut title = clip.media.title.clone()?;
            change(&mut title);
            Some(Edit::SetMedia {
                clip: clip.id,
                media: Arc::new(clip.media.with_title(title)),
            })
        })
    }

    /// The edit that makes the selected shape `plate`, and changes others selected as much.
    fn plate_edit(&self, plate: Plate) -> Option<Edit> {
        let (lead, ..) = self.clip_at_playhead()?;
        let was = lead.media.title.as_ref()?.plate?;
        self.title_edit(|title| {
            title.plate = title.plate.map(|own| together::with_plate(&was, &plate, own));
        })
    }

    /// Puts a text clip in at the playhead, on the lowest track above the main one with room
    /// for it there, or on a new track at the top, and selects it.
    fn add_text(&mut self) -> Task<Message> {
        let timeline = self.history.timeline();
        let rate = timeline.rate();
        let at = self.playhead;
        let duration = (TEXT_SECONDS * rate.as_f64()).round() as i64;
        let free = |track: &cannotcut_timeline::Track| {
            track.kind == TrackKind::Video
                && track
                    .clips()
                    .all(|(start, clip)| start + clip.duration <= at || start >= at + duration)
        };
        let found = timeline
            .tracks()
            .enumerate()
            .skip(timeline.main_track().map_or(1, |main| main + 1))
            .find(|(_, track)| free(track))
            .map(|(index, _)| index);
        let clip = NewClip::title(Title::new("Text"), duration, rate);
        let (track, mut edits) = match found {
            Some(track) => (track, Vec::new()),
            None => {
                let index = timeline.tracks().len().max(1);
                let add = Edit::AddTrack {
                    index,
                    kind: TrackKind::Video,
                    name: "Text".to_string(),
                };
                (index, vec![add])
            }
        };
        edits.push(Edit::Place {
            track,
            at,
            clip,
            mode: Placement::Overwrite,
        });
        let edit = Edit::Many {
            label: "Add text",
            edits,
        };
        self.typing = None;
        match self.history.apply(&edit) {
            Ok(created) => {
                self.notice = None;
                self.selected = created.into_iter().collect();
                self.details_tab = DetailsTab::Clip;
                self.tab_before_sound = None;
            }
            Err(error) => self.notice = Some(error.to_string()),
        }
        self.timeline_changed()
    }

    /// The selected clip's title drawn for the viewer, as big as the frame is shown at most;
    /// as `pose` has it when its animators move it. Words that are `styled` need their distance
    /// field, which still words always have.
    fn title_shown(&mut self, title: &Title, pose: Option<&cannotcut_timeline::Pose>, styled: bool) -> Shown {
        let shown = self.title_drawn(title, pose, styled);
        let content = self.title_content(title, shown.size);
        let block = cannotcut_export::Block::of(title, shown.size, pose);
        Shown { content, block, ..shown }
    }

    /// [`title_shown`](Self::title_shown), but for how much of it the words take up.
    fn title_drawn(
        &mut self,
        title: &Title,
        pose: Option<&cannotcut_timeline::Pose>,
        styled: bool,
    ) -> Shown {
        let (frame_width, frame_height) = self.frame_shape();
        let height = if frame_height < TITLE_LEAST_HEIGHT {
            TITLE_HEIGHT
        } else {
            frame_height.min(TITLE_MOST_HEIGHT)
        };
        let width = (f64::from(height) * f64::from(frame_width) / f64::from(frame_height.max(1)))
            .round() as u32;
        let size = (width.max(2) & !1, height & !1);
        if let Some(plate) = title.plate {
            // The shader draws it, animators or not: they move words.
            return Shown {
                size,
                picture: Displayed::Yuv(YuvPicture::shape(size, title.color, plate)),
                order: 0,
                exact: true,
                hardware: false,
                content: [1.0, 1.0],
                block: None,
            };
        }
        // The same words in another colour are drawn already.
        let recolored = |drawn: &Title| {
            drawn.color[3] == title.color[3] && Title { color: title.color, ..drawn.clone() } == *title
        };
        if let Some(pose) = pose.filter(|pose| !pose.is_rest()) {
            let kept = self.posed_title.as_ref().filter(|(kept, kept_size, kept_pose, kept_styled, picture)| {
                (kept == title || picture.is_plain() && recolored(kept)) && *kept_size == size && kept_pose == pose && *kept_styled == styled
            });
            let picture = match kept {
                Some((kept, .., picture)) if kept == title => picture.clone(),
                Some((.., picture)) => {
                    let picture = picture.recolored(title.color);
                    self.posed_title = Some((title.clone(), size, pose.clone(), styled, picture.clone()));
                    picture
                }
                None => {
                    let drawn = cannotcut_export::draw_posed_title(title, size, Some(pose));
                    let field = styled.then(|| {
                        cannotcut_export::title_distances(
                            title,
                            &drawn.alpha,
                            drawn.width as usize,
                            drawn.height as usize,
                        )
                    });
                    let picture = words_picture(title, drawn, field);
                    self.posed_title = Some((title.clone(), size, pose.clone(), styled, picture.clone()));
                    picture
                }
            };
            return Shown {
                size: picture.size(),
                picture: Displayed::Yuv(picture),
                order: 0,
                exact: true,
                hardware: false,
                content: [1.0, 1.0],
                block: None,
            };
        }
        let near = self.titles.iter().position(|(drawn, drawn_size, picture)| {
            picture.is_plain() && recolored(drawn) && *drawn_size == size
        });
        let picture = match self
            .titles
            .iter()
            .position(|(drawn, drawn_size, _)| drawn == title && *drawn_size == size)
        {
            Some(place) => {
                let used = self.titles.remove(place);
                let picture = used.2.clone();
                self.titles.push(used);
                picture
            }
            None if let Some(place) = near => {
                let (.., picture) = self.titles.remove(place);
                let picture = picture.recolored(title.color);
                self.titles.push((title.clone(), size, picture.clone()));
                picture
            }
            None => {
                let drawn = draw_title(title, size);
                // How far each pixel is from the letters' edge, for their shadows and lines.
                let field = cannotcut_export::title_distances(
                    title,
                    &drawn.alpha,
                    drawn.width as usize,
                    drawn.height as usize,
                );
                let picture = words_picture(title, drawn, Some(field));
                self.titles.push((title.clone(), size, picture.clone()));
                if self.titles.len() > DRAWN_TITLES {
                    self.titles.remove(0);
                }
                picture
            }
        };
        Shown {
            size: picture.size(),
            picture: Displayed::Yuv(picture),
            order: 0,
            exact: true,
            hardware: false,
            content: [1.0, 1.0],
            block: None,
        }
    }

    /// The selected clip Details shows; with several, the first of them, which the others are
    /// changed along with (see [`each_selected`](Self::each_selected)).
    fn selected_clip(&self) -> Option<ClipId> {
        self.selected.first().copied()
    }

    /// The selected clip, when it is the only one.
    fn sole_clip(&self) -> Option<ClipId> {
        self.selected_clip().filter(|_| self.selected.len() == 1)
    }

    /// The edits `make` makes for each selected clip, told how far into it the playhead is (or
    /// the end of it nearer to that), as one called `label`; None when it makes none.
    fn each_selected(
        &self,
        label: &'static str,
        make: impl Fn(&cannotcut_timeline::Clip, i64) -> Option<Edit>,
    ) -> Option<Edit> {
        together::each(self.history.timeline(), &self.selected, self.playhead, label, make)
    }

    /// As [`each_selected`](Self::each_selected), leaving out clips that cannot take the change,
    /// for want of room say, as long as one can.
    fn each_that_can(
        &self,
        label: &'static str,
        make: impl Fn(&cannotcut_timeline::Clip, i64) -> Option<Edit>,
    ) -> Option<Edit> {
        Some(together::able(self.history.timeline(), self.each_selected(label, make)?))
    }

    /// A name for a new compound clip: the first "Compound N" no clip here has.
    fn compound_name(&self) -> String {
        let timeline = self.history.timeline();
        let taken: HashSet<&str> = timeline
            .tracks()
            .flat_map(|track| track.clips())
            .map(|(_, clip)| clip.name.as_str())
            .collect();
        (1..)
            .map(|number| format!("Compound {number}"))
            .find(|name| !taken.contains(name.as_str()))
            .expect("names never run out")
    }

    /// Why the selected clips cannot become a compound clip, in words; None when they can.
    fn compound_problem(&self) -> Option<String> {
        let timeline = self.history.timeline();
        match timeline.compound(&self.selected, "") {
            Ok(_) => None,
            Err(EditError::InTheWay(id)) => {
                let name = timeline.clip(id).map_or_else(String::new, |(_, clip, _)| {
                    clip.name.clone()
                });
                Some(format!(
                    "\"{name}\" is where the compound clip would go: select it too, or move it"
                ))
            }
            Err(error) => Some(error.to_string()),
        }
    }

    /// Makes a compound clip, which is then the clip selected.
    fn compound_edit(&mut self, edit: &Edit) -> Task<Message> {
        match self.history.apply(edit) {
            Ok(created) => {
                self.notice = None;
                self.selected = created.into_iter().collect();
            }
            Err(error) => self.notice = Some(error.to_string()),
        }
        self.timeline_changed()
    }

    /// Saves a compound clip of the clips chosen as a project file of its own at `path`, off
    /// the UI thread; the clip goes on the timeline once that is done.
    fn save_compound(&mut self, path: PathBuf) -> Task<Message> {
        let clips = std::mem::take(&mut self.compounding);
        // Saving over a project open here would lose it.
        let same = |open: &Path| {
            let canonical = |path: &Path| std::fs::canonicalize(path).ok();
            canonical(open).is_some_and(|open| canonical(&path) == Some(open))
        };
        let open = self.parents.iter().filter_map(|parent| parent.path.as_deref());
        if open.chain(self.project_path.as_deref()).any(same) {
            let name = file_name(&path);
            self.notice = Some(format!("{name} is open here: save the compound clip elsewhere"));
            return Task::none();
        }
        let name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut inner = match self.history.timeline().compound(&clips, name) {
            Ok(inner) => inner,
            Err(error) => {
                self.notice = Some(error.to_string());
                return Task::none();
            }
        };
        // The file may be anywhere, where paths starting at this project's folder would lead
        // nowhere.
        if let Some(folder) = &self.project_folder {
            inner.make_paths_absolute(folder);
        }
        let step = self.nest_step;
        let saving = async move {
            inner.save(&path).map_err(|error| error.to_string())?;
            let canonical = std::fs::canonicalize(&path).map_err(|error| error.to_string())?;
            Ok((clips, Arc::new(Nested::linked(inner, canonical)), path))
        };
        Task::perform(saving, move |result| Message::CompoundSaved(step, result))
    }

    /// Makes an edit the user asked for; it can be undone.
    fn edit(&mut self, edit: &Edit) -> Task<Message> {
        self.typing = None;
        let made = self.history.apply(edit);
        let task = self.timeline_changed();
        match made {
            Ok(_) => {
                self.notice = None;
                if !edit.is_of_all_tracks() {
                    self.behind = self.history.left_behind();
                }
            }
            Err(error) => self.notice = Some(error.to_string()),
        }
        task
    }

    /// The cut at the playhead: through the selected clip when the playhead is on it, otherwise
    /// through the topmost clip there. None when the playhead is on no clip, or on a cut.
    fn split_edit(&self) -> Option<Edit> {
        let timeline = self.history.timeline();
        let cuts = |track: usize| {
            let (_, offset) = timeline.track(track)?.clip_at(self.playhead)?;
            (offset > 0).then_some(track)
        };
        let selected = self
            .sole_clip()
            .and_then(|id| timeline.clip(id))
            .filter(|(_, clip, start)| (start + 1..start + clip.duration).contains(&self.playhead))
            .map(|(track, ..)| track);
        let track = selected.or_else(|| (0..timeline.tracks().len()).rev().find_map(cuts))?;
        Some(Edit::Split {
            track,
            at: self.playhead,
        })
    }

    /// Taking the selected clips away. On a magnetic track the clips after them close up.
    fn delete_edit(&self) -> Option<Edit> {
        let timeline = self.history.timeline();
        let mut edits: Vec<Edit> = self
            .selected
            .iter()
            .filter_map(|id| {
                let (track, clip, _) = timeline.clip(*id)?;
                let ripple = timeline.track(track).is_some_and(|track| track.magnetic);
                Some(Edit::Remove {
                    clip: clip.id,
                    ripple,
                })
            })
            .collect();
        match edits.len() {
            0 => None,
            1 => edits.pop(),
            _ => Some(Edit::Many {
                label: "Delete",
                edits,
            }),
        }
    }

    /// How much later than the sound card reports the sound is heard, in milliseconds, when
    /// that is known for the output in use.
    fn output_delay(&self) -> Option<u64> {
        match self.sound.status() {
            SoundStatus::Ready { device, .. } => self
                .sound_delay
                .or_else(|| self.settings.sound_delays.get(&device).copied()),
            _ => None,
        }
    }

    /// While playing to the sound card, it went away or another was picked, and the output was
    /// opened again: the sound starts again from the playhead, through the new output, and the
    /// pictures wait for it; with no output, the system clock takes over.
    fn follow_sound_output(&mut self) {
        let opened = self.sound.opened();
        if opened == self.sound_opened {
            return;
        }
        self.sound_opened = opened;
        let Some(playback) = &self.playback else {
            return;
        };
        if !matches!(playback.clock, Clock::Sound { .. }) {
            return;
        }
        let now = Instant::now();
        let clock = match self.sound.status() {
            SoundStatus::Ready { .. } if !self.silent => {
                let delay = self.output_delay().unwrap_or(0);
                self.sound.set_delay(Duration::from_millis(delay));
                let timeline = self.heard_timeline();
                let folder = self.project_folder.clone();
                self.sound.play(timeline, self.playhead, folder);
                Clock::Sound { asked_at: now }
            }
            _ => Clock::Wall {
                started: now,
                from: self.playhead,
            },
        };
        if let Some(playback) = &mut self.playback {
            playback.clock = clock;
        }
    }

    /// Starts the sync test: playing stops, and the beeps start, at the delay set for the
    /// output in use.
    fn start_sync_test(&mut self) {
        self.stop_playing();
        let delay = self.output_delay().unwrap_or(0);
        self.sound.set_delay(Duration::from_millis(delay));
        self.sound.play_tone();
        let rate = match self.sound.status() {
            SoundStatus::Ready { rate, .. } => rate,
            _ => 48_000,
        };
        self.sync_test = Some(SyncTest::new(rate));
    }

    /// Ends playback, sound and all.
    fn stop_playing(&mut self) {
        self.playback = None;
        self.sound_tab.away.clear();
        self.sound.stop();
        self.levels.stop();
    }

    /// Puts the playhead where the user wants it, which ends playback.
    fn move_playhead(&mut self, frame: i64) -> Task<Message> {
        self.stop_playing();
        let frame = frame.clamp(0, self.last_frame());
        if frame == self.playhead {
            return Task::none();
        }
        self.playhead = frame;
        self.show_playhead()
    }

    /// Starts making the timeline into a film at `path`, in the background.
    fn export(&mut self, path: PathBuf) -> Task<Message> {
        self.export_with(path, self.settings.export)
    }

    /// Starts making the project into a film at `path`, with `options`.
    fn export_with(&mut self, path: PathBuf, options: cannotcut_export::Options) -> Task<Message> {
        if self.exporting.is_some() {
            return Task::none();
        }
        let (sender, events) = mpsc::unbounded();
        // Tracks are shared, so the copy the export works from is cheap; editing goes on
        // without changing the film being made.
        let export = Export::start(
            self.history.timeline().clone(),
            self.project_folder.clone(),
            path.clone(),
            options,
            move |event| {
                let _ = sender.unbounded_send(event);
            },
        );
        self.exporting = Some(Exporting {
            export,
            path,
            started: Instant::now(),
            done: 0,
            total: self.history.timeline().duration(),
            encoder: None,
        });
        Task::run(events, Message::Exported)
    }

    /// The media file a film takes its shape from: that of the first clip on the main track,
    /// or else the first anywhere, looking into nested projects. The export works it out the
    /// same way.
    fn film_source(&self) -> Option<(String, PathBuf)> {
        self.location(&self.history.timeline().first_shot()?)
    }

    /// Reads the picture size of the media a film takes its shape from, in the background,
    /// unless it is known already.
    fn read_film_size(&mut self) -> Task<Message> {
        let Some((target, path)) = self.film_source() else {
            return Task::none();
        };
        if self.picture_sizes.contains_key(&target) || !self.sizing.insert(target.clone()) {
            return Task::none();
        }
        let (sender, read) = oneshot::channel();
        let started = std::thread::Builder::new()
            .name("cannotcut-probe".to_string())
            .spawn(move || {
                let _ = sender.send(picture_size(&path).ok());
            });
        if started.is_err() {
            return Task::none();
        }
        Task::perform(async move { read.await.ok().flatten() }, move |size| {
            Message::PictureSized(target.clone(), size)
        })
    }

    fn export_event(&mut self, event: ExportEvent) {
        let Some(exporting) = &mut self.exporting else {
            return;
        };
        match event {
            ExportEvent::Started { encoder, .. } => exporting.encoder = Some(encoder),
            ExportEvent::Progress { done, total } => {
                exporting.done = done;
                exporting.total = total;
            }
            ExportEvent::Finished(result) => {
                self.export_outcome = Some(match &result {
                    Ok(summary) => serde_json::json!({
                        "state": "finished",
                        "path": summary.path,
                        "frames": summary.frames,
                        "seconds": (summary.took.as_secs_f64() * 10.0).round() / 10.0,
                    }),
                    Err(error) => serde_json::json!({
                        "state": if error == "cancelled" { "cancelled" } else { "failed" },
                        "path": exporting.path,
                        "error": error,
                    }),
                });
                self.notice = Some(match result {
                    Ok(summary) => format!(
                        "Exported {} in {:.0} s",
                        summary
                            .path
                            .file_name()
                            .map_or(summary.path.display().to_string(), |name| name
                                .to_string_lossy()
                                .into_owned()),
                        summary.took.as_secs_f64()
                    ),
                    Err(error) if error == "cancelled" => "Export cancelled".to_string(),
                    Err(error) => format!("Export failed: {error}"),
                });
                self.exporting = None;
            }
        }
    }

    /// Makes an edit that changes only what is heard. Playback carries on: the sound is
    /// picked up again from the playhead, as the edit leaves it.
    fn sound_edit(&mut self, edit: &Edit) -> Task<Message> {
        match self.history.apply(edit) {
            Ok(_) => self.notice = None,
            Err(error) => {
                self.notice = Some(error.to_string());
                return Task::none();
            }
        }
        self.sound_changed();
        Task::none()
    }

    /// Goes on playing with the sound as it is to be now.
    fn sound_changed(&mut self) {
        let timeline = self.heard_timeline();
        if let Some(playback) = &mut self.playback
            && let Clock::Sound { .. } = playback.clock
        {
            let folder = self.project_folder.clone();
            if !self.sound.replace(timeline.clone(), folder.clone()) {
                // No sound heard yet to carry on from.
                self.sound.play(timeline, self.playhead, folder);
                playback.clock = Clock::Sound {
                    asked_at: Instant::now(),
                };
            }
        }
    }

    /// When the project came to run at another rate, by an edit or by undoing one, what is counted
    /// in its frames stays at the time it was.
    fn follow_rate(&mut self) {
        let now = (self.nest_step, self.history.timeline().rate());
        let (step, before) = std::mem::replace(&mut self.rate_followed, now);
        if (step, before) == now || step != now.0 {
            return;
        }
        let times = now.1.as_f64() / before.as_f64();
        self.playhead = (self.playhead as f64 * times).round() as i64;
        if let Some(view) = &mut self.timeline_view {
            view.scale /= times as f32;
            view.start *= times as f32;
        }
        self.rate_changed(times);
    }

    /// The timeline was edited: what is under the playhead may be something else now.
    fn timeline_changed(&mut self) -> Task<Message> {
        self.stop_playing();
        self.follow_rate();
        self.behind = None;
        let timeline = self.history.timeline();
        self.preview = None;
        let there: HashSet<ClipId> =
            timeline.tracks().flat_map(|track| track.clips()).map(|(_, clip)| clip.id).collect();
        self.selected.retain(|id| there.contains(id));
        // With no clips left there is nothing to pick, and no Select button to stop it.
        self.selecting &= timeline.duration() > 0;
        self.playhead = self.playhead.clamp(0, self.last_frame());
        self.show_playhead()
    }

    /// Something the form of the pictures depends on has changed.
    fn viewer_changed(&mut self) -> Task<Message> {
        if self.form.is_none() {
            // Nothing is on screen yet, so there is no drag to wait out.
            self.adopt_form()
        } else {
            self.resized_at = Some(Instant::now());
            Task::none()
        }
    }

    /// Starts asking the decoders for pictures that suit the viewer as it is now.
    fn adopt_form(&mut self) -> Task<Message> {
        let (Some(path), Some(area), Some(scale)) =
            (self.viewer, self.viewer_area, self.scale_factor)
        else {
            return Task::none();
        };
        // The screen's own scaling, and the size the UI is drawn at on top of it.
        let scale = scale * theme::ui_scale();
        let form = Form {
            output: path.output(),
            max_size: (
                (area.width * scale).ceil() as u32,
                (area.height * scale).ceil() as u32,
            ),
            closer: (self.frame_view.zoom * 2.0).ceil().clamp(2.0, 16.0) / 2.0,
        };
        if self.form == Some(form) {
            return Task::none();
        }
        self.form = Some(form);
        self.show_playhead()
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            control::subscription(),
            keyboard::listen().map(Message::Key),
            window::close_requests().map(Message::CloseRequested),
            time::every(MEMORY_REFRESH).map(|_| Message::MemoryTick),
            time::every(autosave::EVERY).map(|_| Message::AutosaveTick),
            iced::event::listen_with(|event, _status, window| match event {
                iced::Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                    Some(Message::ModifiersHeld(modifiers))
                }
                iced::Event::Window(window::Event::Rescaled(scale_factor)) => {
                    Some(Message::Rescaled(window, scale_factor))
                }
                iced::Event::Window(window::Event::FileDropped(path)) => {
                    Some(Message::FilesChosen(vec![path]))
                }
                iced::Event::Window(window::Event::FileHovered(_)) => {
                    Some(Message::FilesOver(true))
                }
                iced::Event::Window(window::Event::FilesHoveredLeft) => {
                    Some(Message::FilesOver(false))
                }
                iced::Event::Window(window::Event::Moved(at)) => {
                    Some(Message::WindowMovedTo(window, at))
                }
                iced::Event::Window(window::Event::Resized(size)) => {
                    Some(Message::WindowResizedTo(window, size))
                }
                _ => None,
            }),
        ];
        if self.resized_at.is_some() {
            subscriptions.push(time::every(RESIZE_POLL).map(|_| Message::ResizeTick));
        }
        if self.moving_away.is_some() {
            // Windows posts the button's release when it is done moving the window.
            subscriptions.push(iced::event::listen_with(|event, _status, window| match event {
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
                    Some(Message::PointerReleased(window))
                }
                _ => None,
            }));
        }

        if self.moving(Instant::now()) {
            // One for every frame the display shows, while something moves.
            subscriptions.push(window::frames().map(|_| Message::MotionFrame));
        }
        if self.viewer_moving {
            // Wherever the pointer goes while the viewer is moved, until the button is let go.
            subscriptions.push(iced::event::listen_with(|event, _status, window| {
                use iced::{Event, mouse};
                match event {
                    Event::Mouse(mouse::Event::CursorMoved { position }) => {
                        Some(Message::ViewerDraggedTo(window, position))
                    }
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                        Some(Message::ViewerReleased)
                    }
                    _ => None,
                }
            }));
        }
        if self.asset_drag.as_ref().is_some_and(|drag| !drag.dropped) {
            // Wherever the pointer goes while media is dragged, until the button is let go.
            subscriptions.push(iced::event::listen_with(|event, _status, window| {
                use iced::{Event, mouse, touch};
                match event {
                    Event::Mouse(mouse::Event::CursorMoved { position })
                    | Event::Touch(touch::Event::FingerMoved { position, .. }) => {
                        Some(Message::AssetDragged(window, position))
                    }
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                    | Event::Touch(
                        touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. },
                    ) => Some(Message::AssetReleased),
                    _ => None,
                }
            }));
        }
        if self.dividing.is_some() {
            // Wherever the pointer goes while a divider is held, not only over the divider.
            subscriptions.push(iced::event::listen_with(|event, _status, _window| {
                use iced::{Event, mouse, touch};
                match event {
                    Event::Mouse(mouse::Event::CursorMoved { position })
                    | Event::Touch(touch::Event::FingerMoved { position, .. }) => {
                        Some(Message::DividerDragged(position))
                    }
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                    | Event::Touch(
                        touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. },
                    ) => Some(Message::DividerReleased),
                    _ => None,
                }
            }));
        }
        if self.dock_resizing {
            // Kept once the gap is let go of, not at every step of the drag.
            subscriptions.push(iced::event::listen_with(|event, _status, _window| {
                use iced::{Event, mouse, touch};
                match event {
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                    | Event::Touch(
                        touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. },
                    ) => Some(Message::DockSettled),
                    _ => None,
                }
            }));
        }
        if self.sync_test.is_some() {
            subscriptions.push(window::frames().map(|_| Message::SyncTick));
        }
        if self.playback.is_some() {
            // One tick for every frame the display shows.
            subscriptions.push(window::frames().map(|_| Message::PlayTick));
        }
        Subscription::batch(subscriptions)
    }

    fn view(&self, window: window::Id) -> Element<'_, Message> {
        let content: Element<'_, Message> = match self.away.iter().find(|away| away.window == window) {
            Some(away) => {
                let (part, full_screen) = (away.part, away.full_screen);
                responsive(move |size| self.panel_window(part, window, full_screen, size)).into()
            }
            None => responsive(move |size| self.layout(size)).into(),
        };
        // Over everything while a colour is to be taken from the screen: the press is for that.
        let picking = self.color_picking.map(|_| {
            mouse_area(space().width(Fill).height(Fill))
                .interaction(iced::mouse::Interaction::Crosshair)
                .on_press(Message::ColorPicked)
                .on_right_press(Message::ColorPicking(None))
        });
        Stack::new().push(content).push(picking).width(Fill).height(Fill).into()
    }

    /// What is open over the window now.
    fn overlays(&self) -> Overlays {
        let dialog = if self.leaving.is_some() {
            Some(1)
        } else if self.export_dialog {
            Some(2)
        } else if self.compound_dialog {
            Some(3)
        } else if self.about.is_some() {
            Some(4)
        } else if self.appearance.is_some() {
            Some(5)
        } else if self.sound_outputs.is_some() {
            Some(6)
        } else if self.film_tools.asking.is_some() {
            Some(8)
        } else if !self.recovered.is_empty() {
            Some(7)
        } else {
            None
        };
        Overlays {
            menu: self.more,
            drawer: self.drawer,
            dialog,
        }
    }

    /// Eases in what has opened since `before`, and eases the side panel and the menu back if
    /// they were put away.
    fn ease_in(&mut self, before: Overlays) {
        let now = Instant::now();
        let after = self.overlays();
        if after.menu != before.menu {
            match after.menu {
                Some(bar) => {
                    if self.menu_shown != Some(bar) {
                        // Another menu, if one was wiping away, gives way at once.
                        self.menu_in = motion::Tween::at(0.0);
                        self.menu_shown = Some(bar);
                    }
                    self.menu_in.go(1.0, motion::MENU, now);
                }
                None => self.menu_in.go(0.0, motion::MENU, now),
            }
        }
        if after.dialog != before.dialog && after.dialog.is_some() {
            self.dialog_in = motion::Tween::new(0.0, 1.0, motion::DIALOG);
        }
        if after.drawer != before.drawer {
            match after.drawer {
                Some(side) => {
                    if self.drawer_shown != Some(side) {
                        // The other panel, if it was out, is swapped at once.
                        self.drawer_out = motion::Tween::at(0.0);
                        self.drawer_shown = Some(side);
                    }
                    self.drawer_out.go(1.0, motion::DRAWER, now);
                }
                None => self.drawer_out.go(0.0, motion::DRAWER, now),
            }
        }
    }

    /// Whether anything of the app's own is moving at `now`, so the window is drawn every
    /// frame. Buttons ask for their own frames.
    fn moving(&self, now: Instant) -> bool {
        self.panel_motion.is_some()
            || self.tracks_scrolled.moving()
            || self.drawer_out.moving(now)
            || (self.drawer.is_none() && self.drawer_shown.is_some())
            || self.menu_in.moving(now)
            || (self.more.is_none() && self.menu_shown.is_some())
            || self.dialog_in.moving(now)
    }

    /// Starts `side` closing (`hiding`) or opening, if things move and it is docked beside
    /// another; whether it started. An opening panel is in the dock already, and starts shut.
    fn start_panel_motion(&mut self, side: Side, hiding: bool) -> bool {
        if !motion::on() {
            return false;
        }
        let Some((split, open, first)) = dock::split_beside(&self.dock, side.part()) else {
            return false;
        };
        let shut = if first { 0.0 } else { 1.0 };
        if !hiding {
            self.dock.resize(split, shut);
        }
        self.panel_motion = Some(PanelMotion {
            side,
            hiding,
            split,
            open,
            shut,
            progress: motion::Tween::new(0.0, 1.0, motion::PANEL),
        });
        true
    }

    /// Brings a side panel closing or opening to its end at once: open where it was, or out of
    /// the dock.
    fn finish_panel_motion(&mut self) {
        let Some(motion) = self.panel_motion.take() else {
            return;
        };
        // Taken out as it was open, so that it comes back the same.
        self.dock.resize(motion.split, motion.open);
        if motion.hiding {
            self.hide_side(motion.side);
        }
        self.keep_layout();
    }

    /// The viewer's place in the dock, while it is docked.
    fn viewer_pane(&self) -> Option<pane_grid::Pane> {
        self.dock
            .iter()
            .find(|(_, part)| **part == Part::Viewer)
            .map(|(pane, _)| *pane)
    }

    /// Whether `side` is hidden from the dock by its button in the top bar.
    fn is_hidden(&self, side: Side) -> bool {
        self.hidden.iter().any(|(hidden, _)| *hidden == side)
    }

    /// Takes `side` out of the dock, the panels beside it taking its room, unless it is in a
    /// window of its own or hidden already.
    fn hide_side(&mut self, side: Side) {
        if self.is_away(side.part()) || self.is_hidden(side) {
            return;
        }
        if let Some(back) = dock::take_out(&mut self.dock, side.part()) {
            self.hidden.push((side, back));
        }
    }

    /// Puts `side` back in the dock where it was hidden from; whether it was hidden. Those
    /// hidden after it come back first, so that what was beside it is as it was, and go again.
    fn show_side(&mut self, side: Side) -> bool {
        let Some(index) = self.hidden.iter().position(|(hidden, _)| *hidden == side) else {
            return false;
        };
        let later: Vec<(Side, dock::Back)> = self.hidden.drain(index + 1..).collect();
        for (later_side, back) in later.iter().rev() {
            dock::put_back(&mut self.dock, later_side.part(), back);
        }
        let (_, back) = self.hidden.remove(index);
        dock::put_back(&mut self.dock, side.part(), &back);
        for (later_side, _) in later {
            self.hide_side(later_side);
        }
        true
    }

    /// Whether `part` is in a window of its own.
    fn is_away(&self, part: Part) -> bool {
        self.away
            .iter()
            .any(|away| away.part == part || away.tabs.iter().any(|(tab, _)| *tab == part))
    }

    /// Takes `part` out of the dock into a window of its own, at `at` on the screens if given
    /// (as windows are placed: screen pixels over the screen's scaling).
    fn pop_out(&mut self, part: Part, at: Option<iced::Point>) -> Task<Message> {
        self.finish_panel_motion();
        if self.is_away(part) {
            return Task::none();
        }
        // Not the last panel: the main window keeps one.
        let Some(back) = dock::take_out(&mut self.dock, part) else {
            return Task::none();
        };
        let mut settings = panel_window_settings();
        if let Some(at) = at {
            // Its title bar under the pointer, as it was let go.
            let scale = theme::ui_scale();
            settings.position = window::Position::Specific(iced::Point::new(
                at.x - 60.0 * scale,
                at.y - 16.0 * scale,
            ));
        }
        let (window, opened) = window::open(settings);
        self.away.push(Away {
            window,
            part,
            back,
            tabs: Vec::new(),
            full_screen: false,
            visiting: false,
            placement: None,
        });
        if part == Part::Viewer {
            self.scale_factor = None;
        }
        self.keep_layout();
        opened.then(title_bar::dress)
    }

    /// Where the panel window `moving`, whose corner is at `at`, would go if let go now: by
    /// where its title bar was taken hold of, which is under the pointer.
    fn drop_target_at(&self, moving: window::Id, at: iced::Point) -> Option<DropTarget> {
        let grab = self.moving_away?.grab;
        let pointer = iced::Point::new(at.x + grab.x, at.y + grab.y);
        let inside = |window: window::Id| -> Option<iced::Point> {
            let corner = self.window_at.get(&window)?;
            let size = self.window_size.get(&window)?;
            let local = iced::Point::new(pointer.x - corner.x, pointer.y - corner.y);
            let over = local.x >= 0.0
                && local.y >= 0.0
                && local.x <= size.width
                && local.y <= size.height;
            over.then_some(local)
        };
        // Other panel windows first: they are usually in front of the main one.
        for away in &self.away {
            if away.window != moving && !away.full_screen && inside(away.window).is_some() {
                return Some(DropTarget::Window(away.window));
            }
        }
        let local = inside(self.main_window)?;
        let size = self.window_size.get(&self.main_window)?;
        match self.dock_region_at(*size, local) {
            Some((pane, edge)) => Some(DropTarget::Pane(pane, edge)),
            None if size.width < panels::DOCKED_WIDTH => Some(DropTarget::Main),
            None => None,
        }
    }

    /// Drops the panel window `window` on `target`: docked there, back in the main window, or
    /// into another panel's window as a tab.
    fn drop_away(&mut self, window: window::Id, target: DropTarget) -> Task<Message> {
        match target {
            DropTarget::Main => self.put_back(window),
            DropTarget::Pane(mut pane, edge) => {
                if self.dock.get(pane).is_none() {
                    return Task::none();
                }
                let Some(index) = self.away.iter().position(|away| away.window == window) else {
                    return Task::none();
                };
                let away = self.away.remove(index);
                let axis = match edge {
                    pane_grid::Edge::Left | pane_grid::Edge::Right => pane_grid::Axis::Vertical,
                    pane_grid::Edge::Top | pane_grid::Edge::Bottom => pane_grid::Axis::Horizontal,
                };
                let parts = std::iter::once(away.part).chain(away.tabs.iter().map(|(part, _)| *part));
                for part in parts {
                    if let Some((new, _)) = self.dock.split(axis, pane, part) {
                        // A split puts the new panel after; before is the left or the top.
                        if matches!(edge, pane_grid::Edge::Left | pane_grid::Edge::Top) {
                            self.dock.swap(new, pane);
                        }
                        pane = new;
                    }
                }
                self.scale_factor = None;
                self.keep_layout();
                window::close(window)
            }
            DropTarget::Window(other) => {
                let Some(index) = self.away.iter().position(|away| away.window == window) else {
                    return Task::none();
                };
                if !self.away.iter().any(|away| away.window == other) {
                    return Task::none();
                }
                let moved = self.away.remove(index);
                if let Some(into) = self.away.iter_mut().find(|away| away.window == other) {
                    // Shown there, with what was shown and the rest as tabs.
                    let shown = std::mem::replace(&mut into.part, moved.part);
                    let back = std::mem::replace(&mut into.back, moved.back);
                    into.tabs.push((shown, back));
                    into.tabs.extend(moved.tabs);
                }
                self.scale_factor = None;
                self.keep_layout();
                window::close(window)
            }
        }
    }

    /// The window the viewer is in.
    fn viewer_window(&self) -> window::Id {
        self.away
            .iter()
            .find(|away| away.part == Part::Viewer)
            .map_or(self.main_window, |away| away.window)
    }

    /// Opens the panels' own windows that were open when the app last closed, `kept` as
    /// `keep_layout` wrote them: each where it was, maximized or over the whole screen as it
    /// was.
    fn reopen_away(&mut self, kept: Option<&serde_json::Value>) -> Task<Message> {
        let Some(kept) = kept.and_then(serde_json::Value::as_array) else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        for entry in kept {
            let Some(part) = entry.get("part").and_then(|part| part.as_str()) else {
                continue;
            };
            let Some(part) = Part::from_key(part) else {
                continue;
            };
            if part == Part::Timeline || self.is_away(part) {
                continue;
            }
            let Some(back) = dock::take_out(&mut self.dock, part) else {
                continue;
            };
            let placement = entry
                .get("placement")
                .and_then(placement::Placement::from_value);
            let full_screen = entry.get("full_screen").and_then(|on| on.as_bool()) == Some(true);
            // Shown once in place, so that it does not jump there in sight.
            let (window, opened) = window::open(window::Settings {
                visible: false,
                ..panel_window_settings()
            });
            // Panels that were tabs in it.
            let mut tabs = Vec::new();
            let kept_tabs = entry.get("tabs").and_then(|tabs| tabs.as_array());
            for tab in kept_tabs.into_iter().flatten() {
                let Some(tab) = tab.as_str().and_then(Part::from_key) else {
                    continue;
                };
                if tab == Part::Timeline || tab == part || self.is_away(tab) {
                    continue;
                }
                if let Some(back) = dock::take_out(&mut self.dock, tab) {
                    tabs.push((tab, back));
                }
            }
            self.away.push(Away {
                window,
                part,
                back,
                tabs,
                full_screen,
                visiting: false,
                placement,
            });
            let mode = if full_screen {
                window::Mode::Fullscreen
            } else {
                window::Mode::Windowed
            };
            tasks.push(opened.then(move |window| {
                let placed = match placement {
                    Some(placement) => placement::apply(window, placement),
                    None => Task::none(),
                };
                title_bar::dress(window)
                    .chain(placed)
                    .chain(window::set_mode(window, mode))
            }));
        }
        Task::batch(tasks)
    }

    /// Shows the docked viewer over the whole of the screen the main window is on, until left.
    fn fill_screen(&mut self) -> Task<Message> {
        self.finish_panel_motion();
        if self.is_away(Part::Viewer) {
            return Task::none();
        }
        let Some(back) = dock::take_out(&mut self.dock, Part::Viewer) else {
            return Task::none();
        };
        // Shown once over the screen, not on its way there.
        let (window, opened) = window::open(window::Settings {
            visible: false,
            ..panel_window_settings()
        });
        self.away.push(Away {
            window,
            part: Part::Viewer,
            back,
            tabs: Vec::new(),
            full_screen: true,
            visiting: true,
            placement: None,
        });
        self.scale_factor = None;
        let main = self.main_window;
        opened.then(move |window| {
            let beside = placement::read(main).then(move |found| match found {
                // On the same screen, but never maximized: Windows would then keep the taskbar's
                // strip free of the picture.
                Some(placement) => {
                    placement::apply(window, placement::Placement { maximized: false, ..placement })
                }
                None => Task::none(),
            });
            title_bar::dress(window)
                .chain(beside)
                .chain(window::set_mode(window, window::Mode::Fullscreen))
                .chain(window::gain_focus(window))
        })
    }

    /// Closes a panel's own window, and puts the panel back where it was in the main one.
    fn put_back(&mut self, window: window::Id) -> Task<Message> {
        let Some(index) = self.away.iter().position(|away| away.window == window) else {
            return Task::none();
        };
        let away = &mut self.away[index];
        // With other panels in it as tabs, only the one shown goes back, and the next shows.
        if !away.tabs.is_empty() {
            let (part, back) = away.tabs.remove(0);
            let shown = std::mem::replace(&mut away.part, part);
            let back = std::mem::replace(&mut away.back, back);
            dock::put_back(&mut self.dock, shown, &back);
            self.scale_factor = None;
            self.keep_layout();
            return Task::none();
        }
        let away = self.away.remove(index);
        dock::put_back(&mut self.dock, away.part, &away.back);
        if away.part == Part::Viewer {
            self.scale_factor = None;
        }
        self.keep_layout();
        window::close(window)
    }

    /// Remembers how the panels were sized and arranged, for next time.
    fn keep_layout(&mut self) {
        self.settings.layout = settings::Layout {
            media_width: Some(self.media_width),
            details_width: Some(self.details_width),
            timeline_share: self.timeline_share,
            // As if every panel were docked: the last taken out goes back first.
            dock: Some(dock::to_value(
                &self.dock,
                (self.hidden.iter().rev().map(|(side, back)| (side.part(), back)))
                    .chain(self.away.iter().rev().flat_map(|away| {
                        let tabs = away.tabs.iter().rev().map(|(part, back)| (*part, back));
                        tabs.chain(std::iter::once((away.part, &away.back)))
                    })),
            )),
            away: Some(serde_json::Value::Array(
                self.away
                    .iter()
                    .filter(|away| !away.visiting)
                    .map(|away| {
                        serde_json::json!({
                            "part": away.part.key(),
                            "tabs": away.tabs.iter().map(|(part, _)| part.key()).collect::<Vec<_>>(),
                            "placement": away.placement.map(|placement| placement.value()),
                            "full_screen": away.full_screen,
                        })
                    })
                    .collect(),
            )),
            hidden: (self.hidden.iter())
                .map(|(side, _)| side.part().key().to_string())
                .collect(),
        };
        self.settings.save_layout();
    }

    /// The timeline panel's height in a window `window_height` tall: room for every track and
    /// one more, but no less than it always had and no more than a share of the window.
    fn panel_height(&self, window_height: f32) -> f32 {
        let lanes = self.history.timeline().tracks().len() + 1;
        let wanted = RULER_HEIGHT + LANE_GAP + lanes as f32 * (LANE_HEIGHT + LANE_GAP);
        wanted.min(window_height * PANEL_SHARE).max(PANEL_HEIGHT)
    }

    /// What the path in the header needs at the least: the project shown, after "...".
    fn path_least_width(&self) -> f32 {
        let own = project_name(self.project_path.as_deref(), self.history.timeline());
        if self.parents.is_empty() {
            return text_width(&own);
        }
        text_width(&own) + button_width("...") + PATH_SEPARATOR_WIDTH
    }

    /// Where the project shown sits, in `room` logical pixels: the projects stepped out of,
    /// each a button back, and its own name. When they do not all fit, "..." stands in for
    /// those that do not; it names them and goes back to the nearest of them.
    fn project_path_bar(&self, room: f32) -> Element<'_, Message> {
        let mut bar = row![].spacing(PATH_SPACING).align_y(Center);
        let name =
            |parent: &Parent| project_name(parent.path.as_deref(), parent.history.timeline());
        let names: Vec<String> = self.parents.iter().map(name).collect();
        let own = project_name(self.project_path.as_deref(), self.history.timeline());
        let hidden = path_hidden(&names, &own, room);
        for (level, parent) in self.parents.iter().enumerate() {
            if hidden.contains(&level) {
                if level + 1 == hidden.end {
                    let names: Vec<String> =
                        self.parents[hidden.clone()].iter().map(name).collect();
                    let more = button(ui_text("..."))
                        .style(theme::quiet)
                        .on_press(Message::StepOut(level));
                    bar = bar.push(hint(more, names.join(" > "))).push(ui_text(">"));
                }
                continue;
            }
            bar = bar
                .push(
                    button(ui_text(name(parent)))
                        .style(theme::quiet)
                        .on_press(Message::StepOut(level)),
                )
                .push(ui_text(">"));
        }
        bar.push(ui_text(own).wrapping(text::Wrapping::None)).into()
    }

    /// Picking several clips by tapping them, for when Ctrl-click is not at hand.
    fn select_control(&self) -> Option<Control<'_, Message>> {
        if self.history.timeline().duration() == 0 {
            return None;
        }
        let (style, ink, about, entry): (fn(&Theme, button::Status) -> button::Style, _, _, _) =
            if self.selecting {
                (
                    theme::on,
                    theme::on_accent(),
                    "Selecting: tap clips to add or remove them; tap here to stop",
                    "Stop selecting",
                )
            } else {
                (
                    theme::quiet,
                    theme::TEXT,
                    "Select several: tap clips to pick them (or Ctrl-click them)",
                    "Select several",
                )
            };
        let toggle = icon_button(Icon::Select, ink)
            .style(style)
            .on_press(Message::SelectToggled);
        let control = Control::new(hint(toggle, about), ICON_BUTTON_WIDTH);
        Some(control.or_in_menu(7, entry, Some(Message::SelectToggled)))
    }

    /// What to do with unsaved changes before leaving them: the files they are in, and the
    /// ways on.
    fn leave_dialog(&self, leave: Leave) -> Element<'_, Message> {
        let title = match leave {
            Leave::New => "Save changes before starting a new project?",
            Leave::Open | Leave::Recent | Leave::Autosave => "Save changes before opening another project?",
            Leave::Close => "Save changes before closing?",
        };
        let names: Vec<String> = self
            .unsaved()
            .iter()
            .rev()
            .map(|(level, timeline)| project_name(self.level_path(*level), timeline))
            .collect();
        let about = match names.as_slice() {
            [] => String::new(),
            [name] => format!("{name} has changes that are not saved."),
            [names @ .., last] => {
                format!("{} and {last} have changes that are not saved.", names.join(", "))
            }
        };
        let busy = self.leave_saving;
        let card = column![
            ui_text(title).size(theme::text_size(DIALOG_TITLE_SIZE)).font(theme::display_font()),
            ui_text(about).font(theme::small_font()),
            row![
                button(theme::display("Save"))
                    .style(theme::primary)
                    .on_press_maybe((!busy).then_some(Message::LeaveSave)),
                button(theme::display("Don't save"))
                    .style(theme::danger)
                    .on_press_maybe((!busy).then_some(Message::LeaveDiscard)),
                space().width(Fill),
                button(theme::display("Cancel"))
                    .style(theme::normal)
                    .on_press_maybe((!busy).then_some(Message::LeaveCancel)),
            ]
            .spacing(12),
        ]
        .spacing(16);
        container(card)
            .padding(20)
            .width(DIALOG_WIDTH)
            .style(theme::card)
            .into()
    }

    /// Offers what a cannotcut that did not end well left unsaved.
    fn recover_dialog(&self) -> Element<'_, Message> {
        let mut card = column![
            ui_text("Go on with unsaved work?")
                .size(theme::text_size(DIALOG_TITLE_SIZE))
                .font(theme::display_font()),
            ui_text("cannotcut did not close as it should last time. This was kept:").font(theme::small_font()),
        ]
        .spacing(16);
        for kept in &self.recovered {
            card = card.push(
                row![
                    one_line(format!("{}, from {}", kept.name, kept.when())).width(Fill),
                    button(theme::display("Open"))
                        .style(theme::primary)
                        .on_press(Message::RecoverChosen(kept.file.clone())),
                ]
                .spacing(12)
                .align_y(Center),
            );
        }
        let without = button(theme::display("Not now")).style(theme::normal).on_press(Message::RecoverDismissed);
        let later = ui_text("Later it is under Open autosave... in the menu.")
            .size(theme::text_size(STATUS_TEXT_SIZE))
            .font(theme::small_font())
            .color(theme::TEXT_DIM);
        container(card.push(row![later, space().width(Fill), without].spacing(12).align_y(Center)))
            .padding(20)
            .width(DIALOG_WIDTH)
            .style(theme::card)
            .into()
    }

    /// A way into the selected clip's project, for when double-clicking is not at hand.
    fn step_inside_control(&self) -> Option<Control<'_, Message>> {
        let clip = self.sole_clip().filter(|clip| {
            let found = self.history.timeline().clip(*clip);
            found.is_some_and(|(_, clip, _)| clip.media.project.is_some())
        })?;
        let open = Message::StepInside(clip);
        Some(tool_control(
            Icon::StepInside,
            "Step inside the clip's project",
            "Step inside",
            Some(open),
            8,
        ))
    }

    /// Making the selected clips into a compound clip, while any are selected.
    fn compound_control(&self) -> Option<Control<'_, Message>> {
        if self.selected.is_empty() {
            return None;
        }
        Some(tool_control(
            Icon::Compound,
            "Compound: make the selected clips one clip",
            "Compound",
            Some(Message::CompoundOpened),
            8,
        ))
    }

    /// The two ways to keep a compound clip, the linked file first.
    fn compound_dialog(&self) -> Element<'_, Message> {
        let title = match self.selected.len() {
            1 => "Compound clip of 1 clip".to_string(),
            count => format!("Compound clip of {count} clips"),
        };
        let choice = |name: &'static str, about: &'static str, keep: Keep| {
            let about = ui_text(about).size(theme::text_size(STATUS_TEXT_SIZE)).font(theme::small_font());
            button(column![theme::display(name), about].spacing(2))
                .width(Fill)
                .padding([8, 12])
                .style(theme::normal)
                .on_press(Message::CompoundKept(keep))
        };
        let card = column![
            ui_text(title).size(theme::text_size(DIALOG_TITLE_SIZE)).font(theme::display_font()),
            choice(
                "Linked file",
                "An .otio of its own; changes show wherever it is used",
                Keep::Linked
            ),
            choice(
                "Inside this project",
                "Kept in this project's file, for this clip alone",
                Keep::Inside
            ),
            button(theme::display("Cancel"))
                .on_press(Message::CompoundClosed)
                .style(theme::normal),
        ]
        .spacing(12);
        container(card)
            .padding(20)
            .width(DIALOG_WIDTH)
            .style(theme::card)
            .into()
    }

    /// The export choices: how large and how good, what that makes, and the way on.
    fn export_dialog(&self) -> Element<'_, Message> {
        let options = self.settings.export;
        let timeline = self.history.timeline();
        let rate = timeline.rate();
        let source = timeline.canvas().or_else(|| {
            let (target, _) = self.film_source()?;
            self.picture_sizes.get(&target).copied()
        });
        let about = match source {
            Some(source) => {
                let (width, height) = options.resolution.film_size(source);
                let bytes = options.estimated_bytes(source, rate, timeline.duration());
                let fps = if rate.den == 1 {
                    rate.num.to_string()
                } else {
                    format!("{:.2}", rate.as_f64())
                };
                format!(
                    "{width}x{height} at {fps} fps, up to about {:.0} MB",
                    (bytes as f64 / BYTES_PER_MEGABYTE).ceil()
                )
            }
            None => "Working out the size".to_string(),
        };
        let choice = |label: &'static str, list: Element<'static, Message>| {
            row![ui_text(label).font(theme::small_font()).width(DIALOG_LABEL_WIDTH), list]
                .spacing(12)
                .align_y(Center)
        };
        let card = column![
            ui_text("Export").size(theme::text_size(DIALOG_TITLE_SIZE)).font(theme::display_font()),
            choice(
                "Resolution",
                pick_list(
                    &Resolution::CHOICES[..],
                    Some(options.resolution),
                    Message::ExportResolution
                )
                .font(theme::body_font())
                .text_size(theme::default_text_size())
                .into()
            ),
            choice(
                "Quality",
                pick_list(&Quality::CHOICES[..], Some(options.quality), Message::ExportQuality)
                    .font(theme::body_font())
                    .text_size(theme::default_text_size())
                    .into()
            ),
            ui_text(about).size(theme::text_size(STATUS_TEXT_SIZE)).font(theme::small_font()),
            self.film_loudness(),
            row![
                button(theme::display("Cancel"))
                    .on_press(Message::ExportClosed)
                    .style(theme::normal),
                button(theme::display("Export"))
                    .style(theme::primary)
                    .on_press(Message::ExportRequested),
            ]
            .spacing(12),
        ]
        .spacing(16);
        container(card)
            .padding(20)
            .width(DIALOG_WIDTH)
            .style(theme::card)
            .into()
    }

    /// Export, or how the export under way is getting on and a way to stop it.
    fn export_control(&self) -> Control<'_, Message> {
        let Some(exporting) = &self.exporting else {
            let has_clips = self.history.timeline().duration() > 0;
            let export = has_clips.then_some(Message::ExportOpened);
            let ink = if has_clips { theme::on_accent() } else { theme::TEXT_DIM };
            let full = button(labelled(Icon::Export, "Export", ink))
                .style(theme::primary)
                .on_press_maybe(export.clone());
            let compact = icon_button(Icon::Export, ink)
                .style(theme::primary)
                .on_press_maybe(export.clone());
            return Control::new(full, labelled_width("Export"))
                .compact(hint_below(compact, "Export"), ICON_BUTTON_WIDTH)
                .or_in_menu(5, "Export", export);
        };
        let share = exporting.done as f32 / exporting.total.max(1) as f32;
        let elapsed = exporting.started.elapsed().as_secs_f64();
        let left = match exporting.done {
            0 => String::new(),
            done => {
                let rest = (exporting.total - done) as f64 * elapsed / done as f64;
                format!(", {rest:.0} s left")
            }
        };
        let encoder = exporting
            .encoder
            .map_or(String::new(), |encoder| format!(" with {encoder}"));
        let words = format!("Exporting {:.0}%{left}{encoder}", share * 100.0);
        let cancel = || button(theme::display("Cancel export")).on_press(Message::ExportCancelled);
        let bar = |length: f32| {
            progress_bar(0.0..=1.0, share)
                .length(length)
                .girth(EXPORT_BAR_HEIGHT)
        };
        let full_width = button_width("Cancel export")
            + EXPORT_BAR_WIDTH
            + text_width(&words)
            + 2.0 * EXPORT_SPACING;
        let compact_width =
            button_width("Cancel export") + EXPORT_BAR_COMPACT_WIDTH + EXPORT_SPACING;
        Control::new(
            row![cancel(), bar(EXPORT_BAR_WIDTH), one_line(words.clone())]
                .spacing(EXPORT_SPACING)
                .align_y(Center),
            full_width,
        )
        .compact(
            hint(
                row![cancel(), bar(EXPORT_BAR_COMPACT_WIDTH)]
                    .spacing(EXPORT_SPACING)
                    .align_y(Center),
                words,
            ),
            compact_width,
        )
    }

    /// Buttons beside each lane of the timeline panel, lined up with it: whether its clips
    /// keep together, whether its sound is heard, and whether its pictures are seen.
    /// Over and under them, buttons for a new track there; before them, the handles tracks are
    /// moved by. Scrolled `down` as the lanes are, out of the `most` they can be; the lanes go
    /// on for `reach` from the column's left edge.
    fn track_headers(&self, height: f32, down: f32, most: f32, reach: f32) -> Element<'_, Message> {
        let new_track = |under: bool, about: &'static str| {
            let face = container(icons::icon(Icon::Import, 14.0, theme::TEXT)).center_x(Fill).center_y(Fill);
            let add = button(face)
                .padding(0)
                .style(theme::hollow)
                .width(TRACK_BUTTONS_WIDTH - 8.0)
                .height(NEW_TRACK_HEIGHT - 6.0)
                .on_press(Message::AddTrack(under));
            container(hint(add, about)).center_x(TRACK_BUTTONS_WIDTH).center_y(NEW_TRACK_HEIGHT)
        };
        let tracks = self.preview.as_ref().map_or(self.history.timeline(), |preview| &preview.timeline).tracks();
        let tracks_there = tracks.len();
        // The top of the stack is the top lane.
        let buttons = tracks.enumerate().rev().map(|(index, track)| {
            let (magnet_style, magnet_ink, magnet_about): (
                fn(&Theme, button::Status) -> button::Style,
                _,
                _,
            ) = if track.magnetic {
                (
                    theme::on,
                    theme::on_accent(),
                    "Magnetic: clips keep together, gaps close. Tap to place clips freely",
                )
            } else {
                (
                    theme::quiet,
                    theme::TEXT_DIM,
                    "Free: clips go where they are put. Tap to make the track magnetic",
                )
            };
            let magnet = icon_button(Icon::Magnetic, magnet_ink)
                .on_press(Message::ToggleMagnetic(index))
                .style(magnet_style);
            let (which, about, style): (_, _, fn(&Theme, button::Status) -> button::Style) =
                if track.muted {
                    (Icon::Muted, "Muted: tap to hear the track, hold for its volume", theme::danger)
                } else {
                    (Icon::Mute, "Mute the track. Hold for its volume", theme::quiet)
                };
            let changed = track.volume != 1.0;
            let ink = match (track.muted, changed) {
                (true, _) => theme::ON_DANGER,
                (false, true) => theme::accent(),
                (false, false) => theme::TEXT,
            };
            let toggle = icon_button(which, ink)
                .on_press(Message::ToggleMute(index))
                .style(style);
            // Only a video track has pictures; the room is kept, so the buttons line up.
            let eye: Element<'_, Message> = if track.kind == TrackKind::Video {
                let (which, ink, about, style): (_, _, _, fn(&Theme, button::Status) -> button::Style) =
                    if track.is_seen() {
                        (Icon::Seen, theme::TEXT, "Hide the track", theme::quiet)
                    } else {
                        (Icon::Hidden, theme::ON_DANGER, "Hidden: tap to show the track", theme::danger)
                    };
                let eye = icon_button(which, ink).on_press(Message::ToggleHidden(index)).style(style);
                hint(eye, about)
            } else {
                iced::widget::space().width(ICON_BUTTON_WIDTH).into()
            };
            // The last one stays: there would be nowhere to put anything.
            let remove = icon_button(Icon::Delete, theme::TEXT_DIM)
                .on_press_maybe((tracks_there > 1).then_some(Message::RemoveTrack(index)))
                .style(theme::quiet_danger);
            let remove_about = if tracks_there > 1 {
                "Delete the track and everything on it"
            } else {
                "The only track cannot be deleted"
            };
            let buttons = container(
                row![hint(magnet, magnet_about), hold_menu(hint(toggle, about), track_volume(index, track.volume, self.number_draft.as_ref())), eye, hint(remove, remove_about)]
                    .spacing(HEADER_SPACING)
                    .align_y(Center),
            )
            .center_x(Fill)
            .center_y(LANE_HEIGHT);
            context_menu(buttons, self.track_menu(index))
        });
        let under = new_track(true, "New track below the others").into();
        let column = Column::with_children(buttons.chain([under]))
            .spacing(LANE_GAP)
            .padding(iced::Padding {
                top: LANE_GAP,
                ..iced::Padding::ZERO
            });
        // Cut off beside the ruler's bottom, as the lanes are.
        let lanes = (height - RULER_HEIGHT).max(0.0);
        let headers = column![
            container(new_track(false, "New track on top")).center_y(RULER_HEIGHT),
            lane_bar::Scrolled::new(column, down, TRACK_BUTTONS_WIDTH, lanes),
        ]
        .width(TRACK_BUTTONS_WIDTH);
        let tracks = self.history.timeline().tracks().len();
        let grips = iced::widget::canvas(lane_bar::TrackGrips { tracks, scrolled: down, most, reach })
            .width(lane_bar::TRACK_GRIP_WIDTH)
            .height(height);
        let headers = row![grips, headers];
        // The wheel over the buttons goes up and down through the tracks.
        iced::widget::mouse_area(headers)
            .on_scroll(move |delta| Message::TracksWheel(delta, most))
            .into()
    }

    /// What the viewer's title says: what went wrong, or what the playhead is on.
    fn headline(&self) -> String {
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        let source = self
            .sources
            .iter()
            .find(|source| {
                let top = self.layers.last().and_then(|layer| layer.generation);
                Some(source.generation) == top
            });
        match source {
            Some(Source {
                name,
                info: Some(info),
                ..
            }) => format!(
                "{name}   {} {}x{} at {} fps, {}",
                info.codec,
                info.width,
                info.height,
                (f64::from(info.frame_rate.num) / f64::from(info.frame_rate.den.max(1))).round(),
                match info.hardware {
                    Some(decoder) => format!("{decoder} decode"),
                    None => "software decode".to_string(),
                }
            ),
            Some(source) => format!("Opening {}", source.name),
            None => String::new(),
        }
    }

    fn readout(&self) -> String {
        let milliseconds = |latency: Option<Duration>| match latency {
            Some(latency) => format!("{} ms", latency.as_millis()),
            None => "...".to_string(),
        };
        let mut parts = vec![
            // The toolbar gives the time; the frame number is for looking things up.
            format!("frame {} of {}", self.playhead, self.last_frame()),
            format!("first {}", milliseconds(self.latency.first_picture)),
            format!("exact {}", milliseconds(self.latency.exact)),
        ];
        if let Some(shown) = self.top_shown() {
            if !shown.exact {
                parts.push("keyframe".to_string());
            }
            parts.push(if shown.hardware { "GPU decode" } else { "CPU decode" }.to_string());
        }
        let path = match self.viewer {
            Some(ViewerPath::Shader) => "shader viewer",
            Some(ViewerPath::Cpu) => "CPU viewer",
            None => "viewer",
        };
        match self.top_shown() {
            Some(Shown {
                size: (width, height),
                ..
            }) => parts.push(format!("{path} {width}x{height}")),
            None => parts.push(path.to_string()),
        }
        if self.layers.len() > 1 {
            parts.push(format!("{} layers", self.layers.len()));
        }
        if let Some(stats) = self.play_stats.filter(|stats| !stats.stepping.is_zero()) {
            parts.push(format!(
                "played {:.0} fps, longest gap {} ms",
                f64::from(stats.steps) / stats.stepping.as_secs_f64(),
                stats.longest_gap.as_millis()
            ));
        }
        parts.push(match self.sound.status() {
            SoundStatus::Ready { device, rate, .. } => {
                let delay = match self.output_delay() {
                    Some(delay) => format!(", {delay} ms late"),
                    None => String::new(),
                };
                let output = format!("sound {device} {} kHz{delay}", rate / 1000);
                match self.sound.problem() {
                    Some(problem) => format!("{output}: {problem}"),
                    None => output,
                }
            }
            SoundStatus::Starting => "sound starting".to_string(),
            SoundStatus::Unavailable(why) => format!("no sound: {why}"),
        });
        parts.push(match self.smoothness {
            Some(smoothness) => format!(
                "UI {:.0} fps, longest gap {} ms",
                smoothness.fps,
                smoothness.longest_gap.as_millis()
            ),
            None => "UI idle".to_string(),
        });
        parts.push(format!("{} open", self.sources.len()));
        if let Some(memory_mb) = self.memory_mb {
            parts.push(format!("{memory_mb} MB"));
        }
        parts.join("   ")
    }
}

/// The edit that gives `clip` `transform`, `offset` frames into it: see `App::transform_edit`.
fn transform_edit_on(clip: &cannotcut_timeline::Clip, offset: i64, transform: Transform) -> Option<Edit> {
    let now = clip.transform_at(offset);
    let at = clip.source_at(offset);
    let (mut own, mut keyframes) = (clip.transform, clip.keyframes.clone());
    for property in Property::ALL {
        let value = property.of(&transform);
        if value == property.of(&now) {
            continue;
        }
        if keyframes.is_keyed(property) {
            keyframes.put(property, at, value);
        } else {
            property.set(&mut own, value);
        }
    }
    Some(placement_edit(clip.id, "Transform", own, keyframes))
}

/// The edit that gives `clip` `style`, `offset` frames into it: see `App::style_edit`.
fn style_edit_on(clip: &cannotcut_timeline::Clip, offset: i64, style: Style) -> Option<Edit> {
    let now = clip.style_at(offset);
    let at = clip.source_at(offset);
    let mut own = style;
    for property in StyleProperty::ALL {
        property.set(&mut own, property.of(&clip.style));
    }
    let mut keyframes = clip.style_keys.clone();
    for property in StyleProperty::ALL {
        let value = property.of(&style);
        if value == property.of(&now) {
            continue;
        }
        if keyframes.is_keyed(property) {
            keyframes.put(property, at, value);
        } else {
            property.set(&mut own, value);
        }
    }
    Some(Edit::SetStyle {
        clip: clip.id,
        style: own,
        keyframes,
    })
}

/// The edit that gives `clip` `animation`, `offset` frames into it: see `App::animation_edit`.
fn animation_edit_on(clip: &cannotcut_timeline::Clip, offset: i64, animation: TextAnimation) -> Option<Edit> {
    clip.media.title.as_ref()?;
    let now = clip.animation_at(offset);
    let at = clip.source_at(offset);
    let mut own = animation;
    let mut keyframes = clip.animation_keys.clone();
    for property in TEXT_PROPERTIES {
        let (Some(mut made), Some(was)) = (own.get(property.slot), clip.animation.get(property.slot)) else {
            continue;
        };
        // The clip's own numbers, unless changed below.
        property.field.set(&mut made, property.field.of(&was));
        own.set(property.slot, Some(made));
    }
    for property in TEXT_PROPERTIES {
        let Some(wanted) = animation.get(property.slot) else {
            // An animator taken away takes its keyframes with it.
            keyframes.clear(property);
            continue;
        };
        let value = property.field.of(&wanted);
        let unchanged = now
            .get(property.slot)
            .is_some_and(|now| property.field.of(&now) == value);
        if unchanged && clip.animation.get(property.slot).is_some() {
            continue;
        }
        if keyframes.is_keyed(property) {
            keyframes.put(property, at, value);
        } else if let Some(mut made) = own.get(property.slot) {
            property.field.set(&mut made, value);
            own.set(property.slot, Some(made));
        }
    }
    Some(Edit::SetAnimation {
        clip: clip.id,
        animation: own,
        keyframes,
    })
}

/// The edit that gives `clip` `grade`, `offset` frames into it: see `App::grade_edit`.
fn grade_edit_on(clip: &cannotcut_timeline::Clip, offset: i64, grade: cannotcut_timeline::Grade) -> Option<Edit> {
    let now = clip.grade_at(offset);
    let at = clip.source_at(offset);
    let mut own = grade;
    for property in cannotcut_timeline::GRADE_PROPERTIES {
        let setting = property.setting();
        own = setting.set(&own, setting.get(&clip.grade));
    }
    let mut keyframes = clip.grade_keys.clone();
    for property in cannotcut_timeline::GRADE_PROPERTIES {
        let setting = property.setting();
        let value = setting.get(&grade);
        if value == setting.get(&now) {
            continue;
        }
        if keyframes.is_keyed(property) {
            keyframes.put(property, at, value);
        } else {
            own = setting.set(&own, value);
        }
    }
    Some(Edit::Many {
        label: "Colour",
        edits: vec![
            Edit::SetGrade {
                clip: clip.id,
                grade: own,
            },
            Edit::SetGradeKeys {
                clip: clip.id,
                keyframes,
            },
        ],
    })
}

/// One edit giving a clip its own transform and keyframes.
fn placement_edit(clip: ClipId, label: &'static str, transform: Transform, keyframes: Keyframes) -> Edit {
    Edit::Many {
        label,
        edits: vec![
            Edit::SetTransform { clip, transform },
            Edit::SetKeyframes { clip, keyframes },
        ],
    }
}

/// A control with a word on what it does, shown while the pointer rests on it: for buttons
/// that carry a sign instead of a name.
fn hint<'a>(
    control: impl Into<Element<'a, Message>>,
    words: impl text::IntoFragment<'a>,
) -> Element<'a, Message> {
    hint_at(control, words, tooltip::Position::Top)
}

/// The same, with the word under the control: for the bar along the window's top.
fn hint_below<'a>(
    control: impl Into<Element<'a, Message>>,
    words: impl text::IntoFragment<'a>,
) -> Element<'a, Message> {
    hint_at(control, words, tooltip::Position::Bottom)
}

fn hint_at<'a>(
    control: impl Into<Element<'a, Message>>,
    words: impl text::IntoFragment<'a>,
    position: tooltip::Position,
) -> Element<'a, Message> {
    tooltip(
        control,
        container(ui_text(words).size(theme::text_size(STATUS_TEXT_SIZE)).font(theme::small_font()))
            .padding(6)
            .style(theme::card),
        position,
    )
    .gap(4)
    .into()
}

/// Which of the projects stepped out of (`names`, outermost first) the path in the header
/// leaves to "...", so that it fits in `room` with `own`, the name of the project shown. As
/// many of the nearest as fit are shown, and the outermost, which tells which film this is,
/// while there is room for it too.
fn path_hidden(names: &[String], own: &str, room: f32) -> std::ops::Range<usize> {
    let words = text_width;
    let step = |name: &str| button_width(name) + PATH_SEPARATOR_WIDTH;
    let more = step("...");
    let width = |hidden: &std::ops::Range<usize>| {
        let shown: f32 = (0..names.len())
            .filter(|level| !hidden.contains(level))
            .map(|level| step(&names[level]))
            .sum();
        let more = if hidden.is_empty() { 0.0 } else { more };
        shown + more + words(own)
    };
    let levels = names.len();
    // Everything; then the outermost with fewer and fewer of the nearest; then the nearest
    // alone. The last way is taken even if it does not fit.
    let with_outermost = (0..levels.saturating_sub(1)).rev().map(|nearest| 1..levels - nearest);
    let without = (0..levels).rev().map(|nearest| 0..levels - nearest);
    std::iter::once(0..0)
        .chain(with_outermost.filter(|hidden| !hidden.is_empty()))
        .chain(without)
        .find(|hidden| width(hidden) <= room)
        .unwrap_or(0..levels)
}

/// The button that opens a row's menu of the controls with no room in it, or closes it.
fn more_button<'a>(bar: Bar, open: Option<Bar>) -> Element<'a, Message> {
    if open == Some(bar) {
        // No word on it while open: it would cover the menu.
        return icon_button(Icon::More, theme::on_accent())
            .style(theme::on)
            .on_press(Message::MoreClosed)
            .into();
    }
    hint(
        icon_button(Icon::More, theme::TEXT)
            .style(theme::quiet)
            .on_press(Message::MoreOpened(bar)),
        "More",
    )
}

/// A row's menu: its controls with no room in the row, one under another; those that can do
/// nothing right now greyed out.
fn more_menu<'a>(entries: Vec<(String, Option<Message>)>) -> Element<'a, Message> {
    let entries = entries.into_iter().map(|(words, does)| {
        button(ui_text(words))
            .width(Fill)
            .style(theme::quiet)
            .on_press_maybe(does.map(|does| Message::FromMenu(Box::new(does))))
            .into()
    });
    container(Column::with_children(entries).spacing(2))
        .padding(6)
        .width(MENU_WIDTH)
        .style(theme::card)
        .into()
}

/// How loud a whole track is, shown once its mute button was held: a slider, its value, and
/// the way back to as it was.
fn track_volume<'a>(
    track: usize,
    volume: f32,
    draft: Option<&(number_box::NumberKey, String)>,
) -> Element<'a, Message> {
    let to = move |volume| Message::TrackVolumeChanged(track, volume);
    let slider = iced::widget::slider(0.0..=MAX_TRACK_VOLUME, volume.min(MAX_TRACK_VOLUME), to)
        .default(1.0_f32)
        .step(0.01_f32)
        .width(TRACK_VOLUME_WIDTH)
        .on_release(Message::TrackVolumeReleased);
    let shown = format!("{:.0}%", volume * 100.0);
    let number = number_box::number_box(number_box::NumberKey::TrackVolume(track), shown, draft, 52.0);
    let row = row![icons::icon(Icon::Mute, 16.0, theme::TEXT_DIM), slider, number].spacing(8).align_y(Center);
    container(row).padding([8, 10]).style(theme::card).into()
}

/// Stands in for a control that is not on show; rows leave no gap for it.
fn nothing<'a>() -> Element<'a, Message> {
    Element::from(None::<Element<'a, Message>>)
}

/// Text that is cut off instead of wrapped when it runs out of room. The rows around the viewer
/// must keep their height whatever they say: a row that grows squeezes the viewer, and the
/// picture with it.
fn one_line<'a>(content: String) -> container::Container<'a, Message> {
    container(ui_text(content).wrapping(text::Wrapping::None)).clip(true)
}

/// Opens a file dialog made by `pick`, owned by the app's window so that Windows puts it on
/// the screen the window is on (without an owner it comes up where the last one was), and
/// hands what it chose to `done`.
fn ask<T, F>(
    window: window::Id,
    pick: impl FnOnce(rfd::AsyncFileDialog) -> F + Send + 'static,
    done: fn(T) -> Message,
) -> Task<Message>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let mut pick = Some(pick);
    window::run(window, |window| rfd::AsyncFileDialog::new().set_parent(window))
        .then(move |dialog| match pick.take() {
            Some(pick) => Task::perform(pick(dialog), done),
            None => Task::none(),
        })
}

async fn pick_project(dialog: rfd::AsyncFileDialog) -> Option<PathBuf> {
    dialog
        .set_title("Open a project")
        .add_filter("Project", &[PROJECT_EXTENSION])
        .pick_file()
        .await
        .map(|file| file.path().to_path_buf())
}

async fn pick_film_path(dialog: rfd::AsyncFileDialog, name: String) -> Option<PathBuf> {
    let chosen = dialog
        .set_title("Export a film")
        .add_filter("Film", &[FILM_EXTENSION])
        .set_file_name(format!("{name}.{FILM_EXTENSION}"))
        .save_file()
        .await?;
    Some(chosen.path().with_extension(FILM_EXTENSION))
}

async fn pick_save_path(dialog: rfd::AsyncFileDialog, name: String) -> Option<PathBuf> {
    let chosen = dialog
        .set_title("Save the project")
        .add_filter("Project", &[PROJECT_EXTENSION])
        .set_file_name(format!("{name}.{PROJECT_EXTENSION}"))
        .save_file()
        .await?;
    Some(chosen.path().with_extension(PROJECT_EXTENSION))
}

async fn pick_compound_path(
    dialog: rfd::AsyncFileDialog,
    name: String,
    folder: Option<PathBuf>,
) -> Option<PathBuf> {
    let mut dialog = dialog
        .set_title("Save the compound clip as a project of its own")
        .add_filter("Project", &[PROJECT_EXTENSION])
        .set_file_name(format!("{name}.{PROJECT_EXTENSION}"));
    if let Some(folder) = folder {
        dialog = dialog.set_directory(folder);
    }
    let chosen = dialog.save_file().await?;
    Some(chosen.path().with_extension(PROJECT_EXTENSION))
}

async fn load_project(path: PathBuf) -> Result<(PathBuf, Timeline), String> {
    match Timeline::load(&path) {
        Ok(timeline) => Ok((path, timeline)),
        Err(error) => Err(error.to_string()),
    }
}

/// Picks one file to play instead of `old`, starting in the folder that is in.
async fn pick_replacement(
    dialog: rfd::AsyncFileDialog,
    old: Option<PathBuf>,
    sound: bool,
) -> Option<PathBuf> {
    let old_name = old.as_deref().map(file_name).unwrap_or_default();
    let mut dialog = dialog.set_title(format!("Replace {old_name}"));
    if sound {
        dialog = dialog.add_filter("Sound", SOUND_EXTENSIONS);
    } else {
        let every = [VIDEO_EXTENSIONS, PHOTO_EXTENSIONS, &[PROJECT_EXTENSION]].concat();
        dialog = dialog.add_filter("Video, photo or project", &every);
    }
    dialog = dialog.add_filter("All files", &["*"]);
    if let Some(folder) = old.as_deref().and_then(Path::parent).filter(|folder| folder.is_dir()) {
        dialog = dialog.set_directory(folder);
    }
    Some(dialog.pick_file().await?.path().to_path_buf())
}

async fn pick_clips(dialog: rfd::AsyncFileDialog) -> Vec<PathBuf> {
    let every = [VIDEO_EXTENSIONS, PHOTO_EXTENSIONS, SOUND_EXTENSIONS, &[PROJECT_EXTENSION]].concat();
    dialog
        .set_title("Import videos, photos, sound or projects")
        .add_filter("Video, photo, sound or project", &every)
        .add_filter("Video", VIDEO_EXTENSIONS)
        .add_filter("Photo", PHOTO_EXTENSIONS)
        .add_filter("Sound", SOUND_EXTENSIONS)
        .add_filter("Project", &[PROJECT_EXTENSION])
        .add_filter("All files", &["*"])
        .pick_files()
        .await
        .unwrap_or_default()
        .iter()
        .map(|file| file.path().to_path_buf())
        .collect()
}

/// What a project is called on the path in the header: its file's name, or the name in it
/// while it has no file.
fn project_name(path: Option<&Path>, timeline: &Timeline) -> String {
    match path.and_then(Path::file_stem) {
        Some(stem) => stem.to_string_lossy().into_owned(),
        None if timeline.name.is_empty() => "Untitled".to_string(),
        None => timeline.name.clone(),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into())
}

/// What open media files, their picture sizes and decoders are known by: the full path. Two
/// nested projects can each have an `a.mp4` of their own, so names in a project do not do.
fn file_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Non-drop-frame timecode.
fn timecode(frame: i64, rate: Rate) -> String {
    let base = timecode_base(rate);
    let seconds = frame / base;
    format!(
        "{:02}:{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        frame % base
    )
}

/// Held by a test while it opens the graphics driver: some drivers lock up for good when several
/// threads do so at once.
#[cfg(test)]
fn alone_on_the_gpu() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_only_put_where_the_one_it_replaces_still_is() {
        let rate = Rate::new(30, 1);
        let asset = |path: &str| Asset::new(Arc::new(TimelineMedia::from_path(Path::new(path), rate, 90)), false);
        let (old, new) = (asset("/a.mp4"), asset("/b.mp4"));
        let mut timeline = Timeline::new("test", rate);
        let edit = timeline.append_asset(&old).unwrap();
        timeline.apply(&edit).unwrap();
        let clip = timeline.clips_of(&old.media)[0];
        let one = Replacing { clip: Some(clip), media: old.media.clone(), sound: false };
        let everywhere = Replacing { clip: None, ..one.clone() };
        for replacing in [&one, &everywhere] {
            let mut timeline = timeline.clone();
            let edit = replacing.edit(&timeline, &new).unwrap();
            timeline.apply(&edit).unwrap();
            assert_eq!(timeline.clips_of(&new.media), [clip]);
            // The clip has the same number but plays something else now.
            assert_eq!(replacing.edit(&timeline, &new), None);
        }
    }

    #[test]
    fn the_path_keeps_the_nearest_projects_and_the_outermost_while_it_can() {
        let names: Vec<String> = ["film", "deep2", "L3", "deep4", "L5"].map(String::from).into();
        assert_eq!(path_hidden(&names, "deep6", 1000.0), 0..0);
        // Narrower and narrower: the middle goes first, then more of it, then the outermost,
        // and last the nearest.
        let all = path_hidden(&names, "deep6", 1000.0);
        let mut last = all;
        let mut seen = Vec::new();
        for room in (0..500).rev() {
            let hidden = path_hidden(&names, "deep6", room as f32);
            if hidden != last {
                seen.push(hidden.clone());
                last = hidden;
            }
        }
        assert_eq!(seen, [1..2, 1..3, 1..4, 1..5, 0..4, 0..5]);
    }
}

/// An angle in degrees as -180 to 180.
fn wrap_degrees(angle: f32) -> f32 {
    (angle + 180.0).rem_euclid(360.0) - 180.0
}

/// Lists the faces installed on this computer, on a thread of its own: looking through them
/// takes a moment, which titles drawn later then need not.
fn list_fonts() -> Task<Message> {
    let (sender, listed) = oneshot::channel();
    let started = std::thread::Builder::new()
        .name("cannotcut-fonts".to_string())
        .spawn(move || {
            let _ = sender.send(cannotcut_export::installed_fonts().to_vec());
        });
    if started.is_err() {
        return Task::none();
    }
    Task::perform(async move { listed.await.unwrap_or_default() }, Message::FontsListed)
}
