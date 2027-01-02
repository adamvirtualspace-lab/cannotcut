//! What is done to the whole film from the ruler and the viewer: markers and chapters, taking
//! time out or putting some in on every track, tightening the pauses in a voice, saving a frame
//! as a picture, and giving clips parts of another's look.

use cannotcut_audio::{Heard, Looking, Pause};
use cannotcut_timeline::{Fit, Part as Look};
use iced::widget::{Row, column, operation, text_input};

use super::*;
use crate::number_box::{NumberKey, number_box};
use crate::panels::{DETAIL_TEXT_SIZE, section};
use crate::sound_tab::off_thread;

/// How far a sped-up picture may get from its sound, in frames.
const DRIFT: i64 = 20;
const NAME_BOX: &str = "film-tool-name";

/// A stretch of the timeline shown over the ruler and the lanes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub from: i64,
    pub to: i64,
    /// Whether it is to go; one that is not is only outlined. None for the range marked.
    pub goes: Option<bool>,
}

/// The numbers pauses are looked for by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseNumber {
    AtLeast,
    AtMost,
    Leave,
}

pub struct State {
    /// The range marked on the ruler.
    range: Option<(i64, i64)>,
    /// Where the ruler was right-clicked: a marker's frame, if one is there.
    pub(super) menu_at: Option<i64>,
    pub(super) asking: Option<Asking>,
    /// What "Paste look" gives, as last chosen.
    looks: Vec<Look>,
    /// Pauses are at least and at most this long, and this much of each is left, in seconds.
    pause: (f32, f32, f32),
    speed_up: bool,
    listening: bool,
    /// Pauses found, and whether each is to go; with the timeline they were found on.
    pub(super) pauses: Option<(Timeline, Vec<(Pause, bool)>)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            range: None,
            menu_at: None,
            asking: None,
            looks: vec![Look::Transform, Look::Colour, Look::Style],
            pause: (0.25, 1.0, 0.12),
            speed_up: false,
            listening: false,
            pauses: None,
        }
    }
}

/// A question asked in a dialog.
#[derive(Clone, Debug)]
pub enum Asking {
    /// The name of the marker at a frame.
    MarkerName(i64, String),
    /// How many seconds to put in at a frame.
    AddTime(i64, String),
    PasteLook,
}

#[derive(Clone, Debug)]
pub enum FilmAction {
    /// `M`: a marker at the playhead, or the name of the one there.
    MarkerKey,
    PutMarker(i64),
    NameMarker(i64),
    RemoveMarker(i64),
    Chapters,
    Ruler(i64),
    /// `I` and `O`: the range starts, or ends, at the playhead.
    RangeKey(Edge),
    Range(Option<(i64, i64)>),
    TakeOut(Fit),
    AddTimeAt(i64),
    Typed(String),
    Answered,
    Closed,
    PasteLookAsked,
    LookToggled(Look),
    PauseSet(PauseNumber, f32),
    PausesAsked,
    PausesFound(Box<(Timeline, Vec<Pause>)>),
    /// Keep a pause that was to go, or have it go again.
    BandPressed(usize),
    SpeedUpToggled,
    Tighten,
    PausesDropped,
    SaveFrame,
    FramePathChosen(Option<PathBuf>),
    CopyFrame,
    FrameDone(Result<String, String>),
}

impl From<FilmAction> for Message {
    fn from(action: FilmAction) -> Self {
        Message::Film(action)
    }
}

