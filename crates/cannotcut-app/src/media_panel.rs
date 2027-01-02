//! The Media tab: what the project has at hand, as a list, as a table with what is known of
//! each file, or as a grid of pictures; in the order chosen. How it is shown is kept in the
//! settings. Media can be sorted into folders, which are the project's own: files stay where
//! they are on disk.
//!
//! What a file's folder says of it (its size, when it was created) and the pictures for the grid
//! are read in the background, once for each file.

use std::path::{Path, PathBuf};
use std::time::Duration;

use cannotcut_media::{Event, Options, Output, Pixels, Scrubber};
use cannotcut_timeline::{FOLDER_SEPARATOR, is_in_folder, parent_folder};
use iced::widget::{Row, column, scrollable, stack, text_input};

use super::*;

/// The size of words in the panel, about that of the clips' names on the timeline; what is
/// listed is zoomed from there, the bar over it is not.
const TEXT_SIZE: f32 = 13.0;
const ENTRY_ICON: f32 = 16.0;
const SMALL_ICON: f32 = 15.0;
const SMALL_PADDING: f32 = 4.0;
/// How far the panel zooms, 1 being as it starts, and how far a press of a button does.
pub const ZOOMS: std::ops::RangeInclusive<f32> = 0.6..=2.0;
const ZOOM_STEP: f32 = 0.1;
const ZOOM_SLIDER: f32 = 60.0;
const SMALL_BUTTON: f32 = SMALL_ICON + 2.0 * SMALL_PADDING;
const ENTRY_PADDING: [f32; 2] = [3.0, 6.0];
const GAP: f32 = 6.0;
const PADDING: f32 = 12.0;
/// The columns of the table after the name, the first to go last when there is no room, and as
/// long as what is in each gets.
const COLUMNS: [(SortBy, &str); 4] = [
    (SortBy::Created, "28 Mar 2026"),
    (SortBy::Format, "WEBM"),
    (SortBy::Size, "888 MB"),
    (SortBy::Length, "00:00:00:00"),
];
/// The least left to the names in the table.
const LEAST_NAME: f32 = 110.0;
/// How wide a picture in the grid is, not zoomed, and the most room left between two.
const TILE: f32 = 100.0;
const MOST_GAP: f32 = 24.0;
/// What the grid's pictures are read at, twice as big as they are mostly shown.
const PICTURE_SIZE: (u32, u32) = (384, 216);
const PICTURE_WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum MediaView {
    #[default]
    List,
    Details,
    Grid,
}

impl MediaView {
    const ALL: [Self; 3] = [Self::List, Self::Details, Self::Grid];

    pub fn key(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Details => "details",
            Self::Grid => "grid",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|view| view.key() == key)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SortBy {
    /// The order they were imported in.
    #[default]
    Added,
    Name,
    Created,
    Format,
    Size,
    Length,
}

impl SortBy {
    const ALL: [Self; 6] =
        [Self::Added, Self::Name, Self::Created, Self::Format, Self::Size, Self::Length];

    pub fn key(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Name => "name",
            Self::Created => "created",
            Self::Format => "format",
            Self::Size => "size",
            Self::Length => "length",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|by| by.key() == key)
    }
}

impl std::fmt::Display for SortBy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Added => "As added",
            Self::Name => "Name",
            Self::Created => "Created",
            Self::Format => "Format",
            Self::Size => "Size",
            Self::Length => "Length",
        })
    }
}

/// The box a folder's name is typed in.
const NAME_BOX: &str = "folder-name";
/// The most files taken from a folder dropped on the window, and how deep it is looked into.
const MOST_FILES: usize = 2000;
const DEEPEST: usize = 12;

/// Something done with folders. Each is known by its path in the panel.
#[derive(Clone, Debug)]
pub enum FolderAction {
    Open(String),
    /// Makes one in the folder shown, to be named at once.
    New,
    Remove(String),
    /// Starts giving it a name.
    Name(String),
    Typed(String),
    /// The name is finished.
    Named,
    /// Media being dragged came over it, or left it.
    Over(String),
    Left(String),
}

/// How the Media tab shows what it has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaLook {
    pub view: MediaView,
    pub sort: SortBy,
    pub descending: bool,
    /// How large what is listed is, within [`ZOOMS`].
    pub zoom: f32,
}

impl Default for MediaLook {
    fn default() -> Self {
        Self {
            view: MediaView::default(),
            sort: SortBy::default(),
            descending: false,
            zoom: 1.0,
        }
    }
}

impl MediaLook {
    /// How much larger words and icons are. In the grid the pictures take most of the zoom, so
    /// that more of the names still fits under them.
    fn text_zoom(self) -> f32 {
        if self.view == MediaView::Grid { self.zoom.sqrt() } else { self.zoom }
    }

    /// Where the zoom is along its slider, from 0 to 1: not zoomed is the middle.
    fn zoom_place(self) -> f32 {
        let (least, most) = ZOOMS.into_inner();
        match self.zoom {
            zoom if zoom < 1.0 => 0.5 * (zoom - least) / (1.0 - least),
            zoom => 0.5 + 0.5 * (zoom - 1.0) / (most - 1.0),
        }
    }

    fn zoom_at(place: f32) -> f32 {
        let (least, most) = ZOOMS.into_inner();
        match place * 2.0 {
            half if half < 1.0 => least + (1.0 - least) * half,
            half => 1.0 + (most - 1.0) * (half - 1.0),
        }
    }

    /// The size of what is listed.
    fn text(self) -> f32 {
        TEXT_SIZE * self.text_zoom()
    }

    fn icon(self) -> f32 {
        ENTRY_ICON * self.text_zoom()
    }

    /// The width of a picture in the grid, in a panel `width` wide, and the room between two:
    /// what is left over in a row goes there.
    fn tile(self, width: f32) -> (f32, f32) {
        let wide = (TILE * self.zoom.powf(1.5)).min(width).floor();
        let across = ((width + GAP) / (wide + GAP)).floor().max(1.0);
        let gap = if across > 1.0 { (width - across * wide) / (across - 1.0) } else { GAP };
        (wide, gap.clamp(GAP, MOST_GAP).floor())
    }
}

