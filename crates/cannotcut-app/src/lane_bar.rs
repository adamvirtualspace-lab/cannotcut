//! The scroll bar at the left of the timeline, before the tracks' buttons, for when there are
//! more tracks than room: drag its thumb, press above or below it, or turn the wheel over it,
//! to bring other tracks in. And [`Scrolled`], which moves the buttons along with the lanes.

use cannotcut_timeline::Edit;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use iced::keyboard::{self, key};
use iced::mouse;
use iced::widget::canvas::{self, Frame, Path};
use iced::{Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector, window};

use crate::Message;
use crate::timeline_panel::{Action, LANE_GAP, LANE_HEIGHT, RULER_HEIGHT};

/// How wide the bar is.
pub const LANE_BAR_WIDTH: f32 = 12.0;
/// The thumb is never shorter than this, to be easy to take hold of.
const LEAST_THUMB: f32 = 24.0;
/// Room around the thumb, inside the bar.
const INSET: f32 = 2.0;

pub struct LaneBar {
    /// How far down the lanes are scrolled, and the furthest they can be, in logical pixels.
    pub scrolled: f32,
    pub most: f32,
}

#[derive(Default)]
pub struct State {
    /// While the thumb is held: how far below its top it was taken hold of.
    grab: Option<f32>,
    hover: bool,
}

impl LaneBar {
    /// Where the thumb can go: the bar below the ruler.
    fn groove(bounds: Size) -> (f32, f32) {
        let top = RULER_HEIGHT + LANE_GAP;
        (top, (bounds.height - top - INSET).max(0.0))
    }

    /// The thumb's top and height, in a bar `bounds` big; none when everything is in sight.
    fn thumb(&self, bounds: Size) -> Option<(f32, f32)> {
        if self.most <= 0.0 {
            return None;
        }
        let (top, length) = Self::groove(bounds);
        let shown = (bounds.height - RULER_HEIGHT).max(0.0);
        let height = (length * shown / (shown + self.most)).clamp(LEAST_THUMB.min(length), length);
        let y = top + (length - height) * (self.scrolled / self.most).clamp(0.0, 1.0);
        Some((y, height))
    }

    /// How far down the lanes are with the thumb's top at `y`.
    fn scrolled_at(&self, y: f32, bounds: Size) -> f32 {
        let Some((_, height)) = self.thumb(bounds) else {
            return 0.0;
        };
        let (top, length) = Self::groove(bounds);
        let room = (length - height).max(1.0);
        ((y - top) / room).clamp(0.0, 1.0) * self.most
    }

