//! Stabilize, in the Clip tab: taking the shake out of a clip's picture. The shake is measured
//! off the UI thread, once for a file; how it is taken out is worked out at once after that.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cannotcut_export::{can_steady, measured_shake, shown_frames};
use cannotcut_timeline::{Clip, Parts, Shake, Smoothing, Steady};
use iced::widget::{column, slider};

use super::*;
use crate::panels::{DETAIL_TEXT_SIZE, section};
use crate::sound_tab::off_thread;

/// How many files' shake is kept, to turn it on again or for another part of the same clip.
const KEPT: usize = 24;
const LABEL_WIDTH: f32 = 84.0;
const VALUE_WIDTH: f32 = 60.0;

#[derive(Default)]
pub struct State {
    measuring: Option<Arc<Measuring>>,
    /// Shake measured of files ([`file_key`]), the last at the end.
    kept: Vec<(String, Arc<Shake>)>,
    /// The change a slider being dragged stands at.
    pub(super) drag: Option<Edit>,
}

/// How far measuring is, as the thread doing it tells.
#[derive(Debug, Default)]
struct Measuring {
    /// In thousandths.
    done: AtomicU32,
    given_up: AtomicBool,
}

type Found = Vec<(ClipId, String, Arc<Shake>)>;

#[derive(Clone, Debug)]
pub enum SteadyAction {
    On,
    Off,
    GivenUp,
    Measured(Result<Option<Found>, String>),
    Smooth(f32),
    Most(f32),
    StillToggled,
    PartToggled(Part),
    Released,
}

/// A movement that can be smoothed or left: see [`Parts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Position,
    Rotation,
    Warp,
}

impl Part {
    fn of(self, parts: &mut Parts) -> &mut bool {
        match self {
            Self::Position => &mut parts.position,
            Self::Rotation => &mut parts.rotation,
            Self::Warp => &mut parts.warp,
        }
    }
}

impl From<SteadyAction> for Message {
    fn from(action: SteadyAction) -> Self {
        Message::Steady(action)
    }
}

impl App {
    /// The file `clip` plays, by its key.
    fn steady_key(&self, clip: &Clip) -> Option<String> {
        clip.media.file(self.project_folder.as_deref()).map(|path| file_key(&path))
    }

    /// Whether the clip shows parts of its media that were not measured, as after trimming it; or
    /// is to be warped and was measured before that could be.
    fn is_past_measured(&self, clip: &Clip) -> bool {
        let (first, last) = shown_frames(clip, self.history.timeline().rate());
        clip.steady.as_ref().is_some_and(|steady| {
            !steady.shake().covers(first, last) || (steady.set().parts.warp && !steady.shake().has_bends())
        })
    }

    /// Turns it on for the clips selected: at once for those whose shake is known, after
    /// measuring for the rest.
    fn steady_on(&mut self) -> Task<Message> {
        if self.steady_tab.measuring.is_some() {
            return Task::none();
        }
        let timeline = self.history.timeline();
        let rate = timeline.rate();
        let mut known: Found = Vec::new();
        let mut unknown: Vec<(Clip, String)> = Vec::new();
        for id in &self.selected {
            let Some((_, clip, _)) = timeline.clip(*id).filter(|(_, clip, _)| can_steady(clip)) else {
                continue;
            };
            let Some(key) = self.steady_key(clip) else {
                continue;
            };
            let (first, last) = shown_frames(clip, rate);
            let kept = self.steady_tab.kept.iter().rev().find(|(of, shake)| {
                *of == key && shake.covers(first, last) && shake.has_bends()
            });
            match kept {
                Some((_, shake)) => known.push((*id, key, shake.clone())),
                None => unknown.push((clip.clone(), key)),
            }
        }
        if unknown.is_empty() {
            return self.steady_found(known);
        }
        let measuring = Arc::new(Measuring::default());
        self.steady_tab.measuring = Some(measuring.clone());
        let folder = self.project_folder.clone();
        let work = move || {
            cannotcut_media::give_way();
            let count = unknown.len() as f32;
            for (at, (clip, key)) in unknown.into_iter().enumerate() {
                // Another part of a clip measured just now.
                let (first, last) = shown_frames(&clip, rate);
                let again = known.iter().find(|(_, of, shake)| *of == key && shake.covers(first, last));
                if let Some(shake) = again.map(|(.., shake)| shake.clone()) {
                    known.push((clip.id, key, shake));
                    continue;
                }
                let told = |share: f32| {
                    let done = (at as f32 + share) / count * 1000.0;
                    measuring.done.store(done as u32, Ordering::Relaxed);
                    !measuring.given_up.load(Ordering::Relaxed)
                };
                match measured_shake(&clip, folder.as_deref(), rate, &told)? {
                    Some(shake) => known.push((clip.id, key, shake)),
                    None => return Ok(None),
                }
            }
            Ok(Some(known))
        };
        off_thread(work, |found| SteadyAction::Measured(found).into())
    }