/// What the folder a file is in says of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FileFacts {
    size: u64,
    created: Option<SystemTime>,
}

/// What is known of the project's media files, by their paths. None is one asked for that has
/// not come yet, or could not be read.
#[derive(Default)]
pub struct MediaFacts {
    files: HashMap<PathBuf, Option<FileFacts>>,
    pictures: HashMap<PathBuf, Option<image::Handle>>,
    /// A picture is being read: one at a time, so that scrubbing keeps the decoder to itself.
    reading: bool,
}

/// One entry of the panel.
struct Entry {
    asset: Asset,
    /// The clips that play it.
    clips: Vec<ClipId>,
    /// Its place among the project's assets; none for media only clips have.
    index: Option<usize>,
    path: Option<PathBuf>,
    name: String,
    /// Its file's ending, in capitals.
    format: String,
    facts: Option<FileFacts>,
}

impl Entry {
    fn seconds(&self) -> f64 {
        let media = &self.asset.media;
        media.available.map_or(0.0, |available| available.duration as f64 / media.rate.as_f64())
    }

    fn length(&self) -> String {
        let media = &self.asset.media;
        media.available.map_or(String::new(), |available| timecode(available.duration, media.rate))
    }

    fn column(&self, by: SortBy) -> String {
        match by {
            SortBy::Created => {
                self.facts.and_then(|facts| facts.created).map_or(String::new(), date)
            }
            SortBy::Format => self.format.clone(),
            SortBy::Size => self.facts.map_or(String::new(), |facts| size(facts.size)),
            SortBy::Length => self.length(),
            SortBy::Added | SortBy::Name => String::new(),
        }
    }
}

/// Puts the entries in order. What is not known of a file puts it last either way, and equal
/// ones stay in the order they were added.
fn sort(entries: &mut [Entry], look: MediaLook) {
    use std::cmp::Ordering;
    let turned = |order: Ordering| if look.descending { order.reverse() } else { order };
    fn known<T: PartialOrd>(
        a: Option<T>,
        b: Option<T>,
        turned: impl Fn(Ordering) -> Ordering,
    ) -> Ordering {
        match (a, b) {
            (Some(a), Some(b)) => turned(a.partial_cmp(&b).unwrap_or(Ordering::Equal)),
            (a, b) => b.is_some().cmp(&a.is_some()),
        }
    }
    match look.sort {
        SortBy::Added if look.descending => entries.reverse(),
        SortBy::Added => {}
        SortBy::Name => entries.sort_by(|a, b| {
            turned(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }),
        SortBy::Created => entries.sort_by(|a, b| {
            let created = |entry: &Entry| entry.facts.and_then(|facts| facts.created);
            known(created(a), created(b), turned)
        }),
        SortBy::Format => entries.sort_by(|a, b| {
            let format = |entry: &Entry| (!entry.format.is_empty()).then(|| entry.format.clone());
            known(format(a), format(b), turned)
        }),
        SortBy::Size => entries.sort_by(|a, b| {
            known(a.facts.map(|facts| facts.size), b.facts.map(|facts| facts.size), turned)
        }),
        SortBy::Length => entries.sort_by(|a, b| turned(a.seconds().total_cmp(&b.seconds()))),
    }
}

fn size(bytes: u64) -> String {
    let bytes = bytes as f64;
    for (unit, name) in [(1e9, "GB"), (1e6, "MB"), (1e3, "KB")] {
        if bytes >= unit {
            let number = bytes / unit;
            return if number < 10.0 { format!("{number:.1} {name}") } else { format!("{number:.0} {name}") };
        }
    }
    format!("{bytes:.0} B")
}

/// A day as people write it: 6 Dec 2026.
fn date(at: SystemTime) -> String {
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (year, month, day) = local_day(at);
    format!("{day} {} {year}", MONTHS[(month as usize).clamp(1, 12) - 1])
}

/// The year, month and day it was at `at` where this computer is.
fn local_day(at: SystemTime) -> (i64, u32, u32) {
    let ([year, month, day], _) = local_time(at);
    (year, month as u32, day as u32)
}

/// The same, with the hour, minute and second.
#[cfg(windows)]
pub fn local_time(at: SystemTime) -> ([i64; 3], [u32; 3]) {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTimeFields([u16; 8]);
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToSystemTime(file: *const u64, system: *mut SystemTimeFields) -> i32;
        fn SystemTimeToTzSpecificLocalTime(
            zone: *const std::ffi::c_void,
            universal: *const SystemTimeFields,
            local: *mut SystemTimeFields,
        ) -> i32;
    }
    /// From 1601, where Windows counts from, to 1970, in seconds.
    const TO_1970: u64 = 11_644_473_600;
    let since = at.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let file = (since.as_secs() + TO_1970) * 10_000_000;
    let (mut universal, mut local) = (SystemTimeFields::default(), SystemTimeFields::default());
    // SAFETY: both only read the first pointer given and write the last, which are ours; no zone
    // means the computer's own.
    let read = unsafe {
        FileTimeToSystemTime(&file, &mut universal) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &universal, &mut local) != 0
    };
    match read {
        true => ([0, 1, 3].map(|at| i64::from(local.0[at])), [4, 5, 6].map(|at| u32::from(local.0[at]))),
        false => universal_time(since.as_secs()),
    }
}

#[cfg(not(windows))]
pub fn local_time(at: SystemTime) -> ([i64; 3], [u32; 3]) {
    universal_time(at.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs())
}

fn universal_time(seconds: u64) -> ([i64; 3], [u32; 3]) {
    let (year, month, day) = day_of(seconds);
    let clock = (seconds % 86_400) as u32;
    ([year, i64::from(month), i64::from(day)], [clock / 3600, clock / 60 % 60, clock % 60])
}

/// The year, month and day `seconds` after 1970 began, in universal time.
fn day_of(seconds: u64) -> (i64, u32, u32) {
    // Counted in years from March, so that a leap day comes last, in spans of 400 years.
    let days = (seconds / 86_400) as i64 + 719_468;
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let in_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * in_year + 2) / 153;
    let day = in_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    (year + era * 400 + i64::from(month <= 2), month as u32, day as u32)
}

