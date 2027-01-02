//! A menu opened where something is right-clicked, or under a button held down. It is an overlay of what it belongs to, so it
//! works in any window and in lists that scroll, and is kept wholly inside the window.

use std::time::{Duration, Instant};

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use iced::keyboard::{self, key};
use iced::{Element, Event, Length, Point, Rectangle, Size, Theme, Vector, mouse, touch, window};

/// The least left between the menu and the window's edges.
const MARGIN: f32 = 4.0;
/// How long something is held down before its menu opens.
const HOLD: Duration = Duration::from_millis(350);

/// `content`, which opens `menu` at the pointer when right-clicked; without one, it is `content`
/// alone. A press in the menu that does something closes it, as a press elsewhere and Escape do.
pub fn context_menu<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    menu: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(ContextMenu {
        shows: menu.is_some(),
        held: false,
        parts: [content.into(), menu.unwrap_or_else(|| iced::widget::space().into())],
    })
}

/// `content`, a button which opens `menu` under it when held down; that is then no click of it.
/// The menu stays open while it is used, until a press elsewhere or Escape.
pub fn hold_menu<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    menu: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(ContextMenu { shows: true, held: true, parts: [content.into(), menu.into()] })
}

struct ContextMenu<'a, Message> {
    shows: bool,
    /// Opened by holding the content down, and not closed by what is done in it.
    held: bool,
    /// The content, then the menu.
    parts: [Element<'a, Message>; 2],
}

/// Where the menu is open, from the content's corner.
#[derive(Default)]
struct State {
    open: Option<Vector>,
    /// When the press began that may turn out to be held.
    since: Option<Instant>,
}

impl<Message> Widget<Message, Theme, iced::Renderer> for ContextMenu<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
    }

    fn size(&self) -> Size<Length> {
        self.parts[0].as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        self.parts[0].as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.parts[0].as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        // Before the content: which menu it is can depend on what the content makes of the press.
        if self.held {
            self.watch_hold(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
        } else if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) = event {
            let corner = layout.position();
            let open = cursor.position_over(layout.bounds()).map(|at| at - corner);
            let state = tree.state.downcast_mut::<State>();
            if state.open != open {
                state.open = open;
                shell.invalidate_layout();
                shell.request_redraw();
            }
        }
        self.parts[0].as_widget_mut().update(
            &mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.parts[0].as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.parts[0].as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        let state = tree.state.downcast_mut::<State>();
        let [content, menu] = &mut self.parts;
        let [content_tree, menu_tree] = &mut tree.children[..] else {
            return None;
        };
        match state.open {
            Some(from) if self.shows => Some(overlay::Element::new(Box::new(Opened {
                at: layout.position() + from + translation,
                open: &mut state.open,
                stays: self.held,
                menu,
                tree: menu_tree,
            }))),
            _ => content.as_widget_mut().overlay(content_tree, layout, renderer, viewport, translation),
        }
    }
}

impl<Message> ContextMenu<'_, Message> {
    /// Opens the menu once a press on the content has lasted long enough.
    #[allow(clippy::too_many_arguments)]
    fn watch_hold(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. })
                if cursor.is_over(bounds) =>
            {
                let now = Instant::now();
                state.since = Some(now);
                shell.request_redraw_at(window::RedrawRequest::At(now + HOLD));
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. }) => state.since = None,
            Event::Window(window::Event::RedrawRequested(_)) => match state.since {
                Some(since) if since.elapsed() < HOLD => {
                    shell.request_redraw_at(window::RedrawRequest::At(since + HOLD));
                }
                Some(_) => {
                    state.since = None;
                    if !cursor.is_over(bounds) {
                        return;
                    }
                    state.open = Some(Vector::new(0.0, bounds.height + MARGIN));
                    // Let go of away from it, the button takes it for no click.
                    let let_go = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
                    let mut messages = Vec::new();
                    self.parts[0].as_widget_mut().update(
                        &mut tree.children[0], &let_go, layout, mouse::Cursor::Unavailable, renderer, clipboard,
                        &mut Shell::new(&mut messages), viewport,
                    );
                    shell.invalidate_layout();
                    shell.request_redraw();
                }
                None => {}
            },
            _ => {}
        }
    }
}

/// The menu while it is open.
struct Opened<'a, 'b, Message> {
    at: Point,
    open: &'b mut Option<Vector>,
    /// Whether it stays when something is done in it.
    stays: bool,
    menu: &'b mut Element<'a, Message>,
    tree: &'b mut Tree,
}

/// Where a menu of `size` opened at `at` goes: right and down from there, or the other way where
/// the window ends.
fn placed(at: Point, size: Size, window: Size) -> Point {
    let along = |at: f32, size: f32, window: f32| {
        let at = if at + size > window - MARGIN { at - size } else { at };
        at.min(window - MARGIN - size).max(MARGIN)
    };
    Point::new(along(at.x, size.width, window.width), along(at.y, size.height, window.height))
}