impl App {
    pub(super) fn film_action(&mut self, action: FilmAction) -> Task<Message> {
        match action {
            FilmAction::MarkerKey => {
                let at = self.playhead;
                let there = self.history.timeline().markers().iter().any(|marker| marker.frame == at);
                return self.film_action(if there { FilmAction::NameMarker(at) } else { FilmAction::PutMarker(at) });
            }
            FilmAction::PutMarker(frame) => return self.edit(&Edit::SetMarker { frame, name: Some(String::new()) }),
            FilmAction::NameMarker(frame) => {
                let marker = self.history.timeline().markers().into_iter().find(|marker| marker.frame == frame);
                if let Some(marker) = marker {
                    self.film_tools.asking = Some(Asking::MarkerName(frame, marker.name));
                    return Task::batch([operation::focus(NAME_BOX), operation::select_all(NAME_BOX)]);
                }
            }
            FilmAction::RemoveMarker(frame) => return self.edit(&Edit::SetMarker { frame, name: None }),
            FilmAction::Chapters => {
                self.more = None;
                let (lines, wrong) = self.history.timeline().chapters();
                self.notice = Some(if wrong.is_empty() {
                    "Chapters copied: paste them under the video".to_string()
                } else {
                    format!("Chapters copied, but YouTube will not take them: {}", wrong.join("; "))
                });
                return iced::clipboard::write(lines);
            }
            FilmAction::Ruler(frame) => {
                self.menu_clip = None;
                self.film_tools.menu_at = Some(frame);
            }
            FilmAction::RangeKey(edge) => {
                let at = self.playhead;
                let end = self.history.timeline().duration();
                let (from, to) = self.film_tools.range.unwrap_or((0, end));
                // The frame the playhead is on is in the range.
                let range = match edge {
                    Edge::Start => (at, if to > at { to } else { end }),
                    Edge::End => (if from <= at { from } else { 0 }, at + 1),
                };
                self.film_tools.range = (range.1 > range.0).then_some(range);
            }
            FilmAction::Range(range) => self.film_tools.range = range.filter(|(from, to)| to > from),
            FilmAction::TakeOut(fit) => {
                if let Some((from, to)) = self.film_tools.range {
                    let task = self.edit(&Edit::RemoveTime { ranges: vec![(from, to)], keep: Vec::new(), fit });
                    if self.notice.is_none() {
                        self.film_tools.range = None;
                        let moved = self.move_playhead(from);
                        return Task::batch([task, moved]);
                    }
                    return task;
                }
            }
            FilmAction::AddTimeAt(frame) => {
                self.film_tools.asking = Some(Asking::AddTime(frame, "1".to_string()));
                return Task::batch([operation::focus(NAME_BOX), operation::select_all(NAME_BOX)]);
            }
            FilmAction::Typed(words) => {
                if let Some(Asking::MarkerName(_, typed) | Asking::AddTime(_, typed)) = &mut self.film_tools.asking {
                    *typed = words;
                }
            }
            FilmAction::Closed => self.film_tools.asking = None,
            FilmAction::Answered => return self.film_answered(),
            FilmAction::PasteLookAsked => {
                if !self.copied.is_empty() {
                    self.film_tools.asking = Some(Asking::PasteLook);
                }
            }
            FilmAction::LookToggled(look) => {
                let looks = &mut self.film_tools.looks;
                match looks.iter().position(|chosen| *chosen == look) {
                    Some(place) => drop(looks.remove(place)),
                    None => looks.push(look),
                }
            }
            FilmAction::PauseSet(which, value) => {
                let (least, most, leave) = &mut self.film_tools.pause;
                match which {
                    PauseNumber::AtLeast => *least = value.clamp(0.05, 10.0),
                    PauseNumber::AtMost => *most = value.clamp(0.05, 60.0),
                    PauseNumber::Leave => *leave = value.clamp(0.0, 2.0),
                }
            }
            FilmAction::PausesAsked => return self.look_for_pauses(),
            FilmAction::PausesFound(found) => {
                self.film_tools.listening = false;
                let (timeline, pauses) = *found;
                if !timeline.same_as(self.history.timeline()) {
                    return Task::none();
                }
                if pauses.is_empty() {
                    self.notice = Some("There are no pauses of that length".to_string());
                }
                let pauses: Vec<(Pause, bool)> = pauses.into_iter().map(|pause| (pause, true)).collect();
                self.film_tools.pauses = (!pauses.is_empty()).then_some((timeline, pauses));
            }
            FilmAction::BandPressed(index) => {
                if let Some((_, goes)) = self.film_tools.pauses.as_mut().and_then(|(_, pauses)| pauses.get_mut(index)) {
                    *goes ^= true;
                }
            }
            FilmAction::SpeedUpToggled => self.film_tools.speed_up ^= true,
            FilmAction::Tighten => {
                let ranges = self.pauses_going();
                if !ranges.is_empty() {
                    let fit = if self.film_tools.speed_up { Fit::Speed { drift: DRIFT } } else { Fit::Cut };
                    self.film_tools.pauses = None;
                    return self.edit(&Edit::Many {
                        label: "Tighten pauses",
                        edits: vec![Edit::RemoveTime { ranges, keep: Vec::new(), fit }],
                    });
                }
            }
            FilmAction::PausesDropped => self.film_tools.pauses = None,
            FilmAction::SaveFrame => {
                if self.history.timeline().duration() == 0 {
                    return Task::none();
                }
                let name = project_name(self.project_path.as_deref(), self.history.timeline());
                let time = timecode(self.playhead, self.history.timeline().rate()).replace(':', ".");
                let pick = move |dialog| pick_picture_path(dialog, format!("{name} {time}"));
                return ask(self.main_window, pick, |path| FilmAction::FramePathChosen(path).into());
            }
            FilmAction::FramePathChosen(Some(path)) => {
                let (timeline, folder, frame) = self.frame_now();
                let work = move || {
                    let png = cannotcut_export::frame_png(&timeline, folder.as_deref(), frame)?;
                    std::fs::write(&path, png).map_err(|error| format!("{}: {error}", path.display()))?;
                    Ok(format!("Saved {}", path.display()))
                };
                return off_thread(work, |done| FilmAction::FrameDone(done).into());
            }
            FilmAction::FramePathChosen(None) => {}
            FilmAction::CopyFrame => {
                if self.history.timeline().duration() == 0 {
                    return Task::none();
                }
                let (timeline, folder, frame) = self.frame_now();
                let work = move || {
                    let (width, height, rgb) = cannotcut_export::frame_rgb(&timeline, folder.as_deref(), frame)?;
                    copy_picture(&bmp(width, height, &rgb))?;
                    Ok(format!("Copied the frame, {width} by {height}: paste it anywhere"))
                };
                return off_thread(work, |done| FilmAction::FrameDone(done).into());
            }
            FilmAction::FrameDone(done) => self.notice = Some(done.unwrap_or_else(|error| error)),
        }
        Task::none()
    }

