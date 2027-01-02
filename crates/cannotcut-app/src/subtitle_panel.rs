//! The Subtitles tab of Details: a track's text clips as one list, with when each comes and goes;
//! finding and replacing words in all of them; and `.srt` files. Only the lines in view are made,
//! so a film's hundreds of them stay quick.

use std::ops::Range;
use std::time::Duration;

use cannotcut_timeline::subtitles::{self, Found, Line, Looking};
use iced::widget::scrollable::{AbsoluteOffset, Viewport};
use iced::widget::{column, operation, rich_text, scrollable, span, text_input};

use super::*;

const LIST: &str = "subtitle-list";
const WORDS_BOX: &str = "subtitle-words";
const PADDING: f32 = 12.0;
const TEXT_SIZE: f32 = 13.0;
const TIMES_WIDTH: f32 = 104.0;
const NUMBER_WIDTH: f32 = 30.0;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// Lines made above and below those in view, so that a quick scroll shows no gap.
const SPARE: usize = 6;

/// What the tab is at.
#[derive(Default)]
pub struct State {
    /// The track picked; else the one with the most lines.
    track: Option<usize>,
    find: String,
    with: String,
    looking: Looking,
    /// Which of the places found is on, from 0.
    at: usize,
    /// The clip whose words are being typed in the list.
    typing: Option<(ClipId, String)>,
    /// How far down the list is, and how much of it is in sight.
    offset: f32,
    height: f32,
    /// The line last brought into view for being shown.
    followed: Option<ClipId>,
    pressed: Option<(ClipId, Instant)>,
}

#[derive(Clone, Debug)]
pub enum SubtitleAction {
    TrackChosen(usize),
    /// Say that a track holds subtitles, or does not.
    Marked(usize, bool),
    /// Say that a track holds music, which is not cut when time is taken out, or does not.
    Music(usize, bool),
    FindTyped(String),
    WithTyped(String),
    CaseToggled,
    WholeToggled,
    /// To the next place found, or the one before.
    Go(bool),
    Replace,
    ReplaceAll,
    Pressed(ClipId),
    Typed(String),
    TypingDone,
    Scrolled(Viewport),
    ImportAsked,
    ImportChosen(Option<PathBuf>),
    ExportAsked,
    ExportChosen(Option<PathBuf>),
}

impl From<SubtitleAction> for Message {
    fn from(action: SubtitleAction) -> Self {
        Message::Subtitles(action)
    }
}

/// A track in the list to pick from.
#[derive(Clone, PartialEq)]
struct Choice {
    track: usize,
    name: String,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

fn line_height() -> f32 {
    (theme::text_size(TEXT_SIZE) * 1.3 + 9.0).round()
}

/// A time as short as it can be told: 1:05.2.
fn short_time(frame: i64, rate: Rate) -> String {
    let tenths = (frame as f64 * 10.0 / rate.as_f64()).round() as i64;
    let (hours, minutes) = (tenths / 36_000, tenths / 600 % 60);
    let seconds = format!("{:02}.{}", tenths / 10 % 60, tenths % 10);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds}") } else { format!("{minutes}:{seconds}") }
}

/// The lines to make of `count`, scrolled `offset` down with `height` in sight.
fn in_view(count: usize, offset: f32, height: f32, line: f32) -> Range<usize> {
    let most = (count as f32 * line - height).max(0.0);
    let first = (offset.min(most) / line) as usize;
    let last = first + (height / line).ceil() as usize + 1;
    first.saturating_sub(SPARE)..(last + SPARE).min(count)
}

impl App {
    /// The track whose subtitles are listed, if any holds some.
    fn subtitle_track(&self) -> Option<usize> {
        let tracks = self.history.timeline().subtitle_tracks();
        self.subtitles.track.filter(|track| tracks.contains(track)).or_else(|| tracks.first().copied())
    }

    pub(super) fn has_subtitles(&self) -> bool {
        !self.history.timeline().subtitle_tracks().is_empty()
    }