/// A picture from `frame` of a video, small.
fn picture(path: &Path, frame: u64) -> Option<image::Handle> {
    let (sender, events) = std::sync::mpsc::channel();
    let options = Options {
        output: Output::Rgba,
        max_preview: PICTURE_SIZE,
        cache_bytes: 1024 * 1024,
        ..Options::default()
    };
    let mut scrubber = Scrubber::open(path, options, move |event| {
        let _ = sender.send(event);
    })
    .ok()?;
    scrubber.request(frame);
    loop {
        match events.recv_timeout(PICTURE_WAIT).ok()? {
            Event::Picture(picture) if picture.exact => {
                let Pixels::Rgba(pixels) = picture.pixels else {
                    return None;
                };
                return Some(image::Handle::from_rgba(picture.width, picture.height, pixels));
            }
            Event::Failed(_) => return None,
            _ => {}
        }
    }
}

fn words<'a>(words: impl text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    ui_text(words).size(theme::text_size(TEXT_SIZE)).wrapping(text::Wrapping::None)
}

fn dim_words<'a>(content: impl text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    words(content).font(theme::small_font()).color(theme::TEXT_DIM)
}

fn small_button<'a>(which: Icon, ink: Color) -> motion::Button<'a, Message> {
    button(icons::icon(which, SMALL_ICON, ink)).padding(SMALL_PADDING).style(theme::quiet)
}

/// The media files in `folder` on disk, each with the panel's folder for it: one named as
/// `folder` is, in `into`, with its own folders in it.
fn files_in(folder: &Path, into: &str, depth: usize, found: &mut Vec<(PathBuf, String)>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy();
    let into = inside(into, &name);
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name().to_string_lossy().to_lowercase());
    let mut folders = Vec::new();
    for entry in entries {
        // Links to elsewhere are neither, so a loop of them is not followed.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let known = [VIDEO_EXTENSIONS, PHOTO_EXTENSIONS, SOUND_EXTENSIONS, &[PROJECT_EXTENSION]];
        if kind.is_dir() {
            folders.push(path);
        } else if known.concat().contains(&ending.as_str()) && found.len() < MOST_FILES {
            found.push((path, into.clone()));
        }
    }
    for path in folders.into_iter().filter(|_| depth < DEEPEST) {
        files_in(&path, &into, depth + 1, found);
    }
}

/// The path of the folder `name` in `folder`. A name has no separators of its own.
fn inside(folder: &str, name: &str) -> String {
    let name = name.replace([FOLDER_SEPARATOR, '\\'], "-");
    if folder.is_empty() { name } else { format!("{folder}{FOLDER_SEPARATOR}{name}") }
}

fn folder_name(path: &str) -> &str {
    path.rsplit(FOLDER_SEPARATOR).next().unwrap_or(path)
}

/// A quiet button with the accent colour behind it, this strongly.
fn lit(strength: Option<f32>) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = theme::quiet(theme, status);
        if let Some(a) = strength {
            style.background = Some(Color { a, ..theme::accent() }.into());
        }
        style
    }
}

impl App {
    /// The folder the panel shows: the one opened, or what is left of the way to it.
    fn shown_folder(&self) -> &str {
        let folders = self.history.timeline().folders();
        let mut path = self.media_folder.as_str();
        while !path.is_empty() && !folders.iter().any(|folder| folder == path) {
            path = parent_folder(path);
        }
        path
    }

    /// Imports files into the folder shown; for folders among them, all the media in each, off
    /// the UI thread.
    pub(super) fn add_files(&mut self, paths: Vec<PathBuf>) -> Task<Message> {
        let folder = self.shown_folder().to_string();
        let (folders, files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| path.is_dir());
        self.adding.extend(files.into_iter().map(|path| Adding {
            path,
            folder: folder.clone(),
            placed: false,
        }));
        if folders.is_empty() {
            return self.add_next();
        }
        let (sender, read) = oneshot::channel();
        let _ = std::thread::Builder::new().name("cannotcut-folders".to_string()).spawn(move || {
            let mut found = Vec::new();
            for path in folders {
                files_in(&path, &folder, 0, &mut found);
            }
            let _ = sender.send(found);
        });
        let found = Task::perform(async move { read.await.unwrap_or_default() }, Message::FilesFound);
        Task::batch([found, self.add_next()])
    }

    /// Changes the project's folders or what is in them, which no clip notices.
    fn sort_media(&mut self, edit: &Edit) -> bool {
        self.typing = None;
        match self.history.apply(edit) {
            Ok(_) => self.notice = None,
            Err(ref error) => self.notice = Some(error.to_string()),
        }
        self.notice.is_none()
    }

    pub(super) fn folder_action(&mut self, action: FolderAction) -> Task<Message> {
        match action {
            FolderAction::Typed(name) => {
                if let Some((_, typed)) = &mut self.folder_naming {
                    *typed = name;
                }
            }
            FolderAction::Named => self.name_folder(),
            FolderAction::Over(path) => self.folder_over = Some(path),
            FolderAction::Left(path) => {
                if self.folder_over.as_ref() == Some(&path) {
                    self.folder_over = None;
                }
            }
            FolderAction::Open(path) => {
                self.name_folder();
                self.media_folder = path;
                self.media_picked.clear();
                self.folder_over = None;
            }
            FolderAction::Remove(path) => {
                self.folder_naming = None;
                self.sort_media(&Edit::RemoveFolder { path });
            }
            FolderAction::Name(path) => {
                self.name_folder();
                return self.start_naming(path);
            }
            FolderAction::New => {
                self.name_folder();
                let shown = self.shown_folder().to_string();
                let taken: Vec<String> =
                    self.history.timeline().folders().iter().map(|path| path.to_lowercase()).collect();
                let path = (1..)
                    .map(|number| match number {
                        1 => inside(&shown, "New folder"),
                        _ => inside(&shown, &format!("New folder {number}")),
                    })
                    .find(|path| !taken.contains(&path.to_lowercase()))
                    .expect("there are names left");
                if self.sort_media(&Edit::AddFolder { path: path.clone() }) {
                    return self.start_naming(path);
                }
            }
        }
        Task::none()
    }

