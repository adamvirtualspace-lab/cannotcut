//! What the Audio tab has besides volume and vocals: pitch, fades, how loud a clip is and
//! making it as loud as others, and music going down under a voice. Listening to sound takes a
//! moment, so it is done off the UI thread, one thing at a time.

use cannotcut_audio::{Heard, Measured};
use cannotcut_timeline::{Clip, Dips, PITCHES, Soften};
use iced::widget::{column, pick_list, slider};

use super::*;
use crate::number_box::{NumberKey, number_box};
use crate::panels::{DETAIL_TEXT_SIZE, rule, section};

/// The fade sliders go up to this many seconds.
const LONGEST_FADE: f32 = 5.0;
/// What YouTube turns louder films down to, in LUFS.
const YOUTUBE: f64 = -14.0;
const LABEL_WIDTH: f32 = 74.0;
const VALUE_WIDTH: f32 = 60.0;

pub struct State {
    /// The clip last listened to, as it was, and how loud it is.
    pub(super) clip: Option<(Clip, Option<Measured>)>,
    /// The film last listened to for the export window.
    pub(super) film: Option<(Timeline, Measured)>,
    /// What is being listened for, in words.
    busy: Option<&'static str>,
    /// The loudness clips are set to, in LUFS.
    target: f32,
    dips: Dips,
    /// The clips of which only what is softened away is heard, until playing stops.
    pub(super) away: Vec<ClipId>,
    /// The change a slider being dragged stands at.
    pub(super) drag: Option<Edit>,
}

impl Default for State {
    fn default() -> Self {
        Self { clip: None, film: None, busy: None, target: YOUTUBE as f32, dips: Dips::USUAL, away: Vec::new(), drag: None }
    }
}

/// A number music goes down by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DipNumber {
    Under,
    Between,
    Pause,
    Change,
}

#[derive(Clone, Debug)]
pub enum SoundAction {
    Pitch(f32),
    /// The fade at an edge, in seconds.
    Fade(Edge, f32),
    /// How far the S and the P sounds of a voice are softened, 0 to 1.
    SoftenS(f32),
    SoftenP(f32),
    /// Hear only what that takes away, or everything again.
    AwayToggled,
    Released,
    /// Give each clip selected the pitch that undoes its speed.
    CounterPitch,
    LimitToggled,
    Measured(Box<(Clip, Option<Measured>)>),
    MatchTrack,
    MatchTarget,
    TargetSet(f32),
    Matched(Result<Vec<(Clip, Edit)>, String>),
    FilmAsked,
    FilmMeasured(Box<(Timeline, Measured)>),
    Voice(usize),
    DipSet(DipNumber, f32),
    DipAsked,
    Dipped(Box<(Clip, Option<Edit>)>),
    DipRemoved,
}

impl From<SoundAction> for Message {
    fn from(action: SoundAction) -> Self {
        Message::Sound(action)
    }
}

/// Runs `work` on a thread of its own and gives what comes of it to `then`.
pub(super) fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    then: impl Fn(T) -> Message + Send + 'static,
) -> Task<Message> {
    let (sender, done) = oneshot::channel();
    let _ = std::thread::Builder::new().name("cannotcut-listen".to_string()).spawn(move || {
        let _ = sender.send(work());
    });
    // Were it to fail, nothing comes, and nothing is waited for.
    Task::perform(done, move |done| done.map_or(Message::Ignored, &then))
}

fn has_sound(clip: &Clip) -> bool {
    clip.media.title.is_none() && !clip.media.is_photo()
}

fn told(measured: &Measured) -> String {
    match (measured.lufs, measured.peak) {
        (Some(lufs), Some(peak)) => format!("{lufs:.1} LUFS, highest peak {peak:.1} dB"),
        _ => "Silent".to_string(),
    }
}

impl App {
    /// The timeline as it is to sound.
    pub(super) fn heard_timeline(&self) -> Timeline {
        let timeline = self.history.timeline();
        if self.sound_tab.away.is_empty() { timeline.clone() } else { timeline.softened_away(&self.sound_tab.away) }
    }

    /// Changes how the selected clips' voices are softened, as their slider is dragged.
    fn drag_softening(&mut self, change: impl Fn(&mut Soften)) {
        let edit = self.each_selected("Soften voice", |clip, _| {
            let mut soften = clip.soften;
            change(&mut soften);
            has_sound(clip).then_some(Edit::SetSoften { clip: clip.id, soften })
        });
        self.drag_sound(edit);
    }