    fn frame_now(&self) -> (Timeline, Option<PathBuf>, i64) {
        (self.history.timeline().clone(), self.project_folder.clone(), self.playhead)
    }

    fn film_answered(&mut self) -> Task<Message> {
        match self.film_tools.asking.take() {
            Some(Asking::MarkerName(frame, name)) => {
                return self.edit(&Edit::SetMarker { frame, name: Some(name.trim().to_string()) });
            }
            Some(Asking::AddTime(at, typed)) => {
                let rate = self.history.timeline().rate().as_f64();
                let frames = crate::number_box::evaluate(&typed).map(|seconds| (seconds * rate).round() as i64);
                match frames.filter(|frames| *frames > 0) {
                    Some(frames) => return self.edit(&Edit::InsertTime { at, frames, keep: Vec::new() }),
                    None => self.notice = Some("That is no length of time".to_string()),
                }
            }
            Some(Asking::PasteLook) => {
                let Some(from) = self.copied.first() else {
                    return Task::none();
                };
                let timeline = self.history.timeline();
                let onto = self.selected.iter().filter_map(|id| timeline.clip(*id));
                let looks = &self.film_tools.looks;
                let edits: Vec<Edit> =
                    onto.flat_map(|(_, clip, _)| cannotcut_timeline::paste_look(from.clip(), clip, looks)).collect();
                if edits.is_empty() {
                    self.notice = Some("There is nothing of that to give these clips".to_string());
                    return Task::none();
                }
                return self.edit(&Edit::Many { label: "Paste look", edits });
            }
            None => {}
        }
        Task::none()
    }

