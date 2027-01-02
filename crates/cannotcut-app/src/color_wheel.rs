//! Choosing a colour by hand, for words and shapes, and any clip's shadows and lines: a wheel with the hues round it, paler
//! towards the middle, and the colour of any point of the screen.

use cannotcut_timeline::Style;
use iced::mouse;
use iced::widget::canvas::{self, Frame, Path, Stroke, gradient};
use iced::{Color, Event, Point, Rectangle, Renderer, Size, Theme, Vector};

use crate::Message;

/// Which of the selected clip's colours is chosen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ink {
    /// That of words or a shape.
    Fill,
    /// That of the word being spoken.
    Spoken,
    Shadow,
    Outline,
    InnerLine,
    InnerShadow,
    Backdrop,
}

impl Ink {
    /// Its colour in `style`; none for the words' or shape's own, which are not kept there.
    pub fn in_style(self, style: &mut Style) -> Option<&mut [u8; 3]> {
        match self {
            Self::Fill | Self::Spoken => None,
            Self::Shadow => Some(&mut style.shadow.color),
            Self::Outline => Some(&mut style.outline.color),
            Self::InnerLine => Some(&mut style.inner_line.color),
            Self::InnerShadow => Some(&mut style.inner_shadow.color),
            Self::Backdrop => Some(&mut style.backdrop.color),
        }
    }
}

/// The hue (in turns), saturation and brightness of a colour.
pub fn to_hsv([red, green, blue]: [u8; 3]) -> [f32; 3] {
    let [red, green, blue] = [red, green, blue].map(|channel| f32::from(channel) / 255.0);
    let high = red.max(green).max(blue);
    let spread = high - red.min(green).min(blue);
    if spread <= 0.0 {
        return [0.0, 0.0, high];
    }
    let sixth = if high == red {
        (green - blue) / spread
    } else if high == green {
        (blue - red) / spread + 2.0
    } else {
        (red - green) / spread + 4.0
    };
    [(sixth / 6.0).rem_euclid(1.0), spread / high, high]
}

pub fn from_hsv([hue, saturation, brightness]: [f32; 3]) -> [u8; 3] {
    let share = |value: f32| value.clamp(0.0, 1.0);
    cannotcut_timeline::hue_color(hue).map(|pure| {
        let paled = 1.0 + (pure - 1.0) * share(saturation);
        (paled * share(brightness) * 255.0).round() as u8
    })
}

/// The colour as it is chosen from: `kept` where that is this colour, as a grey says nothing of
/// its hue and black nothing at all.
pub fn chosen(color: [u8; 3], kept: [f32; 3]) -> [f32; 3] {
    if from_hsv(kept) == color { kept } else { to_hsv(color) }
}

/// Picks a hue and how strong it is; the brightness stays, unless it is none.
pub struct ColorWheel {
    pub ink: Ink,
    pub hsv: [f32; 3],
}

#[derive(Default)]
pub struct WheelState {
    held: bool,
    /// The wheel itself, which never changes.
    drawn: canvas::Cache,
}

impl ColorWheel {
    fn middle(size: Size) -> (Point, f32) {
        let radius = size.width.min(size.height) / 2.0 - 2.0;
        (Point::new(size.width / 2.0, size.height / 2.0), radius)
    }

    /// The colour at `at`; past the rim, that of the rim nearest to it.
    fn at(&self, at: Point, size: Size) -> [f32; 3] {
        let (middle, radius) = Self::middle(size);
        let (x, y) = (at.x - middle.x, middle.y - at.y);
        let out = x.hypot(y);
        // In the very middle there is no way to point: the hue stays.
        let hue = if out < 0.5 { self.hsv[0] } else { (y.atan2(x) / std::f32::consts::TAU).rem_euclid(1.0) };
        // From black, where every hue is black, as shadows start: at its brightest.
        let brightness = if self.hsv[2] <= 0.0 { 1.0 } else { self.hsv[2] };
        [hue, (out / radius).min(1.0), brightness]
    }
}

impl canvas::Program<Message> for ColorWheel {
    type State = WheelState;

