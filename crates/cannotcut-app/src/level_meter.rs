//! The meter at the right of the timeline: how loud what is heard is, left and right, in
//! decibels below the loudest a file can hold. The highest peaks stay marked for a moment, and
//! the lights over the bars come on when a side goes over that and is cut off, until pressed or
//! played again.

use std::time::Instant;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::canvas::{self, Frame, Text};
use iced::{Color, Event, Pixels, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::Message;
use crate::theme;

pub const METER_WIDTH: f32 = 56.0;
/// In a timeline narrower than this there is no meter.
const METER_ROOM: f32 = 560.0;
/// The bottom of the scale.
const FLOOR: f32 = -60.0;
/// Down to here the scale has twice the room for each decibel.
const FINE: f32 = -20.0;
/// From here up a bar is yellow, and red.
const YELLOW_FROM: f32 = -15.0;
const RED_FROM: f32 = -8.0;
/// How fast a bar falls once the sound is gone, in decibels a second.
const FALL: f32 = 30.0;
/// How long a peak stays marked, in seconds, before its mark falls.
const HOLD: f32 = 1.5;
const MARKS: [i32; 8] = [0, 5, 10, 15, 20, 30, 40, 50];

const GREEN: Color = Color::from_rgb8(0x1f, 0xc8, 0x3a);
const YELLOW: Color = Color::from_rgb8(0xf0, 0xd8, 0x20);
const RED: Color = Color::from_rgb8(0xe8, 0x2a, 0x2a);

/// How wide the meter is in a timeline `width` wide.
pub fn meter_width(width: f32) -> f32 {
    if width < METER_ROOM { 0.0 } else { METER_WIDTH }
}

/// One side's level, in decibels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Side {
    shown: f32,
    held: f32,
    /// Seconds since the held peak was heard.
    age: f32,
    /// It went over what a file can hold.
    over: bool,
}

impl Side {
    const SILENT: Self = Self { shown: FLOOR, held: FLOOR, age: 0.0, over: false };

    fn hear(&mut self, peak: f32, seconds: f32) {
        let heard = (20.0 * peak.max(1e-6).log10()).max(FLOOR);
        self.shown = heard.max(self.shown - FALL * seconds).max(FLOOR);
        self.age += seconds;
        if heard >= self.held {
            (self.held, self.age) = (heard, 0.0);
        } else if self.age > HOLD {
            self.held = (self.held - FALL * seconds).max(self.shown);
        }
        self.over |= peak > 1.0;
    }
}

/// The levels as the meter shows them.
#[derive(Clone, Copy, Debug)]
pub struct Levels {
    sides: [Side; 2],
    last: Option<Instant>,
}

impl Levels {
    pub const SILENT: Self = Self { sides: [Side::SILENT; 2], last: None };

    /// `peaks` are the loudest samples heard since the last time, 1 being all a file holds.
    pub fn hear(&mut self, peaks: [f32; 2], now: Instant) {
        let since = self.last.replace(now).map_or(0.0, |last| now.saturating_duration_since(last).as_secs_f32());
        for (side, peak) in self.sides.iter_mut().zip(peaks) {
            side.hear(peak, since);
        }
    }

    /// Nothing is heard any more. The marks and lights stay, to be read.
    pub fn stop(&mut self) {
        self.last = None;
        self.sides.iter_mut().for_each(|side| side.shown = FLOOR);
    }
}

/// How far down the scale a level is, 0 to 1.
fn down(level: f32) -> f32 {
    let level = level.clamp(FLOOR, 0.0);
    let fine = (-level).min(-FINE) / 5.0;
    let coarse = (FINE - level).max(0.0) / 10.0;
    (fine + coarse) / (-FINE / 5.0 + (FINE - FLOOR) / 10.0)
}

pub struct LevelMeter(pub Levels);

impl canvas::Program<Message> for LevelMeter {
    type State = ();

    fn update(
        &self,
        _state: &mut (),
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                cursor.position_in(bounds)?;
                Some(canvas::Action::publish(Message::LevelsCleared).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        const LIGHT: f32 = 6.0;
        const BAR: f32 = 12.0;
        let mut frame = Frame::new(renderer, bounds.size());
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), theme::RULER);
        let (top, bottom) = (18.0, (bounds.height - 8.0).max(19.0));
        let y = |level: f32| top + (bottom - top) * down(level);
        let left = bounds.width - 2.0 * BAR - 2.0 - 5.0;
        for mark in MARKS {
            let at = y(-mark as f32);
            frame.fill_rectangle(Point::new(left - 6.0, at - 0.5), Size::new(4.0, 1.0), theme::TEXT_DIM);
            frame.fill_text(Text {
                content: if mark == 0 { "0".to_string() } else { format!("-{mark}") },
                position: Point::new(left - 8.0, at),
                color: theme::TEXT_DIM,
                size: Pixels(10.0),
                font: theme::small_font(),
                align_x: Horizontal::Right.into(),
                align_y: Vertical::Center,
                ..Text::default()
            });
        }
        for (index, side) in self.0.sides.iter().enumerate() {
            let x = left + index as f32 * (BAR + 2.0);
            let light = if side.over { RED } else { Color { a: 0.2, ..RED } };
            frame.fill_rectangle(Point::new(x, 6.0), Size::new(BAR, LIGHT), light);
            for (from, to, color) in [(0.0, RED_FROM, RED), (RED_FROM, YELLOW_FROM, YELLOW), (YELLOW_FROM, FLOOR, GREEN)] {
                let (start, end) = (y(from), y(to));
                frame.fill_rectangle(Point::new(x, start), Size::new(BAR, end - start), Color { a: 0.14, ..color });
                let lit = y(side.shown).clamp(start, end);
                if lit < end {
                    frame.fill_rectangle(Point::new(x, lit), Size::new(BAR, end - lit), color);
                }
            }
            if side.held > FLOOR {
                let color = if side.held > RED_FROM { RED } else if side.held > YELLOW_FROM { YELLOW } else { GREEN };
                frame.fill_rectangle(Point::new(x, y(side.held) - 1.0), Size::new(BAR, 2.0), color);
            }
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_scale_goes_from_the_loudest_to_the_floor() {
        assert_eq!([0.0, -10.0, -20.0, -40.0, -60.0].map(down), [0.0, 0.25, 0.5, 0.75, 1.0]);
        assert_eq!((down(6.0), down(-90.0)), (0.0, 1.0));
    }

    #[test]
    fn bars_jump_up_and_fall_and_going_over_is_kept() {
        let mut levels = Levels::SILENT;
        let start = Instant::now();
        let at = |seconds: f32| start + Duration::from_secs_f32(seconds);
        let near = |one: f32, other: f32| (one - other).abs() < 0.1;
        levels.hear([0.5, 1.0], at(0.0));
        assert!(near(levels.sides[0].shown, -6.0) && near(levels.sides[1].shown, 0.0));
        // As loud as it goes is not over.
        assert!(!levels.sides[1].over);
        levels.hear([0.0, 1.2], at(0.5));
        assert!(near(levels.sides[0].shown, -21.0) && near(levels.sides[0].held, -6.0));
        assert!(levels.sides[1].over && !levels.sides[0].over);
        levels.stop();
        assert_eq!(levels.sides[0].shown, FLOOR);
        assert!(levels.sides[1].over && near(levels.sides[0].held, -6.0));
    }
}