    fn look_for_pauses(&mut self) -> Task<Message> {
        let timeline = self.history.timeline();
        let clips: Vec<(i64, i64)> = self
            .selected
            .iter()
            .filter_map(|id| timeline.clip(*id))
            .map(|(_, clip, start)| (start, start + clip.duration))
            .collect();
        let track = self.selected.first().and_then(|id| timeline.clip(*id)).map(|(track, ..)| track);
        let (Some(track), false) = (track, self.film_tools.listening) else {
            return Task::none();
        };
        let (least, most, leave) = self.film_tools.pause;
        let looking = Looking { quieter_than: None, at_least: f64::from(least), leave: f64::from(leave) };
        let (timeline, folder) = (timeline.clone(), self.project_folder.clone());
        self.film_tools.listening = true;
        self.film_tools.pauses = None;
        let work = move || {
            let longest = (f64::from(most) * timeline.rate().as_f64()).round() as i64;
            let mut found: Vec<Pause> = Vec::new();
            for (from, to) in clips {
                let pauses = cannotcut_audio::find_pauses(&timeline, folder.clone(), Heard::Track(track), from, to, looking);
                found.extend(pauses.pauses);
            }
            found.retain(|pause| pause.remove.is_some() && pause.end - pause.start <= longest);
            found.sort_by_key(|pause| pause.start);
            Box::new((timeline, found))
        };
        off_thread(work, |found| FilmAction::PausesFound(found).into())
    }

    /// The parts of the pauses found that are to go.
    fn pauses_going(&self) -> Vec<(i64, i64)> {
        let pauses = self.film_tools.pauses.iter().flat_map(|(_, pauses)| pauses);
        pauses.filter(|(_, goes)| *goes).filter_map(|(pause, _)| pause.remove).collect()
    }

    /// Forgets what was found on a timeline that has changed since.
    pub(super) fn follow_film_tools(&mut self) {
        let stale = self.film_tools.pauses.as_ref().is_some_and(|(timeline, _)| !timeline.same_as(self.history.timeline()));
        if stale {
            self.film_tools.pauses = None;
        }
    }

    /// The film runs at another rate, one frame of it now being `times` as many.
    pub(super) fn rate_changed(&mut self, times: f64) {
        let now = |frame: i64| (frame as f64 * times).round() as i64;
        self.film_tools.range = self.film_tools.range.map(|(from, to)| (now(from), now(to))).filter(|(from, to)| to > from);
        self.film_tools.pauses = None;
    }

    /// Escape: takes away the range marked, or the pauses shown. Whether there was one.
    pub(super) fn film_marks_cleared(&mut self) -> bool {
        self.film_tools.range.take().is_some() | self.film_tools.pauses.take().is_some()
    }

    /// What the timeline shows over the ruler and the lanes.
    pub(super) fn bands(&self) -> Vec<Band> {
        let pauses = self.film_tools.pauses.iter().flat_map(|(_, pauses)| pauses);
        let mut bands: Vec<Band> = pauses
            .filter_map(|(pause, goes)| pause.remove.map(|(from, to)| Band { from, to, goes: Some(*goes) }))
            .collect();
        bands.extend(self.film_tools.range.map(|(from, to)| Band { from, to, goes: None }));
        bands
    }