    fn subtitle_lines(&self) -> Vec<Line> {
        self.subtitle_track().map(|track| self.history.timeline().subtitle_lines(track)).unwrap_or_default()
    }

    pub(super) fn subtitle_action(&mut self, action: SubtitleAction) -> Task<Message> {
        match action {
            SubtitleAction::TrackChosen(track) => {
                self.subtitles.track = Some(track);
                (self.subtitles.at, self.subtitles.followed) = (0, None);
            }
            SubtitleAction::Marked(track, on) => {
                let task = self.edit(&Edit::SetSubtitles { track, on: Some(on) });
                if on {
                    self.subtitles.track = Some(track);
                    self.details_tab = DetailsTab::Subtitles;
                }
                return task;
            }
            SubtitleAction::Music(track, on) => return self.edit(&Edit::SetMusic { track, on: Some(on) }),
            SubtitleAction::FindTyped(words) => {
                self.subtitles.find = words;
                self.subtitles.at = 0;
                return self.show_found(false);
            }
            SubtitleAction::WithTyped(words) => self.subtitles.with = words,
            SubtitleAction::CaseToggled => {
                self.subtitles.looking.match_case ^= true;
                self.subtitles.at = 0;
            }
            SubtitleAction::WholeToggled => {
                self.subtitles.looking.whole_word ^= true;
                self.subtitles.at = 0;
            }
            SubtitleAction::Go(on) => {
                let count = self.found(&self.subtitle_lines()).len().max(1);
                let step = if on { 1 } else { count - 1 };
                self.subtitles.at = (self.subtitles.at.min(count - 1) + step) % count;
                return self.show_found(true);
            }
            SubtitleAction::Replace => {
                let lines = self.subtitle_lines();
                let found = self.found(&lines);
                let one = found.get(self.subtitles.at.min(found.len().saturating_sub(1)));
                let words = one.map(|one| subtitles::replaced(&lines, std::slice::from_ref(one), &self.subtitles.with));
                let task = self.rewrite(words.unwrap_or_default());
                // On to the next: what was replaced is gone from what is found, unless the new
                // words hold the old ones too.
                let left = self.found(&self.subtitle_lines()).len();
                if left >= found.len() {
                    self.subtitles.at += 1;
                }
                if self.subtitles.at >= left {
                    self.subtitles.at = 0;
                }
                return Task::batch([task, self.show_found(true)]);
            }
            SubtitleAction::ReplaceAll => {
                let lines = self.subtitle_lines();
                let found = self.found(&lines);
                let words = subtitles::replaced(&lines, &found, &self.subtitles.with);
                let count = found.len();
                let task = self.rewrite(words);
                self.subtitles.at = 0;
                if self.notice.is_none() && count > 0 {
                    self.notice = Some(format!("Replaced in {count} places: undo takes all of them back"));
                }
                return task;
            }
            SubtitleAction::Pressed(clip) => {
                let done = self.typing_done();
                let again = self
                    .subtitles
                    .pressed
                    .is_some_and(|(last, at)| last == clip && at.elapsed() <= DOUBLE_CLICK);
                self.subtitles.pressed = (!again).then(|| (clip, Instant::now()));
                let Some((_, found, start)) = self.history.timeline().clip(clip) else {
                    return done;
                };
                let words = found.media.title.as_ref().map(|title| title.text.clone()).unwrap_or_default();
                self.selected = vec![clip];
                self.tab_before_sound = None;
                self.subtitles.followed = Some(clip);
                if again {
                    if words.contains('\n') {
                        // One line has no room for several: their own box has.
                        self.details_tab = DetailsTab::Clip;
                        return done;
                    }
                    self.subtitles.typing = Some((clip, words));
                    return Task::batch([done, operation::focus(WORDS_BOX), operation::move_cursor_to_end(WORDS_BOX)]);
                }
                return Task::batch([done, self.move_playhead(start)]);
            }
            SubtitleAction::Typed(words) => {
                if let Some((_, typed)) = &mut self.subtitles.typing {
                    *typed = words;
                }
            }
            SubtitleAction::TypingDone => return self.typing_done(),
            SubtitleAction::Scrolled(viewport) => {
                self.subtitles.offset = viewport.absolute_offset().y;
                self.subtitles.height = viewport.bounds().height;
            }
            SubtitleAction::ImportAsked => {
                return ask(self.main_window, pick_captions, |path| SubtitleAction::ImportChosen(path).into());
            }
            SubtitleAction::ImportChosen(Some(path)) => return self.import_captions(&path),
            SubtitleAction::ExportAsked => {
                let name = project_name(self.project_path.as_deref(), self.history.timeline());
                let pick = move |dialog| pick_captions_path(dialog, name);
                return ask(self.main_window, pick, |path| SubtitleAction::ExportChosen(path).into());
            }
            SubtitleAction::ExportChosen(Some(path)) => {
                let text = subtitles::write_srt(&self.subtitle_lines(), self.history.timeline().rate());
                self.notice = Some(match std::fs::write(&path, text) {
                    Ok(()) => format!("Saved {}", path.display()),
                    Err(error) => format!("{}: {error}", path.display()),
                });
            }
            SubtitleAction::ImportChosen(None) | SubtitleAction::ExportChosen(None) => {}
        }
        Task::none()
    }

