//! The values beside the sliders in Details, as boxes to type in: type 200 for 200%, or do sums
//! as in a game engine's editor, `120*2` making 240. Enter, or clicking anywhere else, puts the
//! value in; Esc gives it up.
//!
//! What is typed is a number in the units shown (a percent, degrees, seconds), with + - * /
//! and brackets; the units' own marks (%, °, s, x) are passed over, so `120%*2` is `120*2`.

use crate::film_tools::PauseNumber;
use crate::sound_tab::DipNumber;
use cannotcut_timeline::{Edge, Field, GradeProperty, MOST_BLUR, Property, StyleProperty, TextProperty};
use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell};
use iced::keyboard::{self, key};
use iced::widget::text_input;
use iced::{Background, Border, Color, Element, Event, Length, Rectangle, Size, Theme, mouse};

use crate::color_wheel::Ink;
use crate::{Message, theme};

/// One of the values that can be typed in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumberKey {
    Transform(Property),
    Grade(GradeProperty),
    Style(StyleProperty),
    Text(TextProperty),
    TitleSize,
    TitleWrap,
    PlateWidth,
    PlateHeight,
    /// How round one of a shape's corners is, or with none, all of them.
    PlateRound(Option<usize>),
    /// A channel of one of the clip's colours: red, green or blue, 0 to 255.
    Channel(Ink, usize),
    Saturation(Ink),
    Brightness(Ink),
    Volume,
    TrackVolume(usize),
    Pitch,
    SoftenS,
    SoftenP,
    FadeIn,
    FadeOut,
    Loudness,
    Dip(DipNumber),
    Pause(PauseNumber),
    CanvasWidth,
    CanvasHeight,
    Speed,
    /// Those of a clip's way in, or out.
    TransitionLength(Edge),
    Softness(Edge),
    Flash(Edge),
    TransitionBlur(Edge),
    Light,
}

impl NumberKey {
    /// What the value is multiplied by to be shown: 100 for those shown as percents.
    pub fn factor(self) -> f32 {
        match self {
            Self::Transform(Property::Rotation | Property::SkewX | Property::SkewY) => 1.0,
            Self::Transform(_) => 100.0,
            Self::Grade(property) => match property.setting().key {
                "hue" | "exposure" => 1.0,
                _ => 100.0,
            },
            Self::Style(StyleProperty::ShadowAngle | StyleProperty::InnerShadowAngle) => 1.0,
            Self::Style(_) => 100.0,
            Self::Text(property) => match property.field {
                Field::Duration | Field::Rotation => 1.0,
                _ => 100.0,
            },
            Self::TitleSize | Self::TitleWrap | Self::Volume | Self::TrackVolume(_) | Self::SoftenS | Self::SoftenP | Self::Softness(_) | Self::Flash(_) => 100.0,
            Self::PlateWidth | Self::PlateHeight | Self::PlateRound(_) | Self::Saturation(_) | Self::Brightness(_) => 100.0,
            Self::Channel(..) => 1.0,
            Self::TransitionBlur(_) => 100.0 / MOST_BLUR,
            Self::Dip(DipNumber::Under | DipNumber::Between) => 100.0,
            Self::Pitch | Self::FadeIn | Self::FadeOut | Self::Loudness | Self::Dip(_) | Self::Pause(_) => 1.0,
            Self::Speed | Self::TransitionLength(_) | Self::Light | Self::CanvasWidth | Self::CanvasHeight => 1.0,
        }
    }
}

/// The value `typed` works out to, in the units shown; None when it is not a sum that works
/// out to a number.
pub fn evaluate(typed: &str) -> Option<f64> {
    let kept: Vec<char> = typed
        .chars()
        .map(|c| if c == ',' { '.' } else { c })
        .filter(|c| c.is_ascii_digit() || "+-*/().".contains(*c))
        .collect();
    let mut sum = Sum { chars: &kept, at: 0 };
    let value = sum.terms()?;
    (sum.at == kept.len() && value.is_finite()).then_some(value)
}

/// A sum being read: terms added and taken away, each factors multiplied and divided.
struct Sum<'a> {
    chars: &'a [char],
    at: usize,
}