    /// What right-clicking the ruler offers.
    pub(super) fn ruler_menu(&self, at: i64) -> Element<'_, Message> {
        let tell = |action: FilmAction| Some(Message::Film(action));
        let markers = self.history.timeline().markers();
        let mut entries = Vec::new();
        if markers.iter().any(|marker| marker.frame == at) {
            entries.push(("Name marker...".to_string(), tell(FilmAction::NameMarker(at))));
            entries.push(("Remove marker".to_string(), tell(FilmAction::RemoveMarker(at))));
        } else {
            entries.push(("Add marker here (M)".to_string(), tell(FilmAction::PutMarker(at))));
        }
        if !markers.is_empty() {
            entries.push(("Copy as chapters".to_string(), tell(FilmAction::Chapters)));
        }
        if self.film_tools.range.is_some() {
            entries.push(("Take out this time".to_string(), tell(FilmAction::TakeOut(Fit::Cut))));
            let faster = tell(FilmAction::TakeOut(Fit::Speed { drift: DRIFT }));
            entries.push(("Take out, speeding pictures up".to_string(), faster));
            entries.push(("Clear the range".to_string(), tell(FilmAction::Range(None))));
        }
        entries.push(("Add time here...".to_string(), tell(FilmAction::AddTimeAt(at))));
        more_menu(entries)
    }

    /// What right-clicking the picture offers.
    pub(super) fn picture_menu(&self) -> Option<Element<'_, Message>> {
        (self.history.timeline().duration() > 0).then(|| {
            more_menu(vec![
                ("Save this frame...".to_string(), Some(FilmAction::SaveFrame.into())),
                ("Copy this frame".to_string(), Some(FilmAction::CopyFrame.into())),
            ])
        })
    }

    /// The Audio tab's part for tightening the pauses in a voice.
    pub(super) fn pause_controls(&self) -> Element<'_, Message> {
        let size = theme::text_size(DETAIL_TEXT_SIZE);
        let dim = |words: String| ui_text(words).size(size).font(theme::small_font()).color(theme::TEXT_DIM);
        let (least, most, leave) = self.film_tools.pause;
        let number = |label: &'static str, key: PauseNumber, value: f32| {
            let shown = format!("{value:.2} s");
            row![dim(label.to_string()).width(Fill), number_box(NumberKey::Pause(key), shown, self.number_draft.as_ref(), 60.0)]
                .align_y(Center)
        };
        let press = |words: String, style: fn(&Theme, button::Status) -> button::Style, action: Option<FilmAction>| {
            button(ui_text(words).size(size)).padding([4, 8]).style(style).on_press_maybe(action.map(Message::Film))
        };
        let looking = if self.film_tools.listening { "Listening..." } else { "Find pauses" };
        let found = self.film_tools.pauses.is_some();
        let going = self.pauses_going();
        let frames: i64 = going.iter().map(|(from, to)| to - from).sum();
        let seconds = frames as f64 / self.history.timeline().rate().as_f64();
        let mut rows = column![
            section("Tighten pauses".to_string()),
            number("Pauses of at least", PauseNumber::AtLeast, least),
            number("But no longer than", PauseNumber::AtMost, most),
            number("Leave of each", PauseNumber::Leave, leave),
            row![press(looking.to_string(), theme::normal, (!self.film_tools.listening).then_some(FilmAction::PausesAsked))]
                .push(found.then(|| press("Forget them".to_string(), theme::quiet, Some(FilmAction::PausesDropped))))
                .spacing(8),
        ]
        .spacing(8);
        if found {
            let speed: fn(&Theme, button::Status) -> button::Style = if self.film_tools.speed_up { theme::on } else { theme::quiet };
            rows = rows
                .push(dim("Shown on the timeline. Click one on the ruler to keep it.".to_string()))
                .push(
                    row![
                        press(
                            format!("Take out {} ({seconds:.1} s)", going.len()),
                            theme::normal,
                            (!going.is_empty()).then_some(FilmAction::Tighten)
                        ),
                        press("Speed pictures up to fit".to_string(), speed, Some(FilmAction::SpeedUpToggled)),
                    ]
                    .spacing(8),
                );
        }
        rows.push(dim("On every track: all else moves along, and music plays on.".to_string())).into()
    }

    pub(super) fn film_dialog(&self, asking: &Asking) -> Element<'_, Message> {
        let title = |words: &'static str| ui_text(words).size(theme::text_size(DIALOG_TITLE_SIZE)).font(theme::display_font());
        let small = |words: String| ui_text(words).size(theme::text_size(STATUS_TEXT_SIZE)).font(theme::small_font());
        let typed = |hint: &'static str, words: &str| {
            text_input(hint, words)
                .id(NAME_BOX)
                .on_input(|words| Message::Film(FilmAction::Typed(words)))
                .on_submit(Message::Film(FilmAction::Answered))
                .font(theme::body_font())
                .size(theme::default_text_size())
                .padding([6, 8])
        };
        let (head, body, go): (_, Element<'_, Message>, _) = match asking {
            Asking::MarkerName(_, name) => (title("Name the marker"), typed("Such as Intro", name).into(), "Name"),
            Asking::AddTime(_, seconds) => {
                let about = small("Every track opens up here. Music and words over it play on through.".to_string());
                let body = column![row![typed("Seconds", seconds).width(90), small("seconds".to_string())].spacing(8).align_y(Center), about];
                (title("Add time"), body.spacing(10).into(), "Add")
            }
            Asking::PasteLook => {
                let from = self.copied.first().map(|copied| copied.clip().name.clone()).unwrap_or_default();
                let count = self.selected.len();
                let choices = Look::ALL.map(|look| {
                    let words = match look {
                        Look::Transform => "Transform",
                        Look::Colour => "Colour",
                        Look::Style => "Style",
                        Look::Speed => "Speed",
                        Look::Volume => "Volume",
                        Look::Animation => "Text animation",
                    };
                    let on = self.film_tools.looks.contains(&look);
                    button(ui_text(words))
                        .padding([5, 10])
                        .style(if on { theme::on } else { theme::quiet })
                        .on_press(Message::Film(FilmAction::LookToggled(look)))
                        .into()
                });
                let whom = if count == 1 { "the clip selected".to_string() } else { format!("the {count} clips selected") };
                let body = column![
                    small(format!("From \"{from}\", which you copied, to {whom}:")),
                    Row::with_children(choices).spacing(6).wrap(),
                ];
                (title("Paste look"), body.spacing(10).into(), "Paste")
            }
        };
        let ready = !matches!(asking, Asking::PasteLook) || !self.film_tools.looks.is_empty();
        let card = column![
            head,
            body,
            row![
                button(theme::display("Cancel")).style(theme::normal).on_press(Message::Film(FilmAction::Closed)),
                button(theme::display(go))
                    .style(theme::primary)
                    .on_press_maybe(ready.then_some(Message::Film(FilmAction::Answered))),
            ]
            .spacing(12),
        ]
        .spacing(16);
        container(card).padding(20).width(DIALOG_WIDTH).style(theme::card).into()
    }
}