    fn import_captions(&mut self, path: &Path) -> Task<Message> {
        let text = match std::fs::read(path) {
            Ok(bytes) => subtitles::decode(&bytes),
            Err(error) => {
                self.notice = Some(format!("{}: {error}", path.display()));
                return Task::none();
            }
        };
        let timeline = self.history.timeline();
        // They look as the text clip selected does, or as the subtitles there are.
        let like = self
            .selected_clip()
            .into_iter()
            .chain(self.subtitle_lines().first().map(|line| line.clip))
            .filter_map(|id| timeline.clip(id))
            .map(|(_, clip, _)| clip)
            .find(|clip| clip.media.title.as_ref().is_some_and(|title| title.plate.is_none()));
        let track = timeline.tracks().len();
        match subtitles::import(timeline, &subtitles::read_srt(&text), like) {
            Some(edit) => {
                let task = self.edit(&edit);
                self.subtitles.track = Some(track);
                self.details_tab = DetailsTab::Subtitles;
                task
            }
            None => {
                self.notice = Some(format!("{} has no captions in it", file_name(path)));
                Task::none()
            }
        }
    }

    /// Gives the line being typed in the words typed.
    fn typing_done(&mut self) -> Task<Message> {
        match self.subtitles.typing.take() {
            Some(typed) => self.rewrite(vec![typed]),
            None => Task::none(),
        }
    }

    /// Leaves the line being typed in as it was. Whether there was one.
    pub(super) fn typing_given_up(&mut self) -> bool {
        self.subtitles.typing.take().is_some()
    }

    fn rewrite(&mut self, words: Vec<(ClipId, String)>) -> Task<Message> {
        match subtitles::rewrite(self.history.timeline(), words) {
            Some(edit) => self.edit(&edit),
            None => Task::none(),
        }
    }

    fn found(&self, lines: &[Line]) -> Vec<Found> {
        subtitles::find(lines, &self.subtitles.find, self.subtitles.looking)
    }

    /// Brings the place found that is on into the list's view, and with `go` the playhead to it.
    fn show_found(&mut self, go: bool) -> Task<Message> {
        let lines = self.subtitle_lines();
        let found = self.found(&lines);
        let Some(line) = found.get(self.subtitles.at).and_then(|found| found.parts.first()).map(|(line, _)| *line) else {
            return Task::none();
        };
        let shown = self.bring_into_view(line, lines.len());
        self.subtitles.followed = Some(lines[line].clip);
        if go { Task::batch([shown, self.move_playhead(lines[line].start)]) } else { shown }
    }