    fn start_naming(&mut self, path: String) -> Task<Message> {
        let name = folder_name(&path).to_string();
        self.folder_naming = Some((path, name));
        iced::widget::operation::focus(NAME_BOX)
            .chain(iced::widget::operation::select_all(NAME_BOX))
    }

    /// Gives the folder being named the name typed, if there is one and it is another.
    pub(super) fn name_folder(&mut self) {
        let Some((from, name)) = self.folder_naming.take() else {
            return;
        };
        let to = inside(parent_folder(&from), name.trim());
        if !name.trim().is_empty() && to != from {
            self.sort_media(&Edit::RenameFolder { from, to });
        }
    }

    /// Puts the media being dragged in `folder`: all that is picked, if it is among that.
    pub(super) fn drop_in_folder(&mut self, folder: String) {
        let Some(drag) = self.asset_drag.take() else {
            return;
        };
        let Carried::Media(grabbed) = &drag.what else {
            return;
        };
        let assets: Vec<Asset> = self.dragged_media(grabbed);
        if assets.iter().any(|asset| asset.media.is_inside()) {
            self.notice = Some("a compound clip kept in the project stays out of folders".to_string());
            return;
        }
        let moved = assets.iter().any(|asset| asset.folder != folder);
        if moved && self.sort_media(&Edit::MoveAssets { assets, folder }) {
            self.media_picked.clear();
        }
    }

    fn dragged_media(&self, grabbed: &Asset) -> Vec<Asset> {
        match self.media_picked.iter().any(|picked| picked.is_same(&grabbed.media)) {
            true => self.media_picked.clone(),
            false => vec![grabbed.clone()],
        }
    }

    /// What the label by the pointer says: the media's name, or over a folder how many go in.
    pub(super) fn dragged_words(&self, grabbed: &Asset) -> String {
        match self.dragged_media(grabbed).len() {
            count if count > 1 && self.folder_over.is_some() => format!("{count} items"),
            _ => self.media_name(&grabbed.media),
        }
    }

    /// Picks media besides what is picked: with Ctrl this one, or lets it go; with Shift all up
    /// to it, as they are shown.
    pub(super) fn pick_media(&mut self, asset: Asset) {
        self.asset_clicked = None;
        if self.modifiers.shift() {
            let shown: Vec<Asset> = self.media_entries().into_iter().map(|entry| entry.asset).collect();
            let place = |wanted: &Asset| shown.iter().position(|asset| asset.is_same(&wanted.media));
            let from = self.media_picked.first().and_then(place);
            if let (Some(from), Some(to)) = (from, place(&asset)) {
                // The first stays first: where the next Shift-click counts from.
                let mut range = shown[from.min(to)..=from.max(to)].to_vec();
                if to < from {
                    range.reverse();
                }
                self.media_picked = range;
                return;
            }
        }
        match self.media_picked.iter().position(|picked| picked.is_same(&asset.media)) {
            Some(index) => drop(self.media_picked.remove(index)),
            None => self.media_picked.push(asset),
        }
    }