    /// Takes out shake now known.
    fn steady_found(&mut self, found: Found) -> Task<Message> {
        let timeline = self.history.timeline();
        let mut edits = Vec::new();
        for (id, key, shake) in found {
            // Removed or given another file while it was measured: only kept, then.
            if let Some((_, clip, _)) = timeline.clip(id)
                && self.steady_key(clip).as_ref() == Some(&key)
            {
                let set = clip.steady.as_ref().map_or(Smoothing::USUAL, Steady::set);
                let steady = Steady::new(shake.clone(), set);
                edits.push(Edit::SetSteady { clip: id, steady: Some(steady) });
            }
            self.steady_tab.kept.retain(|(of, kept)| *of != key || *kept != shake);
            self.steady_tab.kept.push((key, shake));
        }
        let over = self.steady_tab.kept.len().saturating_sub(KEPT);
        self.steady_tab.kept.drain(..over);
        if edits.is_empty() {
            return Task::none();
        }
        self.edit(&Edit::Many { label: "Stabilize", edits })
    }

    /// Changes how the shake is taken out of each clip selected, where it is.
    fn steady_changed(&self, change: impl Fn(Smoothing) -> Smoothing) -> Option<Edit> {
        self.each_selected("Stabilize", |clip, _| {
            let steady = clip.steady.as_ref()?;
            let steady = Some(steady.with(change(steady.set())));
            Some(Edit::SetSteady { clip: clip.id, steady })
        })
    }

    /// Shows `edit` while its slider is dragged.
    fn drag_steady(&mut self, edit: Option<Edit>) {
        let Some(edit) = edit else {
            return;
        };
        let mut timeline = self.history.timeline().clone();
        if timeline.apply(&edit).is_ok() {
            self.steady_tab.drag = Some(edit);
            self.preview = Some(Preview { timeline, look_at: None });
            self.place_again();
        }
    }

    pub(super) fn steady_action(&mut self, action: SteadyAction) -> Task<Message> {
        match action {
            SteadyAction::On => return self.steady_on(),
            SteadyAction::GivenUp => {
                if let Some(measuring) = &self.steady_tab.measuring {
                    measuring.given_up.store(true, Ordering::Relaxed);
                }
            }
            SteadyAction::Measured(found) => {
                self.steady_tab.measuring = None;
                match found {
                    Ok(Some(found)) => return self.steady_found(found),
                    Ok(None) => {}
                    Err(error) => self.notice = Some(error),
                }
            }
            SteadyAction::Off => {
                let edit = self.each_selected("Stabilize", |clip, _| {
                    clip.steady.as_ref()?;
                    Some(Edit::SetSteady { clip: clip.id, steady: None })
                });
                // A project opened with it on: what was measured is kept to turn it on again.
                let timeline = self.history.timeline();
                let clips = self.selected.iter().filter_map(|id| Some(timeline.clip(*id)?.1));
                let known: Vec<_> = clips
                    .filter_map(|clip| Some((self.steady_key(clip)?, clip.steady.as_ref()?.shake().clone())))
                    .collect();
                for (key, shake) in known {
                    if !self.steady_tab.kept.iter().any(|(of, kept)| *of == key && *kept == shake) {
                        self.steady_tab.kept.push((key, shake));
                    }
                }
                if let Some(edit) = edit {
                    return self.edit(&edit);
                }
            }
            SteadyAction::Smooth(smooth) => {
                let edit = self.steady_changed(|now| Smoothing { smooth, ..now });
                self.drag_steady(edit);
            }
            SteadyAction::Most(most) => {
                let edit = self.steady_changed(|now| Smoothing { most, ..now });
                self.drag_steady(edit);
            }
            SteadyAction::StillToggled => {
                let timeline = self.history.timeline();
                let lead = self.selected_clip().and_then(|id| timeline.clip(id));
                let still = lead.and_then(|(_, clip, _)| clip.steady.as_ref()).is_some_and(|steady| !steady.set().still);
                if let Some(edit) = self.steady_changed(|now| Smoothing { still, ..now }) {
                    return self.edit(&edit);
                }
            }
            SteadyAction::PartToggled(part) => {
                let timeline = self.history.timeline();
                let lead = self.selected_clip().and_then(|id| timeline.clip(id));
                let Some(steady) = lead.and_then(|(_, clip, _)| clip.steady.as_ref()) else {
                    return Task::none();
                };
                let on = !*part.of(&mut steady.set().parts);
                let edit = self.steady_changed(|now| {
                    let mut parts = now.parts;
                    *part.of(&mut parts) = on;
                    // With none at all it would do nothing: that is what Off is for.
                    if parts.is_none() { now } else { Smoothing { parts, ..now } }
                });
                if let Some(edit) = edit {
                    return self.edit(&edit);
                }
            }
            SteadyAction::Released => {
                self.preview = None;
                if let Some(edit) = self.steady_tab.drag.take() {
                    return self.edit(&edit);
                }
            }
        }
        Task::none()
    }