impl Sum<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn terms(&mut self) -> Option<f64> {
        let mut value = self.factors()?;
        while let Some(sign @ ('+' | '-')) = self.peek() {
            self.at += 1;
            let next = self.factors()?;
            value = if sign == '+' { value + next } else { value - next };
        }
        Some(value)
    }

    fn factors(&mut self) -> Option<f64> {
        let mut value = self.one()?;
        while let Some(sign @ ('*' | '/')) = self.peek() {
            self.at += 1;
            let next = self.one()?;
            value = if sign == '*' { value * next } else { value / next };
        }
        Some(value)
    }

    fn one(&mut self) -> Option<f64> {
        match self.peek()? {
            '-' => {
                self.at += 1;
                Some(-self.one()?)
            }
            '+' => {
                self.at += 1;
                self.one()
            }
            '(' => {
                self.at += 1;
                let value = self.terms()?;
                (self.peek() == Some(')')).then(|| self.at += 1)?;
                Some(value)
            }
            _ => {
                let start = self.at;
                while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
                    self.at += 1;
                }
                self.chars[start..self.at].iter().collect::<String>().parse().ok()
            }
        }
    }
}

/// The box for `key`: what is being typed in it, if it is, else `shown`.
pub fn number_box<'a>(key: NumberKey, shown: String, draft: Option<&(NumberKey, String)>, width: f32) -> Element<'a, Message> {
    let value = match draft {
        Some((typing, words)) if *typing == key => words.clone(),
        _ => shown,
    };
    let input = text_input("", &value)
        .on_input(move |words| Message::NumberTyped(key, words))
        .on_submit(Message::NumberCommitted)
        .font(theme::body_font())
        .size(theme::text_size(crate::panels::DETAIL_TEXT_SIZE))
        .padding([1, 3])
        .width(width)
        .style(style);
    Element::new(Watched { input: input.into() })
}

/// Plain words until pointed at or typed in.
fn style(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let (background, border) = match status {
        text_input::Status::Focused { .. } => (theme::WINDOW, theme::accent()),
        text_input::Status::Hovered => (theme::RAISED, theme::LINE),
        text_input::Status::Active | text_input::Status::Disabled => (Color::TRANSPARENT, Color::TRANSPARENT),
    };
    text_input::Style {
        background: Background::Color(background),
        border: Border { color: border, width: 1.0, radius: 3.0.into() },
        icon: theme::TEXT_DIM,
        placeholder: theme::TEXT_DIM,
        value: theme::TEXT,
        selection: Color { a: 0.45, ..theme::accent() },
    }
}

/// A text box that also says when it stops being typed in: by Esc, which gives the value up,
/// or by a click elsewhere, which puts it in.
struct Watched<'a> {
    input: Element<'a, Message>,
}

type Paragraph = <iced::Renderer as iced::advanced::text::Renderer>::Paragraph;

fn focused(tree: &Tree) -> bool {
    tree.state.downcast_ref::<text_input::State<Paragraph>>().is_focused()
}

impl Widget<Message, Theme, iced::Renderer> for Watched<'_> {
    fn size(&self) -> Size<Length> {
        self.input.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.input.as_widget().size_hint()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.input)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.input));
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        self.input.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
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
        self.input
            .as_widget()
            .draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer, operation: &mut dyn Operation) {
        self.input
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
        let was = focused(&tree.children[0]);
        let escape = matches!(
            event,
            Event::Keyboard(keyboard::Event::KeyPressed { key: keyboard::Key::Named(key::Named::Escape), .. })
        );
        if was && escape {
            shell.publish(Message::NumberCancelled);
        }
        self.input.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if was && !focused(&tree.children[0]) && !escape {
            shell.publish(Message::NumberCommitted);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.input
            .as_widget()
            .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_work_out_as_in_school() {
        assert_eq!(evaluate("200"), Some(200.0));
        assert_eq!(evaluate("120*2"), Some(240.0));
        assert_eq!(evaluate("120%*2"), Some(240.0));
        assert_eq!(evaluate("1+2*3"), Some(7.0));
        assert_eq!(evaluate("(1+2)*3"), Some(9.0));
        assert_eq!(evaluate("-45°"), Some(-45.0));
        assert_eq!(evaluate("+0.50"), Some(0.5));
        assert_eq!(evaluate("100/4-5"), Some(20.0));
        assert_eq!(evaluate("2 - -3"), Some(5.0));
        assert_eq!(evaluate("1,5 s"), Some(1.5));
        assert_eq!(evaluate("1.00x*2"), Some(2.0));
    }

    #[test]
    fn what_is_not_a_sum_is_refused() {
        assert_eq!(evaluate(""), None);
        assert_eq!(evaluate("abc"), None);
        assert_eq!(evaluate("2*"), None);
        assert_eq!(evaluate("(2+3"), None);
        assert_eq!(evaluate("1/0"), None);
        assert_eq!(evaluate("1..2"), None);
    }
}