async fn pick_picture_path(dialog: rfd::AsyncFileDialog, name: String) -> Option<PathBuf> {
    let dialog = dialog.set_title("Save this frame").add_filter("Picture", &["png"]).set_file_name(format!("{name}.png"));
    Some(dialog.save_file().await?.path().with_extension("png"))
}

/// A picture as a BMP file, which is what the clipboard takes.
fn bmp(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let row = (width as usize * 3).next_multiple_of(4);
    let size = row * height as usize;
    let mut file = Vec::with_capacity(54 + size);
    file.extend(b"BM");
    file.extend((54 + size as u32).to_le_bytes());
    file.extend([0; 4]);
    file.extend(54u32.to_le_bytes());
    file.extend(40u32.to_le_bytes());
    file.extend(width.to_le_bytes());
    file.extend(height.to_le_bytes());
    file.extend(1u16.to_le_bytes());
    file.extend(24u16.to_le_bytes());
    file.extend(0u32.to_le_bytes());
    file.extend((size as u32).to_le_bytes());
    file.extend([0; 16]);
    // From the bottom row up, blue first, each row filled up to four bytes.
    for line in rgb.chunks_exact(width as usize * 3).rev() {
        file.extend(line.chunks_exact(3).flat_map(|pixel| [pixel[2], pixel[1], pixel[0]]));
        file.extend(std::iter::repeat_n(0, row - line.len()));
    }
    file
}

#[cfg(windows)]
fn copy_picture(bmp: &[u8]) -> Result<(), String> {
    clipboard_win::set_clipboard(clipboard_win::formats::Bitmap, bmp).map_err(|error| format!("the picture could not be copied: {error}"))
}

#[cfg(not(windows))]
fn copy_picture(_: &[u8]) -> Result<(), String> {
    Err("copying a picture works on Windows only: save it as a file".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_copied_the_right_way_up() {
        // Red over blue, one pixel wide.
        let file = bmp(1, 2, &[255, 0, 0, 0, 0, 255]);
        assert_eq!(file.len(), 54 + 8);
        assert_eq!(file[54..], [255, 0, 0, 0, 0, 0, 255, 0]);
    }
}