    fn scroll_to(&self, down: f32) -> Option<canvas::Action<Message>> {
        (down != self.scrolled).then(|| canvas::Action::publish(Message::TracksScrolled(down)))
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
                let down = self.scrolled_at(at.y - grab, bounds.size());
                let action = self.scroll_to(down).unwrap_or_else(canvas::Action::request_redraw);
                Some(action.and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(grab) = state.grab {
                    let at = cursor.land().position()?;
                    let down = self.scrolled_at(at.y - bounds.y - grab, bounds.size());
                    return Some(self.scroll_to(down)?.and_capture());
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
                Some(canvas::Action::publish(Message::TracksWheel(*delta, self.most)).and_capture())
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

/// How wide the column of handles that move tracks is.
pub const TRACK_GRIP_WIDTH: f32 = 18.0;
/// A dot of a handle, and from one to the next.
const DOT: f32 = 3.0;
const DOT_STEP: f32 = 6.0;
/// A track dragged this near the top or bottom scrolls the lanes, this many pixels a frame.
const SCROLL_ZONE: f32 = 14.0;
const SCROLL_STEP: f32 = 5.0;

/// The handles left of the tracks' buttons: one shows on the track the pointer is on, to drag
/// it up or down among the others. The timeline shows the new order as it goes; Esc gives up.
pub struct TrackGrips {
    pub tracks: usize,
    /// As in [`LaneBar`].
    pub scrolled: f32,
    pub most: f32,
    /// How far the lanes go on from this column's left edge.
    pub reach: f32,
}

#[derive(Default)]
pub struct GripState {
    /// The lane the pointer is on, 0 the top one.
    hover: Option<usize>,
    /// The track being moved, and where to: as they are counted from the bottom.
    drag: Option<(usize, usize)>,
}

impl TrackGrips {
    fn lane_top(&self, lane: usize) -> f32 {
        RULER_HEIGHT + LANE_GAP + lane as f32 * (LANE_HEIGHT + LANE_GAP) - self.scrolled
    }

    /// The lane at height `y`, if one shows there.
    fn lane_at(&self, y: f32) -> Option<usize> {
        let lane = ((y - self.lane_top(0)) / (LANE_HEIGHT + LANE_GAP)).floor();
        (y >= RULER_HEIGHT && lane >= 0.0 && (lane as usize) < self.tracks).then_some(lane as usize)
    }

    /// The lane nearest to height `y`.
    fn lane_near(&self, y: f32) -> usize {
        let lane = ((y - self.lane_top(0)) / (LANE_HEIGHT + LANE_GAP)).floor().max(0.0);
        (lane as usize).min(self.tracks.saturating_sub(1))
    }

    /// The top of the stack is the top lane.
    fn track_of(&self, lane: usize) -> usize {
        self.tracks.saturating_sub(1).saturating_sub(lane)
    }

    /// Takes the track held to height `y`: what to tell when that changes the order.
    fn drag_to(&self, state: &mut GripState, y: f32) -> Option<Action> {
        let (from, to) = state.drag.as_mut()?;
        let now = self.track_of(self.lane_near(y));
        (now != *to).then(|| {
            *to = now;
            if now == *from { Action::Cancel } else { Action::Preview(Edit::MoveTrack { from: *from, to: now }) }
        })
    }
}

impl canvas::Program<Message> for TrackGrips {
    type State = GripState;

    fn update(
        &self,
        state: &mut GripState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let tell = |action| canvas::Action::publish(Message::Timeline(action));
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let track = self.track_of(self.lane_at(cursor.position_in(bounds)?.y)?);
                state.drag = Some((track, track));
                Some(canvas::Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if state.drag.is_some() => {
                let y = cursor.land().position()?.y - bounds.y;
                let told = self.drag_to(state, y).map_or_else(canvas::Action::request_redraw, tell);
                Some(told.and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft) => {
                let lanes = Rectangle { width: self.reach, ..bounds };
                let hover = cursor.position_in(lanes).and_then(|at| self.lane_at(at.y));
                (hover != state.hover).then(|| {
                    state.hover = hover;
                    canvas::Action::request_redraw()
                })
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let (from, to) = state.drag.take()?;
                state.hover = Some(self.track_of(to));
                let ended = if from == to {
                    canvas::Action::request_redraw()
                } else {
                    tell(Action::Commit(Edit::MoveTrack { from, to }))
                };
                Some(ended.and_capture())
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(key::Named::Escape),
                ..
            }) if state.drag.take().is_some() => Some(tell(Action::Cancel).and_capture()),
            // Held near the top or bottom, the lanes scroll under it.
            Event::Window(window::Event::RedrawRequested(_)) if state.drag.is_some() => {
                let y = cursor.land().position()?.y - bounds.y;
                if let Some(action) = self.drag_to(state, y) {
                    return Some(tell(action));
                }
                let by = if y < RULER_HEIGHT + SCROLL_ZONE && self.scrolled > 0.0 {
                    -SCROLL_STEP
                } else if y > bounds.height - SCROLL_ZONE && self.scrolled < self.most {
                    SCROLL_STEP
                } else {
                    return None;
                };
                let down = (self.scrolled + by).clamp(0.0, self.most);
                Some(canvas::Action::publish(Message::TracksScrolled(down)))
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &GripState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let held = state.drag.map(|(_, to)| self.track_of(to));
        if let Some(lane) = held.or(state.hover).filter(|lane| *lane < self.tracks) {
            let color = if held.is_some() { crate::theme::accent() } else { crate::theme::TEXT_DIM };
            let left = (bounds.width - DOT_STEP - DOT) / 2.0;
            let top = self.lane_top(lane) + (LANE_HEIGHT - 2.0 * DOT_STEP - DOT) / 2.0;
            for (column, row) in (0..2).flat_map(|column| (0..3).map(move |row| (column, row))) {
                let at = Point::new(left + column as f32 * DOT_STEP, top + row as f32 * DOT_STEP);
                // None over the ruler, which lanes scrolled up go under.
                if at.y >= RULER_HEIGHT {
                    frame.fill_rectangle(at, Size::new(DOT, DOT), color);
                }
            }
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &GripState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.drag.is_some() {
            return mouse::Interaction::Grabbing;
        }
        match cursor.position_in(bounds).and_then(|at| self.lane_at(at.y)) {
            Some(_) => mouse::Interaction::Grab,
            None => mouse::Interaction::None,
        }
    }
}

/// `content` moved up by `up` logical pixels and cut off at the top and bottom, `height` tall.
/// What is cut off cannot be pressed.
pub(crate) struct Scrolled<'a> {
    content: Element<'a, Message>,
    up: f32,
    width: f32,
    height: f32,
}

impl<'a> Scrolled<'a> {
    pub fn new(content: impl Into<Element<'a, Message>>, up: f32, width: f32, height: f32) -> Self {
        let content = content.into();
        Self { content, up, width, height }
    }

    /// The pointer as the content is to see it: nowhere, unless over what shows of it.
    fn seen(bounds: Rectangle, cursor: mouse::Cursor) -> mouse::Cursor {
        if cursor.is_over(bounds) { cursor } else { mouse::Cursor::Unavailable }
    }
}

impl Widget<Message, Theme, Renderer> for Scrolled<'_> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.width), Length::Fixed(self.height))
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, _limits: &layout::Limits) -> layout::Node {
        let limits = layout::Limits::new(Size::ZERO, Size::new(self.width, f32::INFINITY));
        let content = self.content.as_widget_mut().layout(&mut tree.children[0], renderer, &limits);
        let content = content.move_to(Point::new(0.0, -self.up));
        layout::Node::with_children(Size::new(self.width, self.height), vec![content])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let content = layout.children().next().expect("it holds its content");
        self.content.as_widget_mut().operate(&mut tree.children[0], content, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let cursor = Self::seen(layout.bounds(), cursor);
        let content = layout.children().next().expect("it holds its content");
        self.content.as_widget_mut().update(
            &mut tree.children[0], event, content, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;

        let Some(shown) = layout.bounds().intersection(viewport) else {
            return;
        };
        let cursor = Self::seen(layout.bounds(), cursor);
        let content = layout.children().next().expect("it holds its content");
        renderer.with_layer(shown, |renderer| {
            self.content.as_widget().draw(
                &tree.children[0], renderer, theme, style, content, cursor, &shown,
            );
        });
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let cursor = Self::seen(layout.bounds(), cursor);
        let content = layout.children().next().expect("it holds its content");
        self.content.as_widget().mouse_interaction(&tree.children[0], content, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let content = layout.children().next().expect("it holds its content");
        self.content.as_widget_mut().overlay(
            &mut tree.children[0], content, renderer, viewport, translation,
        )
    }
}

impl<'a> From<Scrolled<'a>> for Element<'a, Message> {
    fn from(scrolled: Scrolled<'a>) -> Self {
        Element::new(scrolled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: Size = Size::new(LANE_BAR_WIDTH, 300.0);

    #[test]
    fn the_thumb_shows_how_much_is_in_sight_and_where() {
        // As much again out of sight as is in it.
        let most = BAR.height - RULER_HEIGHT;
        let bar = |scrolled| LaneBar { scrolled, most };
        let (top, length) = LaneBar::groove(BAR);
        let (y, height) = bar(0.0).thumb(BAR).unwrap();
        assert_eq!(y, top);
        assert!((height - length / 2.0).abs() < 0.01);
        let (y, height) = bar(most).thumb(BAR).unwrap();
        assert!((y + height - (top + length)).abs() < 0.01);
        // Everything in sight: no thumb.
        assert!(LaneBar { scrolled: 0.0, most: 0.0 }.thumb(BAR).is_none());
    }

    #[test]
    fn what_is_cut_off_does_not_see_the_pointer() {
        let shown = Rectangle::new(Point::new(0.0, 100.0), Size::new(80.0, 200.0));
        let at = |y| Scrolled::seen(shown, mouse::Cursor::Available(Point::new(10.0, y)));
        assert_eq!(at(99.0), mouse::Cursor::Unavailable);
        assert_eq!(at(101.0), mouse::Cursor::Available(Point::new(10.0, 101.0)));
    }

    #[test]
    fn a_press_above_the_thumb_brings_it_there() {
        use canvas::Program;
        let bar = LaneBar { scrolled: 132.0, most: 132.0 };
        let bounds = Rectangle::new(Point::new(1000.0, 400.0), Size::new(LANE_BAR_WIDTH, 368.0));
        let mut state = State::default();
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let at = mouse::Cursor::Available(Point::new(1006.0, 465.0));
        let action = bar.update(&mut state, &press, bounds, at);
        let (message, ..) = action.expect("the press is taken").into_inner();
        let down = match message {
            Some(Message::TracksScrolled(down)) => Some(down),
            _ => None,
        };
        assert_eq!(down, Some(0.0));
    }

    #[test]
    fn a_track_dragged_by_its_handle_goes_among_the_others() {
        use canvas::Program;
        let grips = TrackGrips { tracks: 3, scrolled: 0.0, most: 0.0, reach: 800.0 };
        let bounds = Rectangle::new(Point::new(100.0, 400.0), Size::new(TRACK_GRIP_WIDTH, 200.0));
        let mut state = GripState::default();
        let mut send = |event: mouse::Event, x: f32, lane: usize| {
            let at = Point::new(x, bounds.y + grips.lane_top(lane) + LANE_HEIGHT / 2.0);
            let action = grips.update(&mut state, &Event::Mouse(event), bounds, mouse::Cursor::Available(at));
            let told = action.and_then(|action| action.into_inner().0);
            let told = told.map(|message| match message {
                Message::Timeline(Action::Preview(edit)) => ("shown", Some(edit)),
                Message::Timeline(Action::Commit(edit)) => ("made", Some(edit)),
                Message::Timeline(Action::Cancel) => ("back", None),
                _ => panic!("something else"),
            });
            (told, state.hover)
        };
        let moved = mouse::Event::CursorMoved { position: Point::ORIGIN };
        let (press, release) = (
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        );
        // It shows with the pointer anywhere along the track; a press there is not on it.
        assert_eq!(send(moved, 500.0, 1), (None, Some(1)));
        assert_eq!(send(press, 500.0, 1).0, None);
        assert_eq!(send(moved, 500.0, 2), (None, Some(2)));
        // Held at the bottom track and taken to the top one, and past one on the way.
        send(press, 105.0, 2);
        let edit = |to| Some(Edit::MoveTrack { from: 0, to });
        assert_eq!(send(moved, 105.0, 1).0, Some(("shown", edit(1))));
        assert_eq!(send(moved, 105.0, 2).0, Some(("back", None)));
        assert_eq!(send(moved, 105.0, 0).0, Some(("shown", edit(2))));
        assert_eq!(send(release, 105.0, 0), (Some(("made", edit(2))), Some(0)));
    }

    #[test]
    fn dragging_the_thumb_scrolls_all_the_way() {
        let bar = LaneBar { scrolled: 0.0, most: 200.0 };
        let (top, length) = LaneBar::groove(BAR);
        let (_, height) = bar.thumb(BAR).unwrap();
        assert_eq!(bar.scrolled_at(top - 50.0, BAR), 0.0);
        assert!((bar.scrolled_at(top + (length - height) / 2.0, BAR) - 100.0).abs() < 0.01);
        assert_eq!(bar.scrolled_at(top + length, BAR), 200.0);
    }
}