    /// Plays only what is softened away in the selected clips, from where the playhead is if
    /// that is in one of them; or plays everything again.
    fn toggle_away(&mut self) -> Task<Message> {
        let mut task = Task::none();
        if self.sound_tab.away.is_empty() {
            let clips = self.sound_clips();
            if clips.is_empty() {
                return task;
            }
            if self.playback.is_none() {
                let timeline = self.history.timeline();
                let places: Vec<(i64, i64)> =
                    clips.iter().filter_map(|id| timeline.clip(*id)).map(|(_, clip, start)| (start, start + clip.duration)).collect();
                if !places.iter().any(|(start, end)| (*start..*end).contains(&self.playhead)) {
                    let first = places.iter().map(|(start, _)| *start).min().unwrap_or(0);
                    task = self.move_playhead(first);
                }
                task = Task::batch([task, self.update(Message::PlayToggled)]);
            }
            self.sound_tab.away = clips;
        } else {
            self.sound_tab.away.clear();
        }
        self.sound_changed();
        task
    }

    fn sound_clips(&self) -> Vec<ClipId> {
        let timeline = self.history.timeline();
        let clips = self.selected.iter().filter(|id| timeline.clip(**id).is_some_and(|(_, clip, _)| has_sound(clip)));
        clips.copied().collect()
    }

    /// Finds out how loud the clip shown in the Audio tab is, when that is not known.
    pub(super) fn listen_to_clip(&mut self) -> Task<Message> {
        let quiet = self.sound_tab.busy.is_none() && self.sound_tab.drag.is_none() && self.volume_drag.is_none() && self.track_volume_drag.is_none();
        if self.details_tab != DetailsTab::Audio || !quiet || self.playback.is_some() {
            return Task::none();
        }
        let timeline = self.history.timeline();
        let Some((_, clip, _)) = self.sole_clip().and_then(|id| timeline.clip(id)).filter(|(_, clip, _)| has_sound(clip)) else {
            return Task::none();
        };
        if self.sound_tab.clip.as_ref().is_some_and(|(known, _)| known == clip) {
            return Task::none();
        }
        let (clip, timeline, folder) = (clip.clone(), timeline.clone(), self.project_folder.clone());
        self.sound_tab.busy = Some("Listening");
        let work = move || {
            let measured = cannotcut_audio::clip_loudness(&timeline, folder, clip.id);
            Box::new((clip, measured))
        };
        off_thread(work, |found| SoundAction::Measured(found).into())
    }

    /// Makes the selected clips as loud as `target`, or as the others on their tracks.
    fn match_loudness(&mut self, target: Option<f64>) -> Task<Message> {
        let clips = self.sound_clips();
        if clips.is_empty() || self.sound_tab.busy.is_some() {
            return Task::none();
        }
        self.sound_tab.busy = Some("Matching");
        let (timeline, folder) = (self.history.timeline().clone(), self.project_folder.clone());
        let work = move || {
            let mut usual: HashMap<usize, Option<f64>> = HashMap::new();
            let mut made = Vec::new();
            for id in &clips {
                let Some((track, clip, _)) = timeline.clip(*id) else {
                    continue;
                };
                let target = target.or_else(|| {
                    *usual
                        .entry(track)
                        .or_insert_with(|| cannotcut_audio::usual_loudness(&timeline, folder.clone(), track, &clips))
                });
                let target = target.ok_or("there are no other clips with sound on the track to go by")?;
                if let Some(edit) = cannotcut_audio::matched(&timeline, folder.clone(), *id, target) {
                    made.push((clip.clone(), edit));
                }
            }
            if made.is_empty() { Err("there is nothing to hear in it".to_string()) } else { Ok(made) }
        };
        off_thread(work, |made: Result<_, String>| SoundAction::Matched(made).into())
    }

    /// Shows `edit` while its slider is dragged.
    fn drag_sound(&mut self, edit: Option<Edit>) {
        let Some(edit) = edit else {
            return;
        };
        let mut timeline = self.history.timeline().clone();
        if timeline.apply(&edit).is_ok() {
            self.sound_tab.drag = Some(edit);
            self.preview = Some(Preview { timeline, look_at: None });
        }
    }

