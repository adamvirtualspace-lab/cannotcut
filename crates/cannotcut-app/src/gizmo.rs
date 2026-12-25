//! The handles drawn over the viewer on the selected clip's picture, to place it by hand: drag
//! inside it to move it, a corner to scale it (Shift: width and height apart; for a shape the
//! other way round, Shift keeping its proportions), a side to
//! stretch it one way (Ctrl: slant it instead), and just outside a corner to turn it (Shift: in
//! steps of 15 degrees). Esc gives a drag up. The wheel zooms the viewer about the pointer, and
//! the middle button moves what it shows.
//!
//! A drag sends the transform it makes as it goes, as the sliders in Details do, and is one
//! edit once let go. A press anywhere else on the viewer says where, so that the picture there
//! can be selected.

use cannotcut_timeline::{Affine, Transform};
use iced::keyboard::{self, key};
use iced::mouse;
use iced::widget::canvas::{self, Frame, Path, Stroke, Text};
use iced::{Color, Event, Point, Rectangle, Renderer, Size, Theme, Vector};

use crate::Message;
use crate::frame_view::FrameView;

/// How near a handle the pointer has to be to take hold of it, in logical pixels.
const HANDLE_REACH: f32 = 8.0;
/// How far outside a corner turning reaches.
const ROTATE_REACH: f32 = 28.0;
/// How much a notch of the wheel zooms the viewer, and how many pixels of a touchpad are one.
const WHEEL_ZOOM: f32 = 1.15;
const WHEEL_PIXELS: f32 = 60.0;
const CORNER_SIZE: f32 = 9.0;
const SIDE_SIZE: f32 = 7.0;
/// The arrows pointing out from the corners: how far out they start, and how long they are.
const ARROW_GAP: f32 = 7.0;
const ARROW_LENGTH: f32 = 12.0;
const ARROW_HEAD: f32 = 4.5;
const LINE: Color = Color::WHITE;
const SHADOW: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.55);
/// Turning with Shift held goes in steps this big, in degrees.
const ROTATE_STEP: f32 = 15.0;
/// The most a picture is scaled up to by its handles, as by its sliders.
pub const MOST_SCALE: f32 = 10.0;

/// The selected clip's picture as it is on screen: in a frame of `frame` pixels' shape, a
/// picture of `picture` pixels' shape placed by `transform`.
pub struct Gizmo {
    pub frame: (u32, u32),
    /// Where the frame is in the viewer.
    pub view: FrameView,
    pub picture: (u32, u32),
    pub transform: Transform,
    /// How much of the picture, from its middle, there is something in, each way: a shape's own
    /// box, which the handles go round; all of any other.
    pub content: [f32; 2],
    /// Whether a corner changes width and height apart, and together with Shift held, as for
    /// shapes; a picture is the other way round, so that it is not squashed by accident.
    pub apart: bool,
    /// Whether the handles are there: not while no selected clip is on screen, or while
    /// playing; a press still picks a picture then.
    pub handles: bool,
    /// Where the pictures over the selected clip's are: a press on one of them picks it,
    /// rather than taking hold of the selected picture under it.
    pub above: Vec<Affine>,
}

/// What part of the handles is taken hold of. Points on the picture run from -1 to 1 across it,
/// with y up: a corner is (±1, ±1), the middle of a side has one of them 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grip {
    Move,
    Corner([f32; 2]),
    Side([f32; 2]),
    Rotate([f32; 2]),
}

#[derive(Default)]
pub struct State {
    drag: Option<Drag>,
    /// Where the pointer was last while the middle button moves the view.
    pan: Option<Point>,
    hover: Option<Grip>,
    modifiers: keyboard::Modifiers,
}

#[derive(Clone, Copy)]
struct Drag {
    grip: Grip,
    /// Where it was taken hold of, and where the pointer is now, in the frame's units.
    start: [f32; 2],
    now: [f32; 2],
    /// The transform as it was taken hold of.
    from: Transform,
    moved: bool,
}

impl Gizmo {
    fn placement(&self) -> Affine {
        part_of(self.transform.corners(self.frame, self.picture), self.content)
    }