    /// `element` as a place to drop media in: the folder `path`.
    fn folder_target<'a>(&self, element: Element<'a, Message>, path: &str) -> Element<'a, Message> {
        mouse_area(element)
            .on_enter(Message::Folder(FolderAction::Over(path.to_string())))
            .on_exit(Message::Folder(FolderAction::Left(path.to_string())))
            .into()
    }

    /// How a folder is lit while media is dragged over it.
    fn drop_light(&self, path: &str) -> Option<f32> {
        let dragging = self.asset_drag.as_ref().is_some_and(|drag| drag.moving && !drag.dropped);
        (dragging && self.folder_over.as_deref() == Some(path)).then_some(0.45)
    }

    /// The way from the top to the folder shown; none at the top. Each is opened by pressing it,
    /// and takes media dropped on it.
    fn folder_path(&self) -> Option<Element<'_, Message>> {
        let shown = self.shown_folder();
        if shown.is_empty() {
            return None;
        }
        let ends = shown.match_indices(FOLDER_SEPARATOR).map(|(at, _)| at).chain([shown.len()]);
        let mut way = row![].spacing(2).align_y(Center);
        for path in std::iter::once("").chain(ends.map(|end| &shown[..end])) {
            let name = if path.is_empty() { "Media" } else { folder_name(path) };
            let ink = if path == shown { theme::TEXT } else { theme::TEXT_DIM };
            if !path.is_empty() {
                way = way.push(icons::icon(Icon::Next, TEXT_SIZE, theme::TEXT_DIM));
            }
            let crumb = button(words(name.to_string()).color(ink))
                .padding(ENTRY_PADDING)
                .style(lit(self.drop_light(path)))
                .on_press(Message::Folder(FolderAction::Open(path.to_string())));
            way = way.push(self.folder_target(crumb.into(), path));
        }
        Some(way.wrap().into())
    }

    /// The folders in the one shown, by name; the other way round when names go so.
    fn folders_shown(&self) -> Vec<&str> {
        let shown = self.shown_folder();
        let folders = self.history.timeline().folders();
        let mut inner: Vec<&str> =
            folders.iter().map(String::as_str).filter(|path| parent_folder(path) == shown).collect();
        inner.sort_by_key(|path| path.to_lowercase());
        let look = self.settings.media_look;
        if look.sort == SortBy::Name && look.descending {
            inner.reverse();
        }
        inner
    }

    /// A folder's name, or the box to type it in while it is being named.
    fn folder_label(&self, path: &str) -> Element<'_, Message> {
        let size = theme::text_size(self.settings.media_look.text());
        match &self.folder_naming {
            Some((naming, typed)) if naming == path => text_input("Name", typed)
                .id(NAME_BOX)
                .font(theme::body_font())
                .size(size)
                .padding([1, 4])
                .on_input(|name| Message::Folder(FolderAction::Typed(name)))
                .on_submit(Message::Folder(FolderAction::Named))
                .into(),
            _ => container(words(folder_name(path).to_string()).size(size)).width(Fill).clip(true).into(),
        }
    }

    fn folder_count(&self, path: &str) -> String {
        let assets = self.history.timeline().assets();
        match assets.iter().filter(|asset| is_in_folder(&asset.folder, path)).count() {
            0 => "Empty".to_string(),
            1 => "1 item".to_string(),
            count => format!("{count} items"),
        }
    }

    /// The buttons to rename a folder and to take it away.
    fn folder_buttons<'a>(&self, path: &str) -> Row<'a, Message> {
        let act = |which, action| small_button(which, theme::TEXT_DIM).on_press(Message::Folder(action));
        row![
            hint(act(Icon::Rename, FolderAction::Name(path.to_string())), "Rename"),
            hint(
                act(Icon::Delete, FolderAction::Remove(path.to_string())),
                "Remove the folder; what is in it stays in the project",
            ),
        ]
    }

    /// Folders as rows, over the list and the table.
    fn folder_rows(&self) -> Element<'_, Message> {
        let look = self.settings.media_look;
        let rows = self.folders_shown().into_iter().map(|path| {
            let content = row![
                icons::icon(Icon::Project, look.icon(), theme::accent()),
                self.folder_label(path),
                dim_words(self.folder_count(path)).size(theme::text_size(look.text())),
            ]
            .spacing(GAP)
            .align_y(Center);
            let open = button(content)
                .padding(ENTRY_PADDING)
                .width(Fill)
                .style(lit(self.drop_light(path)))
                .on_press(Message::Folder(FolderAction::Open(path.to_string())));
            let row = row![open, self.folder_buttons(path)].align_y(Center);
            self.folder_target(row.into(), path)
        });
        Column::with_children(rows).spacing(1).into()
    }

    /// Whether media is picked, to light it.
    fn picked_light(&self, asset: &Asset) -> Option<f32> {
        self.media_picked.iter().any(|picked| picked.is_same(&asset.media)).then_some(0.22)
    }

    /// What has been imported, and whatever else clips play, each once, in the order chosen:
    /// that in the folder shown.
    fn media_entries(&self) -> Vec<Entry> {
        let timeline = self.history.timeline();
        let mut media: Vec<(Asset, Vec<ClipId>)> =
            timeline.assets().iter().map(|asset| (asset.clone(), Vec::new())).collect();
        let imported = media.len();
        for track in timeline.tracks() {
            // Words are no media file.
            for (_, clip) in track.clips().filter(|(_, clip)| clip.media.title.is_none()) {
                match media.iter_mut().find(|seen| seen.0.is_same(&clip.media)) {
                    Some((_, clips)) => clips.push(clip.id),
                    None => {
                        let sound = track.kind == TrackKind::Audio;
                        media.push((Asset::new(clip.media.clone(), sound), vec![clip.id]));
                    }
                }
            }
        }
        let folder = self.project_folder.clone().unwrap_or_default();
        let shown = self.shown_folder();
        let mut entries: Vec<Entry> = media
            .into_iter()
            .enumerate()
            .filter(|(_, (asset, _))| asset.folder == shown)
            .map(|(index, (asset, clips))| {
                let path = asset.media.path().map(|path| folder.join(path));
                let ending = path.as_deref().and_then(Path::extension);
                Entry {
                    name: self.media_name(&asset.media),
                    format: ending.unwrap_or_default().to_string_lossy().to_uppercase(),
                    facts: path.as_ref().and_then(|path| *self.media_facts.files.get(path)?),
                    index: (index < imported).then_some(index),
                    path,
                    asset,
                    clips,
                }
            })
            .collect();
        sort(&mut entries, self.settings.media_look);
        entries
    }

    /// Reads what is not known yet of the media files shown: what their folders say of them,
    /// and for the grid a picture of each video, one at a time.
    pub(super) fn look_into_media(&mut self) -> Task<Message> {
        if self.playback.is_some() {
            return Task::none();
        }
        let entries = self.media_entries();
        let mut tasks = Vec::new();
        let new: Vec<PathBuf> = (entries.iter())
            .filter_map(|entry| entry.path.clone())
            .filter(|path| !self.media_facts.files.contains_key(path))
            .collect();
        if !new.is_empty() {
            self.media_facts.files.extend(new.iter().map(|path| (path.clone(), None)));
            let (sender, read) = oneshot::channel();
            let _ = std::thread::Builder::new().name("cannotcut-facts".to_string()).spawn(move || {
                let facts = new.into_iter().filter_map(|path| {
                    let known = std::fs::metadata(&path).ok()?;
                    let created = known.created().or_else(|_| known.modified()).ok();
                    Some((path, FileFacts { size: known.len(), created }))
                });
                let _ = sender.send(facts.collect());
            });
            tasks.push(Task::perform(async move { read.await.unwrap_or_default() }, Message::FactsRead));
        }
        let look = self.settings.media_look;
        if look.view == MediaView::Grid && !self.media_facts.reading {
            let next = entries.iter().find(|entry| {
                let pictured = !entry.asset.sound && !entry.asset.media.is_project();
                let known = |path| self.media_facts.pictures.contains_key(path);
                pictured && entry.path.as_ref().is_some_and(|path| !known(path))
            });
            if let Some(entry) = next
                && let Some(path) = entry.path.clone()
            {
                // A little way in: films often start on black.
                let media = &entry.asset.media;
                let frames = media.available.map_or(0, |available| available.duration);
                let frame = (frames / 10).min((media.rate.as_f64() * 3.0) as i64).max(0) as u64;
                self.media_facts.pictures.insert(path.clone(), None);
                self.media_facts.reading = true;
                let (sender, read) = oneshot::channel();
                let file = path.clone();
                let _ = std::thread::Builder::new()
                    .name("cannotcut-picture".to_string())
                    .spawn(move || {
                        let _ = sender.send(picture(&file, frame));
                    });
                tasks.push(Task::perform(async move { read.await.ok().flatten() }, move |picture| {
                    Message::MediaPictured(path.clone(), picture)
                }));
            }
        }
        Task::batch(tasks)
    }

    pub(super) fn facts_read(&mut self, facts: Vec<(PathBuf, FileFacts)>) {
        self.media_facts.files.extend(facts.into_iter().map(|(path, facts)| (path, Some(facts))));
    }

    pub(super) fn media_pictured(&mut self, path: PathBuf, picture: Option<image::Handle>) {
        self.media_facts.reading = false;
        self.media_facts.pictures.insert(path, picture);
    }

    /// Forgets what is known of a file, which may have been written anew since.
    pub(super) fn forget_file(&mut self, path: &Path) {
        self.media_facts.files.remove(path);
        self.media_facts.pictures.remove(path);
    }

    /// The Media tab. Dragged onto the timeline, or double-clicked, media is put there; pressing
    /// it selects the clips that use it.
    pub(super) fn media_list(&self) -> Element<'_, Message> {
        let look = self.settings.media_look;
        let import = button(labelled(Icon::Import, "Import", theme::on_accent()))
            .style(theme::primary)
            .on_press(Message::AddRequested);
        let order = if look.descending { Icon::Descending } else { Icon::Ascending };
        let order_words = if look.descending { "Descending" } else { "Ascending" };
        let mut views = row![].spacing(2);
        for view in MediaView::ALL {
            let (which, about) = match view {
                MediaView::List => (Icon::List, "List"),
                MediaView::Details => (Icon::Table, "Details: created, format, size and length"),
                MediaView::Grid => (Icon::Grid, "Grid"),
            };
            let ink = if view == look.view { theme::accent() } else { theme::TEXT_DIM };
            let choose = Message::MediaLookChosen(MediaLook { view, ..look });
            views = views.push(hint(small_button(which, ink).on_press(choose), about));
        }
        let sorting = row![
            pick_list(SortBy::ALL, Some(look.sort), move |sort| {
                Message::MediaLookChosen(MediaLook { sort, ..look })
            })
            .font(theme::body_font())
            .text_size(theme::text_size(TEXT_SIZE))
            .padding([3, 6]),
            hint(
                small_button(order, theme::TEXT_DIM).on_press(Message::MediaLookChosen(MediaLook {
                    descending: !look.descending,
                    ..look
                })),
                order_words,
            ),
            views,
            hint(
                small_button(Icon::NewFolder, theme::TEXT_DIM)
                    .on_press(Message::Folder(FolderAction::New)),
                "New folder",
            ),
        ]
        .spacing(GAP)
        .align_y(Center);
        // On a line of their own where the panel is too narrow for all.
        let zoomed = |by: f32| {
            let zoom = (look.zoom + by).clamp(*ZOOMS.start(), *ZOOMS.end());
            Message::MediaLookChosen(MediaLook { zoom, ..look })
        };
        let zoom = row![
            hint(small_button(Icon::ZoomOut, theme::TEXT_DIM).on_press(zoomed(-ZOOM_STEP)), "Smaller"),
            panels::zoom_slider(
                ZOOM_SLIDER,
                look.zoom_place(),
                theme::PANEL,
                |place| Message::MediaZoomed(MediaLook::zoom_at(place)),
                Some(Message::MediaZoomSettled),
            ),
            hint(small_button(Icon::ZoomIn, theme::TEXT_DIM).on_press(zoomed(ZOOM_STEP)), "Larger"),
        ]
        .spacing(2)
        .align_y(Center);
        let bar = row![import, sorting, zoom].spacing(GAP).align_y(Center).wrap();
        let nothing_yet = self.media_entries().is_empty() && self.folders_shown().is_empty();
        let about = match self.shown_folder() {
            "" => "Import files, or drop them here. Then drag them onto the timeline.",
            _ => "This folder is empty. Drop files here, or drag media onto it.",
        };
        let body: Element<'_, Message> = if nothing_yet {
            ui_text(about)
                .font(theme::small_font())
                .color(theme::TEXT_DIM)
                .into()
        } else {
            responsive(move |room| {
                let entries = self.media_entries();
                // Clear of the scroll bar.
                let width = room.width - 14.0;
                let (head, list) = match look.view {
                    MediaView::List => (None, self.media_rows(entries)),
                    MediaView::Details => {
                        let (head, list) = self.media_table(entries, width);
                        (Some(head), list)
                    }
                    MediaView::Grid => (None, self.media_grid(entries, width)),
                };
                let folders = (look.view != MediaView::Grid).then(|| self.folder_rows());
                let list = column![].push(folders).push(list).spacing(1);
                let list = scrollable(container(list).width(width)).width(Fill).height(Fill);
                column![].push(head).push(list).into()
            })
            .into()
        };
        let panel = column![bar].push(self.folder_path()).push(body).spacing(PADDING).padding(PADDING).height(Fill);
        // Lit up while files are held over the window: let go, they are imported.
        let light = self.files_over.then(|| {
            container(space().width(Fill).height(Fill)).style(theme::drop_zone)
        });
        stack![panel].push(light).width(Fill).height(Fill).into()
    }

    /// The button that takes unused media out of the project; none for what is used.
    fn remove_media<'a>(&self, entry: &Entry) -> Option<Element<'a, Message>> {
        let index = entry.index.filter(|_| entry.clips.is_empty())?;
        let remove = small_button(Icon::Delete, theme::TEXT_DIM).on_press(Message::AssetRemoved(index));
        Some(hint(remove, "Remove from the project (the file stays)"))
    }

    fn media_rows(&self, entries: Vec<Entry>) -> Element<'_, Message> {
        let look = self.settings.media_look;
        let size = theme::text_size(look.text());
        let rows = entries.into_iter().map(|entry| {
            let (kind, which) = kind(&entry.asset);
            let used = match entry.clips.len() {
                0 => ", not used".to_string(),
                1 => String::new(),
                count => format!(", used {count} times"),
            };
            let about = match entry.length() {
                length if length.is_empty() => format!("{kind}{used}"),
                length => format!("{kind}, {length}{used}"),
            };
            let remove = self.remove_media(&entry);
            let light = self.picked_light(&entry.asset);
            let lines = column![
                container(words(entry.name.clone()).size(size)).clip(true),
                container(dim_words(about).size(size)).clip(true),
            ]
            .spacing(1);
            let content = row![icons::icon(which, look.icon(), theme::TEXT_DIM), lines]
                .spacing(GAP)
                .align_y(Center);
            let menu = replace_menu(&entry);
            context_menu(row![grabbed(content, entry, light).width(Fill)].push(remove).align_y(Center), menu)
        });
        Column::with_children(rows).spacing(1).into()
    }

    /// The table, `width` wide, and the row of its columns' names over it: pressing one sorts by
    /// it, and again turns the order over.
    fn media_table(
        &self,
        entries: Vec<Entry>,
        width: f32,
    ) -> (Element<'_, Message>, Element<'_, Message>) {
        let look = self.settings.media_look;
        let size = theme::text_size(look.text());
        // Reckoned as the body text is wide, at 16 pixels; the condensed font's small face, which
        // the columns are in, is narrower yet.
        let narrower = if theme::look().font == theme::UiFont::Condensed { 0.8 } else { 1.0 };
        let wide = |words: &str| text_width(words) * narrower * look.text() / 16.0;
        let taken = look.icon() + 2.0 * ENTRY_PADDING[1] + GAP + SMALL_BUTTON;
        let mut room = width - taken - LEAST_NAME * look.zoom;
        let columns: Vec<(SortBy, f32)> = COLUMNS
            .into_iter()
            .map(|(by, longest)| {
                let heading = wide(&by.to_string()) + look.text() + 2.0;
                (by, wide(longest).max(heading).ceil() + 2.0)
            })
            .take_while(|(_, wide)| {
                room -= wide + GAP;
                room >= 0.0
            })
            .collect();
        let heading = |by: SortBy| {
            let sorted = by == look.sort;
            let ink = if sorted { theme::accent() } else { theme::TEXT_DIM };
            let mut name = row![words(by.to_string()).size(size).font(theme::small_font()).color(ink)]
                .spacing(2)
                .align_y(Center);
            if sorted {
                let order = if look.descending { Icon::Descending } else { Icon::Ascending };
                name = name.push(icons::icon(order, look.text(), ink));
            }
            let descending = sorted && !look.descending;
            button(name)
                .padding([2, 0])
                .style(theme::quiet)
                .on_press(Message::MediaLookChosen(MediaLook { sort: by, descending, ..look }))
        };
        let lead = ENTRY_PADDING[1] + look.icon() + GAP;
        let mut head = row![space().width(lead), container(heading(SortBy::Name)).width(Fill)]
            .spacing(0)
            .align_y(Center);
        for (by, wide) in &columns {
            head = head.push(space().width(GAP)).push(container(heading(*by)).width(*wide).clip(true));
        }
        let head = container(head.push(space().width(ENTRY_PADDING[1] + SMALL_BUTTON))).width(width);
        let rows = entries.into_iter().map(|entry| {
            let remove = self
                .remove_media(&entry)
                .unwrap_or_else(|| space().width(SMALL_BUTTON).into());
            let (_, which) = kind(&entry.asset);
            let light = self.picked_light(&entry.asset);
            let mut content = row![
                icons::icon(which, look.icon(), theme::TEXT_DIM),
                container(words(entry.name.clone()).size(size)).width(Fill).clip(true),
            ]
            .spacing(GAP)
            .align_y(Center);
            for (by, wide) in &columns {
                content = content.push(container(dim_words(entry.column(*by)).size(size)).width(*wide).clip(true));
            }
            let menu = replace_menu(&entry);
            context_menu(row![grabbed(content, entry, light).width(Fill), remove].align_y(Center), menu)
        });
        (head.into(), Column::with_children(rows).spacing(1).into())
    }

    fn media_grid(&self, entries: Vec<Entry>, width: f32) -> Element<'_, Message> {
        let look = self.settings.media_look;
        let size = theme::text_size(look.text());
        let (wide, gap) = look.tile(width);
        let picture_wide = wide - 2.0 * SMALL_PADDING;
        let tiles = entries.into_iter().map(|entry| {
            let known = entry.path.as_ref().and_then(|path| self.media_facts.pictures.get(path));
            let shown: Element<'_, Message> = match known {
                Some(Some(picture)) => image(picture.clone())
                    .width(Fill)
                    .height(Fill)
                    .content_fit(ContentFit::Contain)
                    .into(),
                _ => center(icons::icon(kind(&entry.asset).1, 2.0 * look.icon(), theme::TEXT_DIM)).into(),
            };
            let shown = container(shown)
                .width(picture_wide)
                .height((picture_wide * 9.0 / 16.0).round())
                .style(|_| container::background(Color::BLACK));
            let remove = self.remove_media(&entry);
            let used = if entry.clips.is_empty() { theme::TEXT_DIM } else { theme::TEXT };
            let (name, length) = (entry.name.clone(), entry.length());
            let content = column![
                shown,
                container(words(name.clone()).size(size).color(used)).width(Fill).clip(true),
            ]
            .spacing(3);
            let about = if length.is_empty() { name } else { format!("{name}, {length}") };
            let light = self.picked_light(&entry.asset);
            let menu = replace_menu(&entry);
            let tile = hint(grabbed(content, entry, light).padding(SMALL_PADDING).width(wide), about);
            // On a dark ground of its own, to be seen over any picture.
            let remove = remove.map(|remove| {
                let ground = Color { a: 0.6, ..Color::BLACK };
                let remove = container(remove).style(move |_| container::background(ground));
                container(remove).align_right(Fill).padding(SMALL_PADDING)
            });
            context_menu(stack![tile].push(remove).width(wide), menu)
        });
        let folders = self.folders_shown().into_iter().map(|path| {
            let mark = center(icons::icon(Icon::Project, 2.6 * look.icon(), theme::accent()));
            let content = column![
                container(mark).width(picture_wide).height((picture_wide * 9.0 / 16.0).round()),
                self.folder_label(path),
            ]
            .spacing(3);
            let open = button(content)
                .padding(SMALL_PADDING)
                .width(wide)
                .style(lit(self.drop_light(path)))
                .on_press(Message::Folder(FolderAction::Open(path.to_string())));
            let tile = hint(open, format!("{}, {}", folder_name(path), self.folder_count(path)));
            let buttons = container(self.folder_buttons(path)).align_right(Fill).padding(SMALL_PADDING);
            self.folder_target(stack![tile, buttons].width(wide).into(), path)
        });
        Row::with_children(folders.chain(tiles)).spacing(gap).wrap().vertical_spacing(GAP).into()
    }
}