    /// Scrolls the list so that line number `line` of `count` is in the middle, unless it is in
    /// sight already.
    fn bring_into_view(&mut self, line: usize, count: usize) -> Task<Message> {
        let (tall, height) = (line_height(), self.subtitles.height.max(line_height()));
        let top = line as f32 * tall;
        let offset = self.subtitles.offset;
        if self.subtitles.height > 0.0 && top >= offset && top + tall <= offset + height {
            return Task::none();
        }
        let y = (top - (height - tall) / 2.0).min(count as f32 * tall - height).max(0.0);
        self.subtitles.offset = y;
        operation::scroll_to(LIST, AbsoluteOffset { x: 0.0, y })
    }

    /// Keeps the line being shown in view while the tab is open: whenever another one is.
    pub(super) fn follow_subtitles(&mut self) -> Task<Message> {
        if self.details_tab != DetailsTab::Subtitles || self.subtitles.typing.is_some() {
            return Task::none();
        }
        let lines = self.subtitle_lines();
        let Some(line) = lines.iter().position(|line| (line.start..line.end).contains(&self.playhead)) else {
            return Task::none();
        };
        if self.subtitles.followed == Some(lines[line].clip) {
            return Task::none();
        }
        self.subtitles.followed = Some(lines[line].clip);
        self.bring_into_view(line, lines.len())
    }

    pub(super) fn subtitle_list(&self) -> Element<'_, Message> {
        let timeline = self.history.timeline();
        let rate = timeline.rate();
        let size = theme::text_size(TEXT_SIZE);
        let small = |words: String| ui_text(words).size(size).font(theme::small_font());
        let dim = |words: String| small(words).color(theme::TEXT_DIM);
        let tell = |action: SubtitleAction| Message::Subtitles(action);
        let choices: Vec<Choice> = timeline
            .subtitle_tracks()
            .into_iter()
            .map(|track| {
                let own = timeline.track(track).map(|own| own.name.trim().to_string()).unwrap_or_default();
                let name = if own.is_empty() { format!("Track {track}") } else { format!("{own} ({track})") };
                Choice { track, name }
            })
            .collect();
        let shown = self.subtitle_track();
        let chosen = choices.iter().find(|choice| Some(choice.track) == shown).cloned();
        let lines = self.subtitle_lines();
        let found = self.found(&lines);
        let at = self.subtitles.at.min(found.len().saturating_sub(1));

        let head = row![
            iced::widget::pick_list(choices, chosen, |choice| {
                Message::Subtitles(SubtitleAction::TrackChosen(choice.track))
            })
            .font(theme::body_font())
            .text_size(size)
            .width(Fill),
            dim(format!("{} lines", lines.len())),
        ]
        .spacing(10)
        .align_y(Center);

