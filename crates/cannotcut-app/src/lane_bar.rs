//! The scroll bar between the tracks' buttons and their lanes, for when there are more tracks
//! than room (not at the window's edge, where pressing would size the window instead): drag
//! its thumb, press above or below it, or turn the wheel over it, to bring other tracks in. It
//! scrolls a lane at a time, so the lanes and their buttons always line up.

use iced::mouse;
use iced::widget::canvas::{self, Frame, Path};
use iced::{Color, Event, Point, Rectangle, Renderer, Size, Theme};

use crate::Message;
use crate::timeline_panel::{LANE_GAP, RULER_HEIGHT, wheel_lanes};

/// How wide the bar is.
pub const LANE_BAR_WIDTH: f32 = 12.0;
/// The thumb is never shorter than this, to be easy to take hold of.
const LEAST_THUMB: f32 = 24.0;
/// Room around the thumb, inside the bar.
const INSET: f32 = 2.0;

pub struct LaneBar {
    /// How many tracks there are, and how many lanes are in sight at once.
    pub tracks: usize,
    pub shown: usize,
    /// Lanes at the top out of sight, already kept within what can be scrolled.
    pub first: usize,
}

#[derive(Default)]
pub struct State {
    /// While the thumb is held: how far below its top it was taken hold of.
    grab: Option<f32>,
    hover: bool,
    wheel_rest: f32,
}

impl LaneBar {
    fn most(&self) -> usize {
        self.tracks.saturating_sub(self.shown)
    }

    /// Where the thumb can go: the bar below the ruler.
    fn groove(bounds: Size) -> (f32, f32) {
        let top = RULER_HEIGHT + LANE_GAP;
        (top, (bounds.height - top - INSET).max(0.0))
    }

    /// The thumb's top and height, in a bar `bounds` big; none when everything is in sight.
    fn thumb(&self, bounds: Size) -> Option<(f32, f32)> {
        let most = self.most();
        if most == 0 {
            return None;
        }
        let (top, length) = Self::groove(bounds);
        let height = (length * self.shown as f32 / self.tracks as f32).clamp(LEAST_THUMB.min(length), length);
        let y = top + (length - height) * self.first.min(most) as f32 / most as f32;
        Some((y, height))
    }

    /// The lanes scrolled past with the thumb's top at `y`.
    fn first_at(&self, y: f32, bounds: Size) -> usize {
        let Some((_, height)) = self.thumb(bounds) else {
            return 0;
        };
        let (top, length) = Self::groove(bounds);
        let room = (length - height).max(1.0);
        let share = ((y - top) / room).clamp(0.0, 1.0);
        (share * self.most() as f32).round() as usize
    }

    fn scrolled(&self, first: usize) -> Option<canvas::Action<Message>> {
        (first != self.first).then(|| canvas::Action::publish(Message::TracksScrolled(first)))
    }
}

impl canvas::Program<Message> for LaneBar {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                let (y, height) = self.thumb(bounds.size())?;
                let grab = if (y..y + height).contains(&at.y) {
                    at.y - y
                } else {
                    // Pressed beside the thumb: it jumps there, centred on the pointer, and
                    // can be dragged on from there.
                    height / 2.0
                };
                state.grab = Some(grab);
                let first = self.first_at(at.y - grab, bounds.size());
                let action = self.scrolled(first).unwrap_or_else(canvas::Action::request_redraw);
                Some(action.and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(grab) = state.grab {
                    let at = cursor.land().position()?;
                    let first = self.first_at(at.y - bounds.y - grab, bounds.size());
                    return Some(self.scrolled(first)?.and_capture());
                }
                let hover = cursor.is_over(bounds);
                (hover != state.hover).then(|| {
                    state.hover = hover;
                    canvas::Action::request_redraw()
                })
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.grab.take()?;
                Some(canvas::Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                cursor.position_in(bounds)?;
                let lanes = wheel_lanes(*delta, &mut state.wheel_rest);
                let first = crate::timeline_panel::scrolled_by(self.first, lanes, self.most());
                Some(self.scrolled(first).unwrap_or_else(canvas::Action::request_redraw).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        if let Some((y, height)) = self.thumb(bounds.size()) {
            let (top, length) = Self::groove(bounds.size());
            let width = LANE_BAR_WIDTH - 2.0 * INSET;
            let groove = Path::rounded_rectangle(
                Point::new(INSET, top),
                Size::new(width, length),
                (width / 2.0).into(),
            );
            frame.fill(&groove, Color::from_rgba(1.0, 1.0, 1.0, 0.06));
            let held = state.grab.is_some();
            let alpha = if held { 0.7 } else if state.hover { 0.5 } else { 0.32 };
            let thumb = Path::rounded_rectangle(
                Point::new(INSET, y),
                Size::new(width, height),
                (width / 2.0).into(),
            );
            frame.fill(&thumb, Color::from_rgba(1.0, 1.0, 1.0, alpha));
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        let over = cursor.position_in(bounds).is_some() && self.thumb(bounds.size()).is_some();
        if state.grab.is_some() || over {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: Size = Size::new(LANE_BAR_WIDTH, 300.0);

    #[test]
    fn the_thumb_shows_how_much_is_in_sight_and_where() {
        let bar = |first| LaneBar { tracks: 10, shown: 5, first };
        let (top, length) = LaneBar::groove(BAR);
        let (y, height) = bar(0).thumb(BAR).unwrap();
        assert_eq!(y, top);
        assert!((height - length / 2.0).abs() < 0.01);
        let (y, height) = bar(5).thumb(BAR).unwrap();
        assert!((y + height - (top + length)).abs() < 0.01);
        // Everything in sight: no thumb.
        assert!(LaneBar { tracks: 4, shown: 5, first: 0 }.thumb(BAR).is_none());
    }

    #[test]
    fn a_press_above_the_thumb_brings_it_there() {
        use canvas::Program;
        let bar = LaneBar { tracks: 10, shown: 7, first: 3 };
        let bounds = Rectangle::new(Point::new(1000.0, 400.0), Size::new(LANE_BAR_WIDTH, 368.0));
        let mut state = State::default();
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let at = mouse::Cursor::Available(Point::new(1006.0, 465.0));
        let action = bar.update(&mut state, &press, bounds, at);
        let (message, ..) = action.expect("the press is taken").into_inner();
        let first = match message {
            Some(Message::TracksScrolled(first)) => Some(first),
            _ => None,
        };
        assert_eq!(first, Some(0));
    }

    #[test]
    fn dragging_the_thumb_scrolls_through_every_lane() {
        let bar = LaneBar { tracks: 10, shown: 5, first: 0 };
        let (top, length) = LaneBar::groove(BAR);
        let (_, height) = bar.thumb(BAR).unwrap();
        assert_eq!(bar.first_at(top - 50.0, BAR), 0);
        assert_eq!(bar.first_at(top + (length - height) / 2.0, BAR), 3);
        assert_eq!(bar.first_at(top + length, BAR), 5);
    }
}