/// What right-clicking an entry offers; nothing for a compound clip, which is no file.
fn replace_menu<'a>(entry: &Entry) -> Option<Element<'a, Message>> {
    let media = &entry.asset.media;
    let replacing = Replacing { clip: None, media: media.clone(), sound: entry.asset.sound };
    (!media.is_inside() && media.target.is_some())
        .then(|| more_menu(vec![("Replace file...".to_string(), Some(Message::ReplaceAsked(replacing)))]))
}

/// What an asset is, and its icon.
fn kind(asset: &Asset) -> (&'static str, Icon) {
    if asset.media.is_inside() {
        ("Compound clip", Icon::Compound)
    } else if asset.media.is_project() {
        ("Project", Icon::Project)
    } else if asset.sound {
        ("Sound", Icon::Mute)
    } else {
        (if asset.media.is_photo() { "Photo" } else { "Video" }, Icon::MediaFile)
    }
}

/// An entry's button: pressed it selects its clips, and it is dragged onto the timeline by it.
fn grabbed<'a>(
    content: impl Into<Element<'a, Message>>,
    entry: Entry,
    light: Option<f32>,
) -> motion::Button<'a, Message> {
    button(content.into())
        .padding(ENTRY_PADDING)
        .style(lit(light))
        .on_down(Message::AssetGrabbed(entry.asset.clone()))
        .on_press(Message::AssetClicked(entry.asset, entry.clips))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, bytes: Option<u64>) -> Entry {
        let path = PathBuf::from(name);
        let media = Arc::new(TimelineMedia::from_path(&path, Rate::new(30, 1), 30));
        Entry {
            asset: Asset::new(media, false),
            clips: Vec::new(),
            index: None,
            name: name.to_string(),
            format: path.extension().unwrap_or_default().to_string_lossy().to_uppercase(),
            facts: bytes.map(|size| FileFacts {
                size,
                created: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000 - size)),
            }),
            path: Some(path),
        }
    }

    fn sorted(sort_by: SortBy, descending: bool) -> Vec<String> {
        let mut entries = vec![
            entry("beta.mp4", Some(20)),
            entry("gone.mp4", None),
            entry("Alpha.wav", Some(30)),
            entry("gamma.mov", Some(10)),
        ];
        sort(&mut entries, MediaLook { sort: sort_by, descending, ..MediaLook::default() });
        entries.into_iter().map(|entry| entry.name).collect()
    }

    #[test]
    fn media_is_sorted_either_way_with_the_unknown_last() {
        assert_eq!(sorted(SortBy::Added, true)[0], "gamma.mov");
        assert_eq!(sorted(SortBy::Name, false), ["Alpha.wav", "beta.mp4", "gamma.mov", "gone.mp4"]);
        assert_eq!(sorted(SortBy::Size, false), ["gamma.mov", "beta.mp4", "Alpha.wav", "gone.mp4"]);
        assert_eq!(sorted(SortBy::Size, true), ["Alpha.wav", "beta.mp4", "gamma.mov", "gone.mp4"]);
        assert_eq!(sorted(SortBy::Created, false), ["Alpha.wav", "beta.mp4", "gamma.mov", "gone.mp4"]);
        // Of the same format, as they were added.
        assert_eq!(sorted(SortBy::Format, false), ["gamma.mov", "beta.mp4", "gone.mp4", "Alpha.wav"]);
    }

    #[test]
    fn a_folder_on_disk_is_taken_in_with_its_folders_and_only_its_media() {
        let root = std::env::temp_dir().join(format!("cannotcut-folders-{}", std::process::id()));
        let shoot = root.join("Shoot");
        std::fs::create_dir_all(shoot.join("Day 1")).unwrap();
        for file in ["b.MP4", "a.mp3", "notes.txt", "Day 1/c.mov"] {
            std::fs::write(shoot.join(file), "").unwrap();
        }
        let mut found = Vec::new();
        files_in(&shoot, "Film", 0, &mut found);
        let _ = std::fs::remove_dir_all(&root);
        let found: Vec<(String, String)> =
            found.into_iter().map(|(path, folder)| (file_name(&path), folder)).collect();
        let expected = [("a.mp3", "Film/Shoot"), ("b.MP4", "Film/Shoot"), ("c.mov", "Film/Shoot/Day 1")];
        assert_eq!(found, expected.map(|(file, folder)| (file.to_string(), folder.to_string())));
        assert_eq!(inside("Film", "a/b"), "Film/a-b");
    }

    #[test]
    fn the_middle_of_the_zoom_slider_is_not_zoomed() {
        assert_eq!(MediaLook::zoom_at(0.5), 1.0);
        for place in [0.0, 0.2, 0.5, 0.8, 1.0] {
            let look = MediaLook { zoom: MediaLook::zoom_at(place), ..MediaLook::default() };
            assert!(ZOOMS.contains(&look.zoom));
            assert!((look.zoom_place() - place).abs() < 1e-5);
        }
    }

    #[test]
    fn pictures_grow_with_the_zoom_and_never_past_the_panel() {
        let look = |zoom| MediaLook { zoom, view: MediaView::Grid, ..MediaLook::default() };
        for width in [120.0, 236.0, 440.0, 900.0] {
            let mut before = 0.0;
            for step in 0..=14 {
                let (wide, gap) = look(0.6 + 0.1 * step as f32).tile(width);
                assert!(wide >= before && wide <= width);
                let across = ((width + gap) / (wide + gap)).floor();
                assert!(across * wide + (across - 1.0) * gap <= width);
                before = wide;
            }
        }
    }

    #[test]
    fn sizes_and_days_are_written_as_people_do() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(4_700_000), "4.7 MB");
        assert_eq!(size(1_250_000_000), "1.2 GB");
        assert_eq!(day_of(0), (1970, 1, 1));
        assert_eq!(day_of(951_782_400), (2000, 2, 29));
        assert_eq!(day_of(1_796_515_200), (2026, 12, 6));
        // Midday is the same day wherever this runs, give or take one.
        assert!(date(SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_558_400)).ends_with(" Dec 2026"));
    }
}