        let boxed = |hint: &'static str, value: &str| {
            text_input(hint, value).font(theme::body_font()).size(size).padding([4, 6]).width(Fill)
        };
        let any = !found.is_empty();
        let step = |which: Icon, on: bool, about: &'static str| {
            let button = button(icons::icon(which, 16.0, theme::TEXT))
                .padding(3)
                .style(theme::quiet)
                .on_press_maybe(any.then(|| tell(SubtitleAction::Go(on))));
            hint(button, about)
        };
        let count = match (self.subtitles.find.trim().is_empty(), found.len()) {
            (true, _) => String::new(),
            (_, 0) => "None".to_string(),
            (_, count) => format!("{} of {count}", at + 1),
        };
        let toggle = |words: &'static str, on: bool, action: SubtitleAction, about: &'static str| {
            let face = small(words.to_string()).color(if on { theme::on_accent() } else { theme::TEXT });
            let toggle = button(face).padding([2, 6]).style(if on { theme::on } else { theme::quiet });
            hint(toggle.on_press(tell(action)), about)
        };
        let act = |words: &'static str, action: SubtitleAction| {
            button(small(words.to_string()).color(theme::ON_BUTTON))
                .padding([3, 8])
                .style(theme::normal)
                .on_press_maybe(any.then(|| tell(action)))
        };
        let looking = self.subtitles.looking;
        let find = row![
            boxed("Find", &self.subtitles.find)
                .on_input(|words| Message::Subtitles(SubtitleAction::FindTyped(words)))
                .on_submit(tell(SubtitleAction::Go(true))),
            boxed("Replace with", &self.subtitles.with)
                .on_input(|words| Message::Subtitles(SubtitleAction::WithTyped(words))),
        ]
        .spacing(8);
        let does = row![
            dim(count).width(66),
            step(Icon::Previous, false, "The one before"),
            step(Icon::Next, true, "The next one (Enter)"),
            act("Replace", SubtitleAction::Replace),
            act("Replace all", SubtitleAction::ReplaceAll),
            space().width(Fill),
            toggle("Aa", looking.match_case, SubtitleAction::CaseToggled, "Match capitals"),
            toggle("\"word\"", looking.whole_word, SubtitleAction::WholeToggled, "Whole words only"),
        ]
        .spacing(4)
        .align_y(Center);

        // What is lit of each line, and whether it is the place that is on.
        let mut lit: HashMap<usize, Vec<(Range<usize>, bool)>> = HashMap::new();
        for (index, found) in found.iter().enumerate() {
            for (line, part) in &found.parts {
                lit.entry(*line).or_default().push((part.clone(), index == at));
            }
        }
        let tall = line_height();
        // Before it was first scrolled the list has not said how tall it is.
        let height = if self.subtitles.height > 0.0 { self.subtitles.height } else { 1200.0 };
        let made = in_view(lines.len(), self.subtitles.offset, height, tall);
        let (above, below) = (made.start as f32 * tall, (lines.len() - made.end) as f32 * tall);
        let rows = made.map(|index| {
            let line = &lines[index];
            let words: Element<'_, Message> = match &self.subtitles.typing {
                Some((clip, words)) if *clip == line.clip => text_input("", words)
                    .id(WORDS_BOX)
                    .on_input(|words| Message::Subtitles(SubtitleAction::Typed(words)))
                    .on_submit(tell(SubtitleAction::TypingDone))
                    .font(theme::body_font())
                    .size(size)
                    .padding([1, 3])
                    .into(),
                _ => container(line_words(&line.text, lit.get(&index).map_or(&[], Vec::as_slice), size)).clip(true).into(),
            };
            let on = (line.start..line.end).contains(&self.playhead);
            let picked = self.selected.contains(&line.clip);
            let times = format!("{} \u{203a} {}", short_time(line.start, rate), short_time(line.end, rate));
            let content = row![
                dim(index.to_string()).width(NUMBER_WIDTH),
                container(words).width(Fill),
                dim(times).width(TIMES_WIDTH).align_x(iced::alignment::Horizontal::Right).wrapping(text::Wrapping::None),
            ]
            .spacing(6)
            .align_y(Center);
            let ground = if on {
                Some(theme::accent().scale_alpha(0.32))
            } else {
                picked.then(|| Color { a: 0.10, ..Color::WHITE })
            };
            let content = container(content)
                // Clear of the scroll bar.
                .padding(iced::Padding { right: 16.0, ..iced::Padding::new(0.0).left(6.0) })
                .center_y(tall)
                .style(move |_| container::Style { background: ground.map(Into::into), ..Default::default() });
            mouse_area(content).on_press(tell(SubtitleAction::Pressed(line.clip))).into()
        });
        let list = column![space().height(above), Column::with_children(rows), space().height(below)].width(Fill);
        let list = scrollable(list)
            .id(LIST)
            .on_scroll(|viewport| Message::Subtitles(SubtitleAction::Scrolled(viewport)))
            .width(Fill)
            .height(Fill);
        let files = row![
            button(small("Import captions...".to_string()).color(theme::ON_BUTTON))
                .padding([3, 8])
                .style(theme::normal)
                .on_press(tell(SubtitleAction::ImportAsked)),
            button(small("Export .srt...".to_string()).color(theme::ON_BUTTON))
                .padding([3, 8])
                .style(theme::normal)
                .on_press_maybe((!lines.is_empty()).then(|| tell(SubtitleAction::ExportAsked))),
            space().width(Fill),
            dim("Double-click to edit".to_string()),
        ]
        .spacing(8)
        .align_y(Center);
        column![column![head, find, does].spacing(8), list, files]
            .spacing(10)
            .padding(PADDING)
            .height(Fill)
            .into()
    }

    /// What right-clicking a track's buttons offers.
    pub(super) fn track_menu(&self, track: usize) -> Option<Element<'_, Message>> {
        let timeline = self.history.timeline();
        let entry = if timeline.subtitle_tracks().contains(&track) {
            ("Not subtitles".to_string(), Some(SubtitleAction::Marked(track, false).into()))
        } else {
            let some = !timeline.subtitle_lines(track).is_empty();
            ("Use as subtitles".to_string(), some.then(|| SubtitleAction::Marked(track, true).into()))
        };
        let music = timeline.music_tracks().contains(&track);
        let words = if music { "Not music" } else { "Use as music" };
        let sound = (words.to_string(), Some(SubtitleAction::Music(track, !music).into()));
        let pictures = timeline.track(track)?.kind == TrackKind::Video;
        Some(more_menu(if pictures { vec![entry, sound] } else { vec![sound] }))
    }
}