    /// Its part of the Clip tab; None for what no camera took.
    pub(super) fn steady_controls(&self, clip: &Clip) -> Option<Element<'_, Message>> {
        if !can_steady(clip) {
            return None;
        }
        // While a slider is dragged, as it is being set.
        let timeline = self.preview.as_ref().map_or(self.history.timeline(), |preview| &preview.timeline);
        let steady = timeline.clip(clip.id).map_or(clip, |(_, clip, _)| clip).steady.as_ref();
        let small = |words: String| ui_text(words).size(theme::text_size(DETAIL_TEXT_SIZE));
        let dim = |words: String| small(words).font(theme::small_font()).color(theme::TEXT_DIM);
        let measuring = self.steady_tab.measuring.as_ref();
        let switch = match (measuring, steady) {
            (Some(_), _) => button(small("Cancel".into())).on_press(SteadyAction::GivenUp.into()),
            (None, Some(_)) => button(small("On".into())).style(theme::on).on_press(SteadyAction::Off.into()),
            (None, None) => button(small("Off".into())).style(theme::normal).on_press(SteadyAction::On.into()),
        };
        let head = row![section("Stabilize".to_string()), iced::widget::space().width(Fill), switch].align_y(Center);
        let mut rows = column![head].spacing(8);
        if let Some(measuring) = measuring {
            let done = measuring.done.load(Ordering::Relaxed) / 10;
            return Some(rows.push(dim(format!("Finding out how the camera moved: {done}%"))).into());
        }
        let Some(steady) = steady else {
            let about = "Takes the shake out of handheld pictures, enlarging them a little to hide the edges.";
            return Some(rows.push(dim(about.into())).into());
        };
        let line = |label: &'static str, slider: Element<'static, Message>, value: String| {
            row![dim(label.into()).width(LABEL_WIDTH), slider, small(value).width(VALUE_WIDTH)].spacing(8).align_y(Center)
        };
        let set = steady.set();
        let part = |part: Part, words: &'static str, about: &'static str| {
            let on = *part.of(&mut set.parts.clone());
            let switch = button(small(words.into()))
                .padding([4, 8])
                .style(if on { theme::on } else { theme::normal })
                .on_press(SteadyAction::PartToggled(part).into());
            hint(switch, about)
        };
        rows = rows.push(
            row![
                part(Part::Position, "Position", "Smooths moving left, right, up and down"),
                part(Part::Rotation, "Rotation", "Smooths tilting to one side or the other"),
                part(Part::Warp, "Warp", "Smooths changes of size, and bends parts of the picture by themselves"),
            ]
            .spacing(4)
            .wrap(),
        );
        if !set.still {
            let smooth = slider(Smoothing::SMOOTHS, set.smooth, |smooth| SteadyAction::Smooth(smooth).into())
                .step(0.05_f32)
                .on_release(SteadyAction::Released.into());
            rows = rows.push(line("Smoothness", smooth.into(), format!("{:.2} s", set.smooth)));
        }
        let most = slider(Smoothing::MOSTS, set.most, |most| SteadyAction::Most(most).into())
            .step(0.01_f32)
            .on_release(SteadyAction::Released.into());
        rows = rows.push(line("Most zoom", most.into(), format!("{:.0}%", set.most * 100.0)));
        let still = button(small("Hold still".into()))
            .padding([4, 8])
            .style(if set.still { theme::on } else { theme::normal })
            .on_press(SteadyAction::StillToggled.into());
        rows = rows.push(hint(still, "As if the camera stood on a tripod, for pictures not meant to move"));
        rows = rows.push(dim(format!("Enlarged to {:.0}%.", steady.zoom() * 100.0)));
        if steady.wants_zoom() {
            rows = rows.push(dim("Some of the shake stays: more zoom would take out more.".into()));
        }
        if self.is_past_measured(clip) {
            let again = button(small("Measure again".into())).padding([4, 8]).on_press(SteadyAction::On.into());
            let why = if set.parts.warp && !steady.shake().has_bends() {
                "This was measured before there was warping."
            } else {
                "The clip now shows a part that was not measured."
            };
            rows = rows.push(dim(why.into())).push(again);
        }
        Some(rows.into())
    }
}
