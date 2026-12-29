//! A menu opened where something is right-clicked. It is an overlay of what it belongs to, so it
//! works in any window and in lists that scroll, and is kept wholly inside the window.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use iced::keyboard::{self, key};
use iced::{Element, Event, Length, Point, Rectangle, Size, Theme, Vector, mouse, touch};

/// The least left between the menu and the window's edges.
const MARGIN: f32 = 4.0;

/// `content`, which opens `menu` at the pointer when right-clicked; without one, it is `content`
/// alone. A press in the menu that does something closes it, as a press elsewhere and Escape do.
pub fn context_menu<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    menu: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(ContextMenu {
        shows: menu.is_some(),
        parts: [content.into(), menu.unwrap_or_else(|| iced::widget::space().into())],
    })
}

struct ContextMenu<'a, Message> {
    shows: bool,
    /// The content, then the menu.
    parts: [Element<'a, Message>; 2],
}

/// Where the menu is open, from the content's corner.
#[derive(Default)]
struct State {
    open: Option<Vector>,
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
        if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) = event {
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
                menu,
                tree: menu_tree,
            }))),
            _ => content.as_widget_mut().overlay(content_tree, layout, renderer, viewport, translation),
        }
    }
}

/// The menu while it is open.
struct Opened<'a, 'b, Message> {
    at: Point,
    open: &'b mut Option<Vector>,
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
            close = !inner.is_empty();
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