    fn update(
        &self,
        state: &mut WheelState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let tell = |at| canvas::Action::publish(Message::ColorChanged(self.ink, self.at(at, bounds.size()))).and_capture();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                let (middle, radius) = Self::middle(bounds.size());
                if at.distance(middle) > radius + 2.0 {
                    return None;
                }
                state.held = true;
                Some(tell(at))
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if state.held => {
                let at = cursor.land().position()?;
                Some(tell(Point::new(at.x - bounds.x, at.y - bounds.y)))
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.held => {
                state.held = false;
                Some(canvas::Action::publish(Message::ColorReleased(self.ink)).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &WheelState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let (middle, radius) = Self::middle(bounds.size());
        let wheel = state.drawn.draw(renderer, bounds.size(), |frame| {
            const SLICES: usize = 90;
            for slice in 0..SLICES {
                let turn = |at: f32| {
                    let angle = at / SLICES as f32 * std::f32::consts::TAU;
                    Vector::new(angle.cos(), -angle.sin()) * radius
                };
                let (at, half) = (slice as f32, 0.5);
                let [red, green, blue] = cannotcut_timeline::hue_color(at / SLICES as f32);
                // Each a little into the next, so no seams show.
                let wedge = Path::new(|path| {
                    path.move_to(middle);
                    path.line_to(middle + turn(at - half));
                    path.line_to(middle + turn(at + half + 0.15));
                    path.close();
                });
                let fade = gradient::Linear::new(middle, middle + turn(at))
                    .add_stop(0.0, Color::WHITE)
                    .add_stop(1.0, Color::from_rgb(red, green, blue));
                frame.fill(&wedge, fade);
            }
        });
        let mut frame = Frame::new(renderer, bounds.size());
        let [hue, saturation, _] = self.hsv;
        let angle = hue * std::f32::consts::TAU;
        let at = middle + Vector::new(angle.cos(), -angle.sin()) * (radius * saturation.clamp(0.0, 1.0));
        let dot = Path::circle(at, 5.5);
        let [red, green, blue] = from_hsv(self.hsv);
        frame.fill(&dot, Color::from_rgb8(red, green, blue));
        frame.stroke(&dot, Stroke::default().with_color(Color::BLACK).with_width(4.0));
        frame.stroke(&dot, Stroke::default().with_color(Color::WHITE).with_width(2.0));
        vec![wheel, frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &WheelState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        let (middle, radius) = Self::middle(bounds.size());
        if state.held || cursor.position_in(bounds).is_some_and(|at| at.distance(middle) <= radius) {
            mouse::Interaction::Crosshair
        } else {
            mouse::Interaction::None
        }
    }
}

/// The colour the screen shows under the pointer; none where that cannot be told.
#[cfg(windows)]
pub fn under_pointer() -> Option<[u8; 3]> {
    #[repr(C)]
    #[derive(Default)]
    struct At {
        x: i32,
        y: i32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetCursorPos(point: *mut At) -> i32;
        fn GetDC(window: isize) -> isize;
        fn ReleaseDC(window: isize, context: isize) -> i32;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn GetPixel(context: isize, x: i32, y: i32) -> u32;
    }
    let mut at = At::default();
    // SAFETY: a plain struct filled in by Windows; the screen's context is given back.
    let read = unsafe {
        if GetCursorPos(&raw mut at) == 0 {
            return None;
        }
        let screen = GetDC(0);
        if screen == 0 {
            return None;
        }
        let read = GetPixel(screen, at.x, at.y);
        ReleaseDC(0, screen);
        read
    };
    let [red, green, blue, wrong] = read.to_le_bytes();
    (wrong == 0).then_some([red, green, blue])
}

#[cfg(not(windows))]
pub fn under_pointer() -> Option<[u8; 3]> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_come_back_from_the_wheel_as_they_were() {
        for red in (0..=255).step_by(15) {
            for green in (0..=255).step_by(15) {
                for blue in (0..=255).step_by(15) {
                    let color = [red as u8, green as u8, blue as u8];
                    assert_eq!(from_hsv(to_hsv(color)), color);
                }
            }
        }
        assert_eq!(to_hsv([255, 0, 0]), [0.0, 1.0, 1.0]);
        assert_eq!(from_hsv([1.0 / 3.0, 1.0, 1.0]), [0, 255, 0]);
    }

    #[test]
    fn a_hue_is_kept_through_black_and_grey() {
        assert_eq!(chosen([0, 0, 0], [0.6, 0.8, 0.0]), [0.6, 0.8, 0.0]);
        assert_eq!(chosen([255, 255, 255], [0.6, 0.0, 1.0])[0], 0.6);
        // Another clip's colour is its own.
        assert_eq!(chosen([255, 0, 0], [0.6, 0.8, 0.0]), [0.0, 1.0, 1.0]);
    }

    #[test]
    fn the_wheel_gives_what_is_drawn_there() {
        let wheel = ColorWheel { ink: Ink::Fill, hsv: [0.3, 0.5, 0.7] };
        let size = Size::new(104.0, 104.0);
        assert_eq!(wheel.at(Point::new(102.0, 52.0), size), [0.0, 1.0, 0.7]);
        let [hue, saturation, _] = wheel.at(Point::new(52.0, 27.0), size);
        assert!((hue - 0.25).abs() < 1e-4 && (saturation - 0.5).abs() < 1e-4);
        assert_eq!(wheel.at(Point::new(52.0, 52.0), size), [0.3, 0.0, 0.7]);
        assert_eq!(wheel.at(Point::new(52.0, -400.0), size)[1], 1.0);
        // Black becomes a colour that can be seen.
        let black = ColorWheel { ink: Ink::Shadow, hsv: [0.0, 0.0, 0.0] };
        assert_eq!(black.at(Point::new(102.0, 52.0), size), [0.0, 1.0, 1.0]);
    }
}
