//! The Colour tab's hands-on controls: a curve to bend by its points, and colour wheels to
//! lean the dark, middle and light tones towards a colour.
//!
//! Both send the grade they make as they are dragged, as the sliders do, and the edit is made
//! once let go.

use std::time::{Duration, Instant};

use cannotcut_timeline::{Grade, MOST_POINTS, ToneCurve, Wheel};
use iced::mouse;
use iced::widget::canvas::{self, Frame, Path, Stroke};
use iced::{Color, Event, Point, Rectangle, Renderer, Size, Theme, Vector};

use crate::Message;

/// Two presses this close together are a double-click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// How near a point the pointer has to be to take hold of it, in logical pixels.
const POINT_REACH: f32 = 9.0;
const POINT_RADIUS: f32 = 4.5;
const GRID: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.12);
const FACE: Color = Color::from_rgb(0.11, 0.11, 0.13);

/// Bends one of a grade's curves: drag a point to move it, press where there is none to add one
/// there, double-click one to take it away. The ends move only up and down.
pub struct CurveEditor {
    pub grade: Grade,
    /// Which curve: master, red, green or blue.
    pub channel: usize,
}

#[derive(Default)]
pub struct CurveState {
    held: Option<usize>,
    pressed: Option<(Instant, usize)>,
}

impl CurveEditor {
    fn curve(&self) -> ToneCurve {
        self.grade.curves[self.channel]
    }

    fn with(&self, curve: ToneCurve) -> Grade {
        let mut grade = self.grade;
        grade.curves[self.channel] = curve;
        grade
    }

    fn ink(&self) -> Color {
        match self.channel {
            1 => Color::from_rgb(0.95, 0.35, 0.35),
            2 => Color::from_rgb(0.35, 0.9, 0.45),
            3 => Color::from_rgb(0.4, 0.6, 1.0),
            _ => Color::WHITE,
        }
    }
}

/// A point of the curve (0 to 1 each way, up is more) in a box of `size`, and back.
fn on_screen([x, y]: [f32; 2], size: Size) -> Point {
    Point::new(x * size.width, (1.0 - y) * size.height)
}

fn on_curve(point: Point, size: Size) -> [f32; 2] {
    [
        (point.x / size.width.max(1.0)).clamp(0.0, 1.0),
        (1.0 - point.y / size.height.max(1.0)).clamp(0.0, 1.0),
    ]
}

impl canvas::Program<Message> for CurveEditor {
    type State = CurveState;