    /// Makes edits worked out for clips, if those are still as they were.
    fn make_for(&mut self, label: &'static str, made: Vec<(Clip, Edit)>) -> Task<Message> {
        let timeline = self.history.timeline();
        let same = made.iter().all(|(was, _)| timeline.clip(was.id).is_some_and(|(_, clip, _)| clip == was));
        if !same {
            self.notice = Some("The clip was changed meanwhile: try again".to_string());
            return Task::none();
        }
        let edits = made.into_iter().map(|(_, edit)| edit).collect();
        self.sound_edit(&Edit::Many { label, edits })
    }

    pub(super) fn sound_action(&mut self, action: SoundAction) -> Task<Message> {
        match action {
            SoundAction::Pitch(pitch) => {
                let pitch = pitch.clamp(*PITCHES.start(), *PITCHES.end());
                let edit = self.each_selected("Pitch", |clip, _| {
                    has_sound(clip).then_some(Edit::SetPitch { clip: clip.id, pitch })
                });
                self.drag_sound(edit);
            }
            SoundAction::Fade(edge, seconds) => {
                let frames = (f64::from(seconds.max(0.0)) * self.history.timeline().rate().as_f64()).round() as i64;
                let edit = self.each_selected("Fades", |clip, _| {
                    let (mut fade_in, mut fade_out) = clip.fades();
                    match edge {
                        Edge::Start => fade_in = frames.min(clip.duration - fade_out),
                        Edge::End => fade_out = frames.min(clip.duration - fade_in),
                    }
                    has_sound(clip).then_some(Edit::SetFades { clip: clip.id, fade_in, fade_out })
                });
                self.drag_sound(edit);
            }
            SoundAction::SoftenS(much) => self.drag_softening(|soften| soften.s = much.clamp(0.0, 1.0)),
            SoundAction::SoftenP(much) => self.drag_softening(|soften| soften.p = much.clamp(0.0, 1.0)),
            SoundAction::AwayToggled => return self.toggle_away(),
            SoundAction::Released => {
                self.preview = None;
                if let Some(edit) = self.sound_tab.drag.take() {
                    return self.sound_edit(&edit);
                }
            }
            SoundAction::CounterPitch => {
                let edit = self.each_selected("Pitch", |clip, _| {
                    has_sound(clip).then_some(Edit::SetPitch { clip: clip.id, pitch: clip.counter_pitch() })
                });
                if let Some(edit) = edit {
                    return self.sound_edit(&edit);
                }
            }
            SoundAction::LimitToggled => {
                let timeline = self.history.timeline();
                let on = self.selected_clip().and_then(|id| timeline.clip(id)).is_some_and(|(_, clip, _)| !clip.limit);
                let edit = self.each_selected("Limit peaks", |clip, _| {
                    has_sound(clip).then_some(Edit::SetLimit { clip: clip.id, on })
                });
                if let Some(edit) = edit {
                    return self.sound_edit(&edit);
                }
            }
            SoundAction::Measured(found) => {
                self.sound_tab.busy = None;
                self.sound_tab.clip = Some(*found);
            }
            SoundAction::MatchTrack => return self.match_loudness(None),
            SoundAction::MatchTarget => return self.match_loudness(Some(f64::from(self.sound_tab.target))),
            SoundAction::TargetSet(target) => self.sound_tab.target = target.clamp(-60.0, -5.0),
            SoundAction::Matched(made) => {
                self.sound_tab.busy = None;
                match made {
                    Ok(made) => return self.make_for("Match loudness", made),
                    Err(error) => self.notice = Some(error),
                }
            }
            SoundAction::FilmAsked => {
                if self.sound_tab.busy.is_some() {
                    return Task::none();
                }
                self.sound_tab.busy = Some("Listening to the film");
                let (timeline, folder) = (self.history.timeline().clone(), self.project_folder.clone());
                let work = move || {
                    let measured = cannotcut_audio::measure_sound(&timeline, folder, Heard::All, 0, timeline.duration(), None);
                    Box::new((timeline, measured))
                };
                return off_thread(work, |found| SoundAction::FilmMeasured(found).into());
            }
            SoundAction::FilmMeasured(found) => {
                self.sound_tab.busy = None;
                self.sound_tab.film = Some(*found);
            }
            SoundAction::Voice(track) => self.dips_now().voice = track,
            SoundAction::DipSet(which, value) => {
                let dips = self.dips_now();
                match which {
                    DipNumber::Under => dips.under = value.clamp(0.0, 4.0),
                    DipNumber::Between => dips.between = value.clamp(0.0, 4.0),
                    DipNumber::Pause => dips.pause = f64::from(value.clamp(0.2, 30.0)),
                    DipNumber::Change => dips.change = f64::from(value.clamp(0.05, 5.0)),
                }
            }
            SoundAction::DipAsked => {
                let timeline = self.history.timeline();
                let Some((track, clip, _)) = self.sole_clip().and_then(|id| timeline.clip(id)) else {
                    return Task::none();
                };
                let Some(voice) = self.voice_for(track) else {
                    return Task::none();
                };
                if self.sound_tab.busy.is_some() {
                    return Task::none();
                }
                let dips = Dips { voice, ..self.dips_shown().clone() };
                let (clip, timeline, folder) = (clip.clone(), timeline.clone(), self.project_folder.clone());
                self.sound_tab.busy = Some("Listening for the voice");
                let work = move || {
                    let edit = cannotcut_audio::dipped(&timeline, folder, clip.id, &dips);
                    Box::new((clip, edit))
                };
                return off_thread(work, |made| SoundAction::Dipped(made).into());
            }
            SoundAction::Dipped(made) => {
                self.sound_tab.busy = None;
                match *made {
                    (clip, Some(edit)) => return self.make_for("Dip under voice", vec![(clip, edit)]),
                    (_, None) => self.notice = Some("Nobody is heard on that track while the music plays".to_string()),
                }
            }
            SoundAction::DipRemoved => {
                let timeline = self.history.timeline();
                let clip = self.sole_clip().and_then(|id| timeline.clip(id));
                if let Some(edit) = clip.and_then(|(_, clip, _)| cannotcut_audio::undipped(clip)) {
                    return self.sound_edit(&edit);
                }
            }
        }
        Task::none()
    }

