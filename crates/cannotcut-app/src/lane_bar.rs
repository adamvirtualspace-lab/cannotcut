//! The scroll bar at the left of the timeline, before the tracks' buttons, for when there are
//! more tracks than room: drag its thumb, press above or below it, or turn the wheel over it,
//! to bring other tracks in. And [`Scrolled`], which moves the buttons along with the lanes.

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use iced::mouse;
use iced::widget::canvas::{self, Frame, Path};
use iced::{Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

use crate::Message;
use crate::timeline_panel::{LANE_GAP, RULER_HEIGHT};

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
    fn dragging_the_thumb_scrolls_all_the_way() {
        let bar = LaneBar { scrolled: 0.0, most: 200.0 };
        let (top, length) = LaneBar::groove(BAR);
        let (_, height) = bar.thumb(BAR).unwrap();
        assert_eq!(bar.scrolled_at(top - 50.0, BAR), 0.0);
        assert!((bar.scrolled_at(top + (length - height) / 2.0, BAR) - 100.0).abs() < 0.01);
        assert_eq!(bar.scrolled_at(top + length, BAR), 200.0);
    }
}