    /// What of the handles is at `position`, if they are there. The selected picture itself is
    /// not where another picture covers it.
    fn grip(&self, area: Rectangle, size: Size, position: Point) -> Option<Grip> {
        let grip = self.handles.then(|| grip_at(&self.placement(), area, size, position)).flatten()?;
        let at = to_frame(position, area);
        let covered = self.above.iter().any(|placement| {
            on_picture(placement, at).is_some_and(|[x, y]| x.abs() <= 1.0 && y.abs() <= 1.0)
        });
        (grip != Grip::Move || !covered).then_some(grip)
    }

    /// The transform a drag of `grip` from `start` to `now` makes of `from`.
    fn dragged(&self, drag: &Drag, modifiers: keyboard::Modifiers) -> Transform {
        dragged(
            drag.from,
            drag.grip,
            drag.start,
            drag.now,
            self.frame,
            self.picture,
            self.content,
            self.apart,
            modifiers,
        )
    }
}

impl canvas::Program<Message> for Gizmo {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let area = self.view.area(bounds.size(), self.frame);
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
                // Shift or Ctrl changes what a drag under way does, where it is.
                let drag = state.drag.filter(|drag| drag.moved)?;
                Some(canvas::Action::publish(Message::PictureDragged(
                    self.dragged(&drag, *modifiers),
                )))
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(key::Named::Escape),
                ..
            }) if state.drag.is_some() => {
                let drag = state.drag.take()?;
                let action = if drag.moved {
                    canvas::Action::publish(Message::TransformCancelled)
                } else {
                    canvas::Action::request_redraw()
                };
                Some(action.and_capture())
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let position = cursor.position_in(bounds)?;
                let at = to_frame(position, area);
                let Some(grip) = self.grip(area, bounds.size(), position) else {
                    // Not taken by the handles: the picture there is chosen. Not captured, so
                    // that a double click still fills the screen.
                    return Some(canvas::Action::publish(Message::ViewerPressed(at)));
                };
                state.drag = Some(Drag {
                    grip,
                    start: at,
                    now: at,
                    from: self.transform,
                    moved: false,
                });
                Some(canvas::Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let at = cursor.position_in(bounds)?;
                let notches = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => y / WHEEL_PIXELS,
                };
                let by = WHEEL_ZOOM.powf(notches);
                Some(canvas::Action::publish(Message::ViewZoomedBy(by, at)).and_capture())
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Middle)) => {
                cursor.position_in(bounds)?;
                state.pan = cursor.position();
                Some(canvas::Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Middle)) => {
                state.pan.take()?;
                Some(canvas::Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if state.pan.is_some() => {
                let now = cursor.land().position()?;
                let before = state.pan.replace(now)?;
                Some(canvas::Action::publish(Message::ViewMoved(now - before)).and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(drag) = &mut state.drag {
                    // A drag goes on outside the viewer.
                    let position = cursor.land().position()?;
                    let position = Point::new(position.x - bounds.x, position.y - bounds.y);
                    drag.now = to_frame(position, area);
                    drag.moved = true;
                    let drag = *drag;
                    return Some(
                        canvas::Action::publish(Message::PictureDragged(
                            self.dragged(&drag, state.modifiers),
                        ))
                        .and_capture(),
                    );
                }
                let hover = cursor
                    .position_in(bounds)
                    .and_then(|at| self.grip(area, bounds.size(), at));
                (hover != state.hover).then(|| {
                    state.hover = hover;
                    canvas::Action::request_redraw()
                })
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let drag = state.drag.take()?;
                let action = if drag.moved {
                    canvas::Action::publish(Message::TransformReleased)
                } else {
                    canvas::Action::request_redraw()
                };
                Some(action.and_capture())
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
        if !self.handles {
            return vec![frame.into_geometry()];
        }
        let area = self.view.area(bounds.size(), self.frame);
        let placement = self.placement();
        let at = |point: [f32; 2]| to_screen(placement.apply(point), area);
        let corners = [[-1.0, 1.0], [1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]];
        let centre = at([0.0, 0.0]);

        // The picture's edges, over a shadow so they show on light pictures too.
        let outline = Path::new(|path| {
            path.move_to(at(corners[0]));
            for corner in &corners[1..] {
                path.line_to(at(*corner));
            }
            path.close();
        });
        frame.stroke(&outline, Stroke::default().with_color(SHADOW).with_width(3.0));
        frame.stroke(&outline, Stroke::default().with_color(LINE).with_width(1.25));

        // Its middle.
        let cross = Path::new(|path| {
            path.move_to(centre + Vector::new(-5.0, 0.0));
            path.line_to(centre + Vector::new(5.0, 0.0));
            path.move_to(centre + Vector::new(0.0, -5.0));
            path.line_to(centre + Vector::new(0.0, 5.0));
        });
        frame.stroke(&cross, Stroke::default().with_color(SHADOW).with_width(3.0));
        frame.stroke(&cross, Stroke::default().with_color(LINE).with_width(1.25));

        let held = state.drag.map(|drag| drag.grip).or(state.hover);
        for corner in corners {
            let point = at(corner);
            // An arrow pointing away from the middle: a corner scales. At the viewer's edge it
            // goes just inside the corner, where it can be seen.
            let away = unit(point - centre);
            let inward = cramped(point, bounds.size());
            let tail = if inward {
                point - away * (ARROW_GAP + ARROW_LENGTH)
            } else {
                point + away * ARROW_GAP
            };
            let tip = tail + away * ARROW_LENGTH;
            let across = Vector::new(-away.y, away.x) * ARROW_HEAD;
            let arrow = Path::new(|path| {
                path.move_to(tail);
                path.line_to(tip);
                path.move_to(tip - away * ARROW_HEAD + across);
                path.line_to(tip);
                path.line_to(tip - away * ARROW_HEAD - across);
            });
            frame.stroke(&arrow, Stroke::default().with_color(SHADOW).with_width(3.5));
            frame.stroke(&arrow, Stroke::default().with_color(LINE).with_width(1.5));
            if held == Some(Grip::Rotate(corner)) {
                // Turning: a bent line about the corner, on the side it is taken hold of.
                let outward = away.y.atan2(away.x);
                let start = if inward {
                    outward + std::f32::consts::PI
                } else {
                    outward
                };
                let bend = Path::new(|path| {
                    path.arc(canvas::path::Arc {
                        center: point,
                        radius: ROTATE_REACH * 0.7,
                        start_angle: iced::Radians(start - 0.9),
                        end_angle: iced::Radians(start + 0.9),
                    });
                });
                frame.stroke(&bend, Stroke::default().with_color(SHADOW).with_width(3.5));
                frame.stroke(&bend, Stroke::default().with_color(LINE).with_width(1.5));
            }
            square(&mut frame, point, CORNER_SIZE, held == Some(Grip::Corner(corner)));
        }
        for side in [[0.0, 1.0], [1.0, 0.0], [0.0, -1.0], [-1.0, 0.0]] {
            square(&mut frame, at(side), SIDE_SIZE, held == Some(Grip::Side(side)));
        }

        // While dragging, what it comes to.
        if let Some(drag) = state.drag.filter(|drag| drag.moved) {
            let words = readout(drag.grip, &self.transform, state.modifiers);
            frame.fill_text(Text {
                content: words,
                position: centre + Vector::new(10.0, 10.0),
                color: LINE,
                size: 13.0.into(),
                ..Text::default()
            });
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.pan.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let grip = match state.drag {
            Some(drag) => Some(drag.grip),
            None => cursor.position_in(bounds).and_then(|at| {
                let area = self.view.area(bounds.size(), self.frame);
                self.grip(area, bounds.size(), at)
            }),
        };
        let area = self.view.area(bounds.size(), self.frame);
        let placement = self.placement();
        let on_screen = |point: [f32; 2]| to_screen(placement.apply(point), area);
        // Which way a handle goes on screen, from the middle.
        let way = |point: [f32; 2]| on_screen(point) - on_screen([0.0, 0.0]);
        match grip {
            None => mouse::Interaction::default(),
            Some(Grip::Move) if state.drag.is_some() => mouse::Interaction::Grabbing,
            Some(Grip::Move) => mouse::Interaction::Grab,
            Some(Grip::Rotate(_)) => mouse::Interaction::Crosshair,
            Some(Grip::Corner(corner)) => {
                let way = way(corner);
                // Screen y goes down: up and right, or down and left, is "up".
                if way.x * way.y < 0.0 {
                    mouse::Interaction::ResizingDiagonallyUp
                } else {
                    mouse::Interaction::ResizingDiagonallyDown
                }
            }
            Some(Grip::Side(side)) => {
                let way = way(side);
                let slanting = state.modifiers.control();
                // Slanting moves a side along itself; stretching, away from the middle.
                if (way.x.abs() > way.y.abs()) != slanting {
                    mouse::Interaction::ResizingHorizontally
                } else {
                    mouse::Interaction::ResizingVertically
                }
            }
        }
    }
}

/// A handle: a white square, filled with the accent while held or under the pointer.
fn square(frame: &mut Frame, centre: Point, size: f32, lit: bool) {
    let corner = centre - Vector::new(size / 2.0, size / 2.0);
    let fill = if lit { crate::theme::accent() } else { LINE };
    frame.fill_rectangle(corner, Size::new(size, size), fill);
    frame.stroke_rectangle(
        corner,
        Size::new(size, size),
        Stroke::default().with_color(SHADOW).with_width(1.0),
    );
}

fn unit(vector: Vector) -> Vector {
    let length = (vector.x * vector.x + vector.y * vector.y).sqrt();
    if length > f32::EPSILON {
        vector * (1.0 / length)
    } else {
        Vector::new(0.707, -0.707)
    }
}

/// What a drag of `grip` has made of the transform, in a few words.
fn readout(grip: Grip, transform: &Transform, modifiers: keyboard::Modifiers) -> String {
    let percent = |share: f32| format!("{:.0}%", share * 100.0);
    match grip {
        Grip::Move => format!("X {}  Y {}", percent(transform.x), percent(transform.y)),
        Grip::Corner(_) => format!(
            "{} × {}",
            percent(transform.scale_x),
            percent(transform.scale_y)
        ),
        Grip::Side(side) if modifiers.control() => {
            if side[0] == 0.0 {
                format!("Skew X {:.0}°", transform.skew_x)
            } else {
                format!("Skew Y {:.0}°", transform.skew_y)
            }
        }
        Grip::Side(side) => {
            if side[0] == 0.0 {
                format!("Scale Y {}", percent(transform.scale_y))
            } else {
                format!("Scale X {}", percent(transform.scale_x))
            }
        }
        Grip::Rotate(_) => format!("{:.0}°", transform.rotation),
    }
}

/// Where the frame is drawn in a viewer of `size`: fitted inside it and centred, as the viewer
/// draws it.
pub fn frame_area(size: Size, frame: (u32, u32)) -> Rectangle {
    let frame_aspect = frame.0 as f32 / frame.1.max(1) as f32;
    let aspect = size.width / size.height.max(1.0);
    let (width, height) = if frame_aspect > aspect {
        (size.width, size.width / frame_aspect)
    } else {
        (size.height * frame_aspect, size.height)
    };
    Rectangle {
        x: (size.width - width) / 2.0,
        y: (size.height - height) / 2.0,
        width,
        height,
    }
}

/// A point on screen in the frame's units: -1 to 1 across it, with y up.
pub fn to_frame(point: Point, area: Rectangle) -> [f32; 2] {
    let centre = area.center();
    [
        (point.x - centre.x) / (area.width / 2.0).max(f32::EPSILON),
        -(point.y - centre.y) / (area.height / 2.0).max(f32::EPSILON),
    ]
}

/// A point in the frame's units on screen.
pub fn to_screen([x, y]: [f32; 2], area: Rectangle) -> Point {
    let centre = area.center();
    Point::new(
        centre.x + x * area.width / 2.0,
        centre.y - y * area.height / 2.0,
    )
}

/// The point on the picture that `placement` puts at `[x, y]` in the frame; None when the
/// picture is squashed flat.
pub fn on_picture(placement: &Affine, [x, y]: [f32; 2]) -> Option<[f32; 2]> {
    let [a, b, c, d, e, f] = placement.0;
    let determinant = a * d - b * c;
    if determinant.abs() < 1e-9 {
        return None;
    }
    let (x, y) = (x - e, y - f);
    Some([(d * x - c * y) / determinant, (a * y - b * x) / determinant])
}

/// Where the middle part of a picture goes, `content` of it each way, for the picture placed so.
pub fn part_of(placement: Affine, [wide, high]: [f32; 2]) -> Affine {
    let [a, b, c, d, e, f] = placement.0;
    Affine([a * wide, b * wide, c * high, d * high, e, f])
}

/// What the pointer at `position` (on screen, in the viewer) would take hold of.
pub fn grip_at(
    placement: &Affine,
    area: Rectangle,
    size: Size,
    position: Point,
) -> Option<Grip> {
    let at = |point: [f32; 2]| to_screen(placement.apply(point), area);
    let near = |point: Point, reach: f32| point.distance(position) <= reach;
    let corners = [[-1.0, 1.0], [1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]];
    if let Some(corner) = corners.into_iter().find(|corner| near(at(*corner), HANDLE_REACH)) {
        return Some(Grip::Corner(corner));
    }
    let sides = [[0.0, 1.0], [1.0, 0.0], [0.0, -1.0], [-1.0, 0.0]];
    if let Some(side) = sides.into_iter().find(|side| near(at(*side), HANDLE_REACH)) {
        return Some(Grip::Side(side));
    }
    let inside = on_picture(placement, to_frame(position, area))
        .is_some_and(|[x, y]| x.abs() <= 1.0 && y.abs() <= 1.0);
    // Turning is taken hold of just outside a corner; just inside it where there is no room
    // outside, at the viewer's edge.
    corners
        .into_iter()
        .filter(|corner| near(at(*corner), ROTATE_REACH) && (!inside || cramped(at(*corner), size)))
        .min_by(|one, other| {
            let distance = |corner: &[f32; 2]| at(*corner).distance(position);
            distance(one).total_cmp(&distance(other))
        })
        .map(Grip::Rotate)
        .or(inside.then_some(Grip::Move))
}

/// Whether a corner at `point` is too near the edge of a viewer of `size` to be turned from
/// outside it.
fn cramped(point: Point, size: Size) -> bool {
    point.x < ROTATE_REACH
        || point.y < ROTATE_REACH
        || point.x > size.width - ROTATE_REACH
        || point.y > size.height - ROTATE_REACH
}

/// The transform a drag of `grip` from `start` to `now` (in the frame's units) makes of `from`,
/// for a picture of `picture` pixels' shape in a frame of `frame`'s, held by the handles round
/// `content` of it (see [`Gizmo::content`]).
#[allow(clippy::too_many_arguments)]
pub fn dragged(
    from: Transform,
    grip: Grip,
    start: [f32; 2],
    now: [f32; 2],
    frame: (u32, u32),
    picture: (u32, u32),
    content: [f32; 2],
    apart: bool,
    modifiers: keyboard::Modifiers,
) -> Transform {
    let placement = part_of(from.corners(frame, picture), content);
    let [a, b, c, d, e, f] = placement.0;
    let aspect = frame.0 as f32 / frame.1.max(1) as f32;
    // Turning and slanting are worked out where a step across is as long as a step up: in
    // frame heights, from the picture's middle.
    let square = |[x, y]: [f32; 2]| [(x - e) * aspect, y - f];
    let mut made = from;
    match grip {
        Grip::Move => {
            let (mut across, mut up) = (now[0] - start[0], now[1] - start[1]);
            // Shift keeps to straight across or straight up and down, whichever is further.
            if modifiers.shift() {
                if (across * aspect).abs() > up.abs() {
                    up = 0.0;
                } else {
                    across = 0.0;
                }
            }
            made.x = from.x + across / 2.0;
            made.y = from.y - up / 2.0;
        }
        Grip::Rotate(_) => {
            let angle = |point: [f32; 2]| {
                let [x, y] = square(point);
                y.atan2(x)
            };
            // Counterclockwise is positive here, with y up; the rotation turns clockwise.
            let turned = (angle(now) - angle(start)).to_degrees();
            let mut rotation = from.rotation - turned;
            if modifiers.shift() {
                rotation = (rotation / ROTATE_STEP).round() * ROTATE_STEP;
            }
            made.rotation = wrap_degrees(rotation);
        }
        Grip::Side(side) if modifiers.control() => {
            // In the picture's own upright directions: undo its turn.
            let (sin, cos) = from.rotation.to_radians().sin_cos();
            let upright = |[x, y]: [f32; 2]| [cos * x - sin * y, sin * x + cos * y];
            let (moved, held) = (upright(square(now)), upright(square(start)));
            if side[0] != 0.0 {
                // A left or right side, moved up or down: the top and bottom lean.
                let half_width = upright([a * aspect, b])[0];
                let lean = from.skew_y.to_radians().tan()
                    + (moved[1] - held[1]) / (side[0] * half_width);
                made.skew_y = clamp_skew(lean.atan().to_degrees());
            } else {
                // The top or bottom, moved across: the sides lean.
                let half_height = upright([c * aspect, d])[1];
                let lean = from.skew_x.to_radians().tan()
                    + (moved[0] - held[0]) / (side[1] * half_height);
                made.skew_x = clamp_skew(lean.atan().to_degrees());
            }
        }
        Grip::Corner(point) | Grip::Side(point) => {
            let (Some(now), Some(start)) =
                (on_picture(&placement, now), on_picture(&placement, start))
            else {
                return from;
            };
            // How many times further from the middle the handle is now, each way.
            let ratio = |now: f32, start: f32| {
                if start.abs() > 1e-4 {
                    now / start
                } else {
                    1.0
                }
            };
            let (mut wide, mut high) = (ratio(now[0], start[0]), ratio(now[1], start[1]));
            match grip {
                Grip::Corner(_) if modifiers.shift() == apart => {
                    // Along the line from the middle through the corner: keeps its shape.
                    let along = |at: [f32; 2]| at[0] * point[0] + at[1] * point[1];
                    let both = ratio(along(now), along(start));
                    (wide, high) = (both, both);
                }
                Grip::Side(_) if point[0] == 0.0 => wide = 1.0,
                Grip::Side(_) => high = 1.0,
                _ => {}
            }
            made.scale_x = clamp_scale(from.scale_x * wide);
            made.scale_y = clamp_scale(from.scale_y * high);
        }
    }
    made
}

fn clamp_scale(scale: f32) -> f32 {
    scale.clamp(Transform::LEAST_SCALE, MOST_SCALE)
}

fn clamp_skew(skew: f32) -> f32 {
    skew.clamp(-Transform::MOST_SKEW, Transform::MOST_SKEW)
}

/// The same turn, between -180 and 180 degrees.
fn wrap_degrees(degrees: f32) -> f32 {
    let wrapped = (degrees + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped == -180.0 { 180.0 } else { wrapped }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: (u32, u32) = (1920, 1080);

    fn near(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() < 1e-3
    }

    fn drag(from: Transform, grip: Grip, start: [f32; 2], now: [f32; 2]) -> Transform {
        dragged(from, grip, start, now, FRAME, FRAME, [1.0, 1.0], false, keyboard::Modifiers::empty())
    }

    fn with(modifiers: keyboard::Modifiers) -> impl Fn(Transform, Grip, [f32; 2], [f32; 2]) -> Transform {
        move |from, grip, start, now| dragged(from, grip, start, now, FRAME, FRAME, [1.0, 1.0], false, modifiers)
    }

    #[test]
    fn the_frame_is_fitted_in_the_viewer_as_drawn() {
        let area = frame_area(Size::new(1000.0, 1000.0), FRAME);
        assert!(near(area.width, 1000.0) && near(area.height, 562.5));
        assert!(near(area.y, 218.75));
        let corner = to_screen([1.0, 1.0], area);
        assert!(near(corner.x, 1000.0) && near(corner.y, 218.75));
        let back = to_frame(corner, area);
        assert!(near(back[0], 1.0) && near(back[1], 1.0));
    }

    #[test]
    fn handles_are_found_where_they_are_drawn() {
        let area = frame_area(Size::new(1920.0, 1080.0), FRAME);
        let half = Transform {
            scale_x: 0.5,
            scale_y: 0.5,
            ..Transform::IDENTITY
        };
        let placement = half.corners(FRAME, FRAME);
        let room = Size::new(1920.0, 1080.0);
        let grip = |x, y| grip_at(&placement, area, room, Point::new(x, y));
        // Half the frame, in the middle: corners at a quarter and three quarters across.
        assert_eq!(grip(1440.0, 270.0), Some(Grip::Corner([1.0, 1.0])));
        assert_eq!(grip(1440.0, 540.0), Some(Grip::Side([1.0, 0.0])));
        assert_eq!(grip(960.0, 540.0), Some(Grip::Move));
        assert_eq!(grip(1455.0, 255.0), Some(Grip::Rotate([1.0, 1.0])));
        assert_eq!(grip(100.0, 100.0), None);
        // Filling the viewer, its corners are turned from just inside them.
        let whole = Transform::IDENTITY.corners(FRAME, FRAME);
        let grip = |x, y| grip_at(&whole, area, room, Point::new(x, y));
        assert_eq!(grip(1905.0, 15.0), Some(Grip::Rotate([1.0, 1.0])));
        assert_eq!(grip(1915.0, 5.0), Some(Grip::Corner([1.0, 1.0])));
        assert_eq!(grip(960.0, 540.0), Some(Grip::Move));
    }

    #[test]
    fn words_are_taken_hold_of_and_what_is_beside_them_is_not() {
        let title = cannotcut_timeline::Title::new("and the last");
        let lower = Transform { y: 0.25, ..Transform::IDENTITY };
        let words = |handles, above| Gizmo {
            frame: FRAME,
            view: FrameView::FIT,
            picture: FRAME,
            transform: lower,
            content: cannotcut_export::title_content(&title, FRAME),
            apart: false,
            handles,
            above,
        };
        let size = Size::new(960.0, 540.0);
        let area = FrameView::FIT.area(size, FRAME);
        let selected = words(true, Vec::new());
        let grip = |x, y| selected.grip(area, size, Point::new(x, y));
        assert_eq!(grip(470.0, 405.0), Some(Grip::Move));
        // The middle of the frame, over them, and far to their side: whatever is there is chosen.
        for (x, y) in [(480.0, 270.0), (100.0, 405.0), (480.0, 520.0), (20.0, 20.0)] {
            assert_eq!(grip(x, y), None, "{x}, {y}");
        }
        // A clip under them is taken hold of beside them, but not through them.
        let under = Gizmo {
            transform: Transform::IDENTITY,
            content: [1.0, 1.0],
            ..words(true, vec![selected.placement()])
        };
        assert_eq!(under.grip(area, size, Point::new(200.0, 405.0)), Some(Grip::Move));
        assert_eq!(under.grip(area, size, Point::new(470.0, 405.0)), None);
    }

    #[test]
    fn moving_follows_the_pointer() {
        let moved = drag(Transform::IDENTITY, Grip::Move, [0.0, 0.0], [0.5, 0.5]);
        // Half the frame's half width right is a quarter of its width; up is negative y.
        assert!(near(moved.x, 0.25) && near(moved.y, -0.25));
        let straight = with(keyboard::Modifiers::SHIFT)(
            Transform::IDENTITY,
            Grip::Move,
            [0.0, 0.0],
            [0.5, 0.1],
        );
        assert!(near(straight.x, 0.25) && near(straight.y, 0.0));
    }

    #[test]
    fn corners_scale_keeping_the_shape_and_sides_stretch() {
        let start = [1.0, 1.0];
        let bigger = drag(Transform::IDENTITY, Grip::Corner(start), start, [1.5, 1.5]);
        assert!(near(bigger.scale_x, 1.5) && near(bigger.scale_y, 1.5));
        // Pulled out more one way than the other, it still keeps its shape...
        let even = drag(Transform::IDENTITY, Grip::Corner(start), start, [2.0, 1.0]);
        assert!(near(even.scale_x, 1.5) && near(even.scale_y, 1.5));
        // ...unless Shift is held.
        let free = with(keyboard::Modifiers::SHIFT)(
            Transform::IDENTITY,
            Grip::Corner(start),
            start,
            [2.0, 1.0],
        );
        assert!(near(free.scale_x, 2.0) && near(free.scale_y, 1.0));
        // A shape is the other way round: free, and kept in proportion with Shift.
        let shape = |modifiers| {
            let (grip, to) = (Grip::Corner(start), [2.0, 1.0]);
            dragged(Transform::IDENTITY, grip, start, to, FRAME, FRAME, [1.0, 1.0], true, modifiers)
        };
        let free = shape(keyboard::Modifiers::empty());
        assert!(near(free.scale_x, 2.0) && near(free.scale_y, 1.0));
        let even = shape(keyboard::Modifiers::SHIFT);
        assert!(near(even.scale_x, 1.5) && near(even.scale_y, 1.5));
        let wide = drag(Transform::IDENTITY, Grip::Side([1.0, 0.0]), [1.0, 0.0], [0.5, 0.3]);
        assert!(near(wide.scale_x, 0.5) && near(wide.scale_y, 1.0));
        // Through the middle and out the other side, it stays the smallest it can be.
        let crossed = drag(Transform::IDENTITY, Grip::Side([1.0, 0.0]), [1.0, 0.0], [-0.5, 0.0]);
        assert_eq!(crossed.scale_x, Transform::LEAST_SCALE);
    }

    #[test]
    fn a_turned_picture_still_scales_along_its_own_sides() {
        let turned = Transform {
            rotation: 90.0,
            ..Transform::IDENTITY
        };
        let placement = turned.corners(FRAME, FRAME);
        // Its right side is now at the bottom of the screen.
        let side = placement.apply([1.0, 0.0]);
        let further = [side[0] * 1.5, side[1] * 1.5];
        let made = drag(turned, Grip::Side([1.0, 0.0]), side, further);
        assert!(near(made.scale_x, 1.5) && near(made.scale_y, 1.0));
    }

    #[test]
    fn turning_goes_round_the_middle_clockwise() {
        // From straight right of the middle to straight below it: a quarter turn clockwise.
        let start = [0.5, 0.0];
        let below = [0.0, -0.5 * 1920.0 / 1080.0];
        let turned = drag(Transform::IDENTITY, Grip::Rotate([1.0, 1.0]), start, below);
        assert!(near(turned.rotation, 90.0), "{}", turned.rotation);
        let stepped = with(keyboard::Modifiers::SHIFT)(
            Transform::IDENTITY,
            Grip::Rotate([1.0, 1.0]),
            start,
            [0.5, -0.1],
        );
        assert_eq!(stepped.rotation % ROTATE_STEP, 0.0);
        assert!(near(wrap_degrees(190.0), -170.0) && near(wrap_degrees(-180.0), 180.0));
    }

    #[test]
    fn ctrl_on_a_side_slants_the_picture() {
        let frame = (1000, 1000);
        let slant = |side, start: [f32; 2], now: [f32; 2]| {
            dragged(
                Transform::IDENTITY,
                Grip::Side(side),
                start,
                now,
                frame,
                frame,
                [1.0, 1.0],
                false,
                keyboard::Modifiers::CTRL,
            )
        };
        // The top moved right by half its height: 45 degrees.
        let leaning = slant([0.0, 1.0], [0.0, 1.0], [1.0, 1.0]);
        assert!(near(leaning.skew_x, 45.0) && near(leaning.scale_x, 1.0));
        // The right side moved up as far: its top and bottom rise to the right.
        let rising = slant([1.0, 0.0], [1.0, 0.0], [1.0, 1.0]);
        assert!(near(rising.skew_y, 45.0));
        // Never past lying flat.
        let flat = slant([0.0, 1.0], [0.0, 1.0], [50.0, 1.0]);
        assert_eq!(flat.skew_x, Transform::MOST_SKEW);
        // What the handles make is what the picture shows: the slanted top is under the pointer.
        let placed = leaning.corners(frame, frame).apply([0.0, 1.0]);
        assert!(near(placed[0], 1.0) && near(placed[1], 1.0));
    }

    #[test]
    fn handles_round_a_part_of_the_picture_scale_it_from_there() {
        // A box a quarter as wide and half as high as the frame: its corner, dragged half as far
        // out again.
        let content = [0.25, 0.5];
        let drag = |grip, start, now| {
            dragged(Transform::IDENTITY, grip, start, now, FRAME, FRAME, content, false, keyboard::Modifiers::empty())
        };
        let made = drag(Grip::Corner([1.0, 1.0]), [0.25, 0.5], [0.375, 0.75]);
        assert!(near(made.scale_x, 1.5) && near(made.scale_y, 1.5));
        let made = drag(Grip::Side([1.0, 0.0]), [0.25, 0.0], [0.5, 0.3]);
        assert!(near(made.scale_x, 2.0) && near(made.scale_y, 1.0));
    }
}