    /// The numbers music goes down by, as shown: the clip's own once it was done, until changed.
    fn dips_shown(&self) -> &Dips {
        &self.sound_tab.dips
    }

    fn dips_now(&mut self) -> &mut Dips {
        &mut self.sound_tab.dips
    }

    /// Shows the numbers a clip just selected was done by.
    pub(super) fn follow_dips(&mut self) {
        let timeline = self.history.timeline();
        let dips = self.sole_clip().and_then(|id| timeline.clip(id)).and_then(|(_, clip, _)| clip.dips.clone());
        if let Some(dips) = dips {
            self.sound_tab.dips = dips;
        }
    }

    /// The tracks a voice for a clip on track `own` can be on.
    fn voices_for(&self, own: usize) -> Vec<usize> {
        let tracks = self.history.timeline().tracks().enumerate();
        let sounding = tracks.filter(|(index, track)| *index != own && track.clips().any(|(_, clip)| has_sound(clip)));
        sounding.map(|(index, _)| index).collect()
    }

    fn voice_for(&self, own: usize) -> Option<usize> {
        let voices = self.voices_for(own);
        let chosen = self.dips_shown().voice;
        voices.contains(&chosen).then_some(chosen).or_else(|| voices.first().copied())
    }

    /// Everything of the Audio tab after the volume.
    pub(super) fn sound_extras<'a>(&'a self, clip: &Clip, track: usize) -> Element<'a, Message> {
        // As it is being dragged to.
        let preview = self.sound_tab.drag.as_ref().and(self.preview.as_ref());
        let shown = preview.and_then(|preview| preview.timeline.clip(clip.id)).map_or(clip, |(_, clip, _)| clip);
        let rate = self.history.timeline().rate().as_f64();
        let small = |words: String| ui_text(words).size(theme::text_size(DETAIL_TEXT_SIZE)).font(theme::small_font());
        let dim = |words: String| small(words).color(theme::TEXT_DIM);
        let tell = |action: SoundAction| Message::Sound(action);
        let press = |words: &str, action: Option<SoundAction>| {
            button(ui_text(words.to_string()).size(theme::text_size(DETAIL_TEXT_SIZE)))
                .padding([4, 8])
                .style(theme::normal)
                .on_press_maybe(action.map(tell))
        };
        let line = |label: &'static str, content: Element<'a, Message>, key: NumberKey, value: String| {
            row![dim(label.to_string()).width(LABEL_WIDTH), content, number_box(key, value, self.number_draft.as_ref(), VALUE_WIDTH)]
                .spacing(8)
                .align_y(Center)
        };
        let free = self.sound_tab.busy.is_none();

        let pitch = slider(PITCHES, shown.pitch, |pitch: f32| Message::Sound(SoundAction::Pitch(pitch)))
            .step(0.1_f32)
            .default(0.0_f32)
            .on_release(tell(SoundAction::Released));
        let speeded = (clip.speed - 1.0).abs() > 1e-6;
        let off = 12.0 * clip.speed.log2();
        let counter = speeded.then(|| {
            let way = if off > 0.0 { "higher" } else { "lower" };
            let beyond = off.abs() > f64::from(*PITCHES.end());
            let about = format!(
                "At {:.2}x this sounds {:.1} {way}{}",
                clip.speed,
                off.abs(),
                if beyond { ", more than can be put right." } else { "." }
            );
            let wanted = clip.counter_pitch();
            let set = (clip.pitch - wanted).abs() > 0.001 || self.selected.len() > 1;
            row![dim(about).width(Fill), press(&format!("Use {wanted:+.1}"), set.then_some(SoundAction::CounterPitch))]
                .spacing(8)
                .align_y(Center)
        });
        let sounds = (shown.pitch as f64 + off).abs() > 3.0 && shown.pitch != 0.0 && !speeded;
        let mut rows = column![
            rule(),
            section("Pitch".to_string()),
            line("Semitones", pitch.into(), NumberKey::Pitch, format!("{:+.1}", shown.pitch + 0.0)),
            counter,
            sounds.then(|| dim("More than about 3 either way makes a voice sound like a cartoon.".to_string())),
        ]
        .spacing(8);

        let seconds = |frames: i64| (frames as f64 / rate) as f32;
        let (fade_in, fade_out) = shown.fades();
        let longest = seconds(clip.duration).min(LONGEST_FADE).max(0.1);
        let fade = |edge: Edge, frames: i64| -> Element<'a, Message> {
            slider(0.0..=longest, seconds(frames).min(longest), move |seconds| Message::Sound(SoundAction::Fade(edge, seconds)))
                .step(0.05_f32)
                .default(0.0_f32)
                .on_release(tell(SoundAction::Released))
                .into()
        };
        rows = rows
            .push(rule())
            .push(section("Fades".to_string()))
            .push(line("In", fade(Edge::Start, fade_in), NumberKey::FadeIn, format!("{:.2} s", seconds(fade_in))))
            .push(line("Out", fade(Edge::End, fade_out), NumberKey::FadeOut, format!("{:.2} s", seconds(fade_out))))
            .push(dim("Or drag the dots at the top corners of the clip, when it is selected.".to_string()));

        let soften = |to: fn(f32) -> SoundAction, much: f32| -> Element<'a, Message> {
            slider(0.0..=1.0, much, move |much| Message::Sound(to(much)))
                .step(0.01_f32)
                .default(0.0_f32)
                .on_release(tell(SoundAction::Released))
                .into()
        };
        let percent = |much: f32| format!("{:.0}%", much * 100.0);
        let away = !self.sound_tab.away.is_empty();
        let softens = clip.soften.s > 0.0 || clip.soften.p > 0.0;
        rows = rows
            .push(rule())
            .push(section("Voice".to_string()))
            .push(line("Soften S", soften(SoundAction::SoftenS, shown.soften.s), NumberKey::SoftenS, percent(shown.soften.s)))
            .push(line("Soften P", soften(SoundAction::SoftenP, shown.soften.p), NumberKey::SoftenP, percent(shown.soften.p)))
            .push(
                row![
                    button(ui_text("Hear what is taken away").size(theme::text_size(DETAIL_TEXT_SIZE)))
                        .padding([4, 8])
                        .style(if away { theme::on } else { theme::quiet })
                        .on_press_maybe((softens || away).then(|| tell(SoundAction::AwayToggled))),
                    dim("Too far when you hear words in it.".to_string()).width(Fill),
                ]
                .spacing(8)
                .align_y(Center),
            );

        let known = self.sound_tab.clip.as_ref().filter(|(known, _)| known == clip).and_then(|(_, found)| found.as_ref());
        let told = match (known, self.sound_tab.busy) {
            _ if self.selected.len() > 1 => format!("{} clips selected", self.selected.len()),
            (Some(found), _) => told(found),
            (None, Some(busy)) => format!("{busy}..."),
            (None, None) if self.playback.is_some() => "Measured when not playing".to_string(),
            (None, None) => "Not known".to_string(),
        };
        rows = rows
            .push(rule())
            .push(section("Loudness".to_string()))
            .push(dim(told))
            .push(
                row![
                    press("Match the track", free.then_some(SoundAction::MatchTrack)),
                    press("Set to", free.then_some(SoundAction::MatchTarget)),
                    number_box(
                        NumberKey::Loudness,
                        format!("{:.0} LUFS", self.sound_tab.target),
                        self.number_draft.as_ref(),
                        VALUE_WIDTH + 14.0
                    ),
                ]
                .spacing(8)
                .align_y(Center),
            )
            .push(
                row![
                    button(ui_text("Limit peaks").size(theme::text_size(DETAIL_TEXT_SIZE)))
                        .padding([4, 8])
                        .style(if clip.limit { theme::on } else { theme::quiet })
                        .on_press(tell(SoundAction::LimitToggled)),
                    dim("Turns down only the moments that would break up.".to_string()).width(Fill),
                ]
                .spacing(8)
                .align_y(Center),
            );

        if self.selected.len() == 1
            && let Some(voice) = self.voice_for(track)
        {
            let timeline = self.history.timeline();
            let names: Vec<VoiceTrack> = self
                .voices_for(track)
                .into_iter()
                .map(|index| VoiceTrack { index, name: timeline.track(index).map(|track| track.name.clone()).unwrap_or_default() })
                .collect();
            let chosen = names.iter().find(|name| name.index == voice).cloned();
            let dips = self.dips_shown();
            let number = |label: &'static str, key: DipNumber, value: String| {
                row![
                    dim(label.to_string()).width(Fill),
                    number_box(NumberKey::Dip(key), value, self.number_draft.as_ref(), VALUE_WIDTH)
                ]
                .align_y(Center)
            };
            let list = pick_list(names, chosen, |name| Message::Sound(SoundAction::Voice(name.index)))
                .font(theme::body_font())
                .text_size(theme::text_size(DETAIL_TEXT_SIZE))
                .width(Fill);
            let again = if clip.dips.is_some() { "Do it again" } else { "Dip" };
            rows = rows
                .push(rule())
                .push(section("Dip under a voice".to_string()))
                .push(row![dim("Voice on".to_string()).width(LABEL_WIDTH), list].spacing(8).align_y(Center))
                .push(number("Volume under the voice", DipNumber::Under, format!("{:.0}%", dips.under * 100.0)))
                .push(number("Volume in the pauses", DipNumber::Between, format!("{:.0}%", dips.between * 100.0)))
                .push(number("Pauses of at least", DipNumber::Pause, format!("{:.1} s", dips.pause)))
                .push(number("Goes down and up over", DipNumber::Change, format!("{:.1} s", dips.change)))
                .push(
                    row![press(again, free.then_some(SoundAction::DipAsked))]
                        .push(clip.dips.is_some().then(|| press("Take out", Some(SoundAction::DipRemoved))))
                        .spacing(8),
                )
                .push(dim("Makes volume keyframes. Your own keyframes stay.".to_string()));
        }
        rows.push(rule()).push(self.pause_controls()).into()
    }

    /// How loud the whole film is, for the export window.
    pub(super) fn film_loudness(&self) -> Element<'_, Message> {
        let small = |words: String| ui_text(words).size(theme::text_size(STATUS_TEXT_SIZE)).font(theme::small_font());
        let film = self.sound_tab.film.as_ref();
        if let Some((_, found)) = film.filter(|(timeline, _)| timeline.same_as(self.history.timeline())) {
            let advice = match found.lufs {
                _ if found.over > 0 => " Over 0 dB it breaks up: turn something down, or limit its peaks.",
                Some(lufs) if lufs > YOUTUBE + 1.0 => " YouTube will turn it down to about -14 LUFS.",
                Some(lufs) if lufs < YOUTUBE - 5.0 => " That is quiet next to other films: YouTube plays up to about -14 LUFS.",
                _ => "",
            };
            return small(format!("Sound: {}.{advice}", told(found))).into();
        }
        match self.sound_tab.busy {
            Some(busy) => small(format!("{busy}...")).into(),
            None => button(small("Check how loud it is".to_string()))
                .padding([4, 8])
                .style(theme::normal)
                .on_press(Message::Sound(SoundAction::FilmAsked))
                .into(),
        }
    }
}

/// A track to pick the voice from.
#[derive(Clone, PartialEq)]
struct VoiceTrack {
    index: usize,
    name: String,
}

impl std::fmt::Display for VoiceTrack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.name, self.index)
    }
}