    fn update(
        &self,
        state: &mut CurveState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let size = bounds.size();
        let curve = self.curve();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                let near = curve
                    .points()
                    .iter()
                    .position(|point| on_screen(*point, size).distance(at) <= POINT_REACH);
                let now = Instant::now();
                if let Some(index) = near {
                    let again = state
                        .pressed
                        .is_some_and(|(when, which)| which == index && now - when < DOUBLE_CLICK);
                    state.pressed = Some((now, index));
                    let last = curve.points().len() - 1;
                    if again && index != 0 && index != last {
                        // Taken away.
                        state.held = None;
                        let mut points = curve.points().to_vec();
                        points.remove(index);
                        let made = ToneCurve::through(&points)?;
                        return Some(canvas::Action::publish(Message::GradeSet(self.with(made))).and_capture());
                    }
                    state.held = Some(index);
                    return Some(canvas::Action::capture());
                }
                if curve.points().len() >= MOST_POINTS {
                    return Some(canvas::Action::capture());
                }
                // A new point where pressed, held from the start.
                let mut points = curve.points().to_vec();
                let new = on_curve(at, size);
                points.push(new);
                let made = ToneCurve::through(&points)?;
                state.held = made.points().iter().position(|point| point[0] == new[0]);
                state.pressed = state.held.map(|index| (now, index));
                Some(canvas::Action::publish(Message::GradeChanged(self.with(made))).and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let index = state.held?;
                let position = cursor.land().position()?;
                let at = on_curve(Point::new(position.x - bounds.x, position.y - bounds.y), size);
                let mut points = curve.points().to_vec();
                let last = points.len() - 1;
                // The ends stay at the ends; the rest between their neighbours.
                let x = match index {
                    0 => 0.0,
                    _ if index == last => 1.0,
                    _ => at[0].clamp(points[index - 1][0] + 0.02, points[index + 1][0] - 0.02),
                };
                points[index] = [x, at[1]];
                let made = ToneCurve::through(&points)?;
                Some(canvas::Action::publish(Message::GradeChanged(self.with(made))).and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.held.take()?;
                Some(canvas::Action::publish(Message::GradeReleased).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &CurveState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        frame.fill_rectangle(Point::ORIGIN, size, FACE);
        for quarter in 1..4 {
            let at = quarter as f32 / 4.0;
            let lines = Path::new(|path| {
                path.move_to(Point::new(at * size.width, 0.0));
                path.line_to(Point::new(at * size.width, size.height));
                path.move_to(Point::new(0.0, at * size.height));
                path.line_to(Point::new(size.width, at * size.height));
            });
            frame.stroke(&lines, Stroke::default().with_color(GRID).with_width(1.0));
        }
        let straight = Path::line(Point::new(0.0, size.height), Point::new(size.width, 0.0));
        frame.stroke(&straight, Stroke::default().with_color(GRID).with_width(1.0));
        let curve = self.curve();
        let bent = Path::new(|path| {
            let steps = 96;
            for step in 0..=steps {
                let x = step as f32 / steps as f32;
                let point = on_screen([x, curve.apply(x)], size);
                if step == 0 {
                    path.move_to(point);
                } else {
                    path.line_to(point);
                }
            }
        });
        frame.stroke(&bent, Stroke::default().with_color(self.ink()).with_width(2.0));
        for point in curve.points() {
            let dot = Path::circle(on_screen(*point, size), POINT_RADIUS);
            frame.fill(&dot, self.ink());
            frame.stroke(&dot, Stroke::default().with_color(FACE).with_width(1.5));
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &CurveState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.held.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let Some(at) = cursor.position_in(bounds) else {
            return mouse::Interaction::default();
        };
        let near = self
            .curve()
            .points()
            .iter()
            .any(|point| on_screen(*point, bounds.size()).distance(at) <= POINT_REACH);
        if near {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::Crosshair
        }
    }
}

/// Leans one of a grade's tone ranges towards a colour: the dot's angle is the hue, how far it
/// is from the middle how much. Double-click to put it back in the middle.
pub struct WheelPad {
    pub grade: Grade,
    /// Lift, gamma or gain.
    pub wheel: usize,
}

#[derive(Default)]
pub struct WheelState {
    held: bool,
    pressed: Option<Instant>,
}

impl WheelPad {
    fn with(&self, x: f32, y: f32) -> Grade {
        let mut grade = self.grade;
        let wheel = &mut grade.wheels[self.wheel];
        let length = x.hypot(y);
        let shrink = if length > 1.0 { 1.0 / length } else { 1.0 };
        *wheel = Wheel {
            x: x * shrink,
            y: y * shrink,
            ..*wheel
        };
        grade
    }

    /// A point in the pad as a place on the wheel: -1 to 1 each way, y up.
    fn on_wheel(point: Point, size: Size) -> [f32; 2] {
        let radius = size.width.min(size.height) / 2.0 - 2.0;
        let middle = Point::new(size.width / 2.0, size.height / 2.0);
        [(point.x - middle.x) / radius, (middle.y - point.y) / radius]
    }
}

impl canvas::Program<Message> for WheelPad {
    type State = WheelState;

    fn update(
        &self,
        state: &mut WheelState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let size = bounds.size();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                let now = Instant::now();
                let again = state.pressed.is_some_and(|when| now - when < DOUBLE_CLICK);
                state.pressed = Some(now);
                if again {
                    state.held = false;
                    let reset = self.with(0.0, 0.0);
                    return Some(canvas::Action::publish(Message::GradeSet(reset)).and_capture());
                }
                state.held = true;
                let [x, y] = Self::on_wheel(at, size);
                Some(canvas::Action::publish(Message::GradeChanged(self.with(x, y))).and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if state.held => {
                let position = cursor.land().position()?;
                let [x, y] = Self::on_wheel(Point::new(position.x - bounds.x, position.y - bounds.y), size);
                Some(canvas::Action::publish(Message::GradeChanged(self.with(x, y))).and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.held => {
                state.held = false;
                Some(canvas::Action::publish(Message::GradeReleased).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &WheelState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        let radius = size.width.min(size.height) / 2.0 - 2.0;
        let middle = Point::new(size.width / 2.0, size.height / 2.0);
        // The hues round the edge, fading to grey in the middle.
        let slices = 48;
        for slice in 0..slices {
            let start = slice as f32 / slices as f32;
            let end = (slice + 1) as f32 / slices as f32;
            let [red, green, blue] = cannotcut_timeline::hue_color(start);
            let wedge = Path::new(|path| {
                path.move_to(middle);
                for at in [start, end] {
                    let angle = at * std::f32::consts::TAU;
                    path.line_to(middle + Vector::new(angle.cos(), -angle.sin()) * radius);
                }
                path.close();
            });
            frame.fill(&wedge, Color::from_rgba(red, green, blue, 0.55));
        }
        let middle_grey = Path::circle(middle, radius * 0.55);
        frame.fill(&middle_grey, Color::from_rgba(0.35, 0.35, 0.38, 0.6));
        let rim = Path::circle(middle, radius);
        frame.stroke(&rim, Stroke::default().with_color(GRID).with_width(1.0));
        let cross = Path::new(|path| {
            path.move_to(middle + Vector::new(-4.0, 0.0));
            path.line_to(middle + Vector::new(4.0, 0.0));
            path.move_to(middle + Vector::new(0.0, -4.0));
            path.line_to(middle + Vector::new(0.0, 4.0));
        });
        frame.stroke(&cross, Stroke::default().with_color(GRID).with_width(1.0));
        let wheel = self.grade.wheels[self.wheel];
        let dot = Path::circle(middle + Vector::new(wheel.x, -wheel.y) * radius, 5.0);
        frame.fill(&dot, Color::WHITE);
        frame.stroke(&dot, Stroke::default().with_color(FACE).with_width(1.5));
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &WheelState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.held {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(bounds) {
            mouse::Interaction::Crosshair
        } else {
            mouse::Interaction::default()
        }
    }
}