impl<Message> overlay::Overlay<Message, Theme, iced::Renderer> for Opened<'_, '_, Message> {
    fn layout(&mut self, renderer: &iced::Renderer, bounds: Size) -> layout::Node {
        let limits = layout::Limits::new(Size::ZERO, bounds);
        let node = self.menu.as_widget_mut().layout(self.tree, renderer, &limits);
        let at = placed(self.at, node.size(), bounds);
        node.move_to(at)
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        if self.open.is_none() {
            return;
        }
        let bounds = layout.bounds();
        let over = cursor.is_over(bounds);
        let mut close = match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(key::Named::Escape), ..
            })
            | Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                let away = !over || matches!(event, Event::Keyboard(_));
                if away {
                    // It only closes the menu.
                    shell.capture_event();
                }
                away
            }
            // Another right-click goes on to what is there, which may have a menu of its own.
            Event::Mouse(mouse::Event::ButtonPressed(_) | mouse::Event::WheelScrolled { .. }) => !over,
            _ => false,
        };
        if !close {
            let mut messages = Vec::new();
            let mut inner = Shell::new(&mut messages);
            self.menu.as_widget_mut().update(
                self.tree, event, layout, cursor, renderer, clipboard, &mut inner, &bounds,
            );
            close = !self.stays && !inner.is_empty();
            shell.merge(inner, |message| message);
            if over && matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_) | mouse::Event::WheelScrolled { .. })) {
                shell.capture_event();
            }
        }
        if close {
            *self.open = None;
            shell.invalidate_layout();
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        self.menu.as_widget().draw(self.tree, renderer, theme, style, layout, cursor, &layout.bounds());
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
        // Never None over the menu: that would let the pointer through to what is under it.
        let inside = self.menu.as_widget().mouse_interaction(self.tree, layout, cursor, &layout.bounds(), renderer);
        if inside == mouse::Interaction::None { mouse::Interaction::Idle } else { inside }
    }

    fn index(&self) -> f32 {
        2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Message, button, track_volume};
    use iced::advanced::renderer::Headless;
    use iced_runtime::user_interface::{Cache, UserInterface};

    #[test]
    fn holding_the_mute_button_opens_its_volume_and_a_tap_mutes() {
        const WINDOW: Size = Size::new(320.0, 120.0);
        let _alone = crate::alone_on_the_gpu();
        let made = <iced::Renderer as Headless>::new(iced::Font::DEFAULT, iced::Pixels(16.0), Some("tiny-skia"));
        let mut renderer = iced::futures::executor::block_on(made).expect("a software renderer");
        let mute = button(iced::widget::text("M")).width(30.0).height(30.0).on_press(Message::ToggleMute(3));
        let held: Element<'_, Message> = hold_menu(mute, track_volume(3, 1.0, None));
        let mut interface = UserInterface::build(held, WINDOW, Cache::new(), &mut renderer);
        let mut send = |x: f32, y: f32, event: Event| {
            let mut messages = Vec::new();
            let mut clipboard = iced::advanced::clipboard::Null;
            let cursor = mouse::Cursor::Available(Point::new(x, y));
            interface.update(&[event], cursor, &mut renderer, &mut clipboard, &mut messages);
            messages
        };
        let down = || Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let up = || Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        let redraw = || Event::Window(window::Event::RedrawRequested(Instant::now()));
        let moved = |x, y| Event::Mouse(mouse::Event::CursorMoved { position: Point::new(x, y) });
        let muted = |messages: &[Message]| matches!(messages, [Message::ToggleMute(3)]);

        // A tap mutes, and opens nothing.
        assert!(send(10.0, 10.0, down()).is_empty());
        assert!(send(10.0, 10.0, redraw()).is_empty());
        assert!(muted(&send(10.0, 10.0, up())));
        std::thread::sleep(HOLD + Duration::from_millis(20));
        send(10.0, 10.0, redraw());
        assert!(send(100.0, 52.0, down()).is_empty());
        send(100.0, 52.0, up());

        // Held, it opens the slider, and letting go does not mute.
        send(10.0, 10.0, down());
        std::thread::sleep(HOLD + Duration::from_millis(20));
        send(10.0, 10.0, redraw());
        assert!(send(10.0, 10.0, up()).is_empty());
        // The slider is dragged, past the card's edge too, and stays for another go.
        for _ in 0..2 {
            let pressed = send(70.0, 52.0, down());
            assert!(matches!(pressed[..], [Message::TrackVolumeChanged(3, volume)] if volume < 1.0), "{}", pressed.len());
            let dragged = send(315.0, 110.0, moved(315.0, 110.0));
            assert!(matches!(dragged[..], [Message::TrackVolumeChanged(3, 2.0)]));
            assert!(matches!(send(315.0, 110.0, up())[..], [Message::TrackVolumeReleased]));
        }
        // A press elsewhere only closes it; the next one on the button mutes again.
        assert!(send(10.0, 10.0, down()).is_empty());
        assert!(send(10.0, 10.0, up()).is_empty());
        send(10.0, 10.0, down());
        assert!(muted(&send(10.0, 10.0, up())));
    }

    #[test]
    fn a_menu_stays_inside_the_window() {
        let (size, window) = (Size::new(200.0, 40.0), Size::new(800.0, 600.0));
        let at = |x, y| placed(Point::new(x, y), size, window);
        assert_eq!(at(100.0, 100.0), Point::new(100.0, 100.0));
        assert_eq!(at(700.0, 100.0), Point::new(500.0, 100.0));
        assert_eq!(at(100.0, 590.0), Point::new(100.0, 550.0));
        assert_eq!(at(0.0, 0.0), Point::new(MARGIN, MARGIN));
        // In a window smaller than the menu it starts at the corner.
        assert_eq!(placed(Point::new(50.0, 20.0), size, Size::new(100.0, 30.0)), Point::new(MARGIN, MARGIN));
    }
}