/// A line's words on one line, those parts of them `lit` that were found.
fn line_words<'a>(words: &str, lit: &[(Range<usize>, bool)], size: f32) -> Element<'a, Message> {
    let mut spans = Vec::new();
    let mut at = 0;
    let plain = |words: &str| words.replace('\n', " ");
    for (part, on) in lit {
        if part.start > at {
            spans.push(span(plain(&words[at..part.start])));
        }
        let (ground, ink) = if *on { (theme::accent(), theme::on_accent()) } else { (Color::from_rgb8(120, 98, 28), theme::TEXT) };
        spans.push(span(plain(&words[part.clone()])).background(ground).color(ink));
        at = part.end;
    }
    if at < words.len() || spans.is_empty() {
        spans.push(span(plain(&words[at..])));
    }
    let spans: Vec<iced::widget::text::Span<'a, ()>> = spans;
    rich_text(spans).size(size).font(theme::body_font()).color(theme::TEXT).wrapping(text::Wrapping::None).into()
}

async fn pick_captions(dialog: rfd::AsyncFileDialog) -> Option<PathBuf> {
    let dialog = dialog
        .set_title("Import captions")
        .add_filter("Captions", &["srt", "vtt"])
        .add_filter("All files", &["*"]);
    Some(dialog.pick_file().await?.path().to_path_buf())
}

async fn pick_captions_path(dialog: rfd::AsyncFileDialog, name: String) -> Option<PathBuf> {
    let dialog = dialog
        .set_title("Export captions")
        .add_filter("Captions", &["srt"])
        .set_file_name(format!("{name}.srt"));
    Some(dialog.save_file().await?.path().with_extension("srt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_lines_in_sight_are_made() {
        assert_eq!(in_view(700, 0.0, 200.0, 20.0), 0..11 + SPARE);
        assert_eq!(in_view(700, 2000.0, 200.0, 20.0), 100 - SPARE..111 + SPARE);
        // Lines taken away since it was scrolled leave the end in sight, not nothing.
        assert_eq!(in_view(20, 9000.0, 200.0, 20.0), 10 - SPARE..20);
        assert_eq!(in_view(0, 50.0, 200.0, 20.0), 0..0);
    }

    #[test]
    fn times_are_told_short() {
        let rate = Rate::new(30, 1);
        assert_eq!(short_time(36, rate), "0:01.2");
        assert_eq!(short_time(30 * 3725, rate), "1:02:05.0");
        assert_eq!(short_time(1799, rate), "1:00.0");
    }
}
