//! A shape dragged from its list over the viewer: drawn where it would go, and told to the app,
//! which puts it there when it is let go.

use cannotcut_timeline::{Plate, Transform};
use iced::border::Radius;
use iced::widget::canvas::{self, Frame, Path, Stroke};
use iced::{Color, Event, Point, Rectangle, Renderer, Size, Theme, mouse, window};

use crate::Message;
use crate::frame_view::FrameView;
use crate::gizmo::{to_frame, to_screen};

pub struct ShapeDrop {
    pub plate: Plate,
    /// Where the pointer is, in the viewer's window.
    pub at: Point,
    pub frame: (u32, u32),
    pub view: FrameView,
    /// Where over the frame it was last told to be.
    pub told: Option<[f32; 2]>,
}

/// Where a shape held at `at` goes (in the frame's units, -1 to 1 across it, y up): its middle
/// there, on the frame. One that fills the frame stays filling it.
pub fn landing(plate: Plate, [x, y]: [f32; 2]) -> [f32; 2] {
    if plate.width >= 1.0 && plate.height >= 1.0 {
        return [0.0; 2];
    }
    [x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0)]
}

/// How a clip is placed for its picture's middle to be at `at` of the frame.
pub fn placed([x, y]: [f32; 2]) -> Transform {
    Transform { x: x / 2.0, y: -y / 2.0, ..Transform::IDENTITY }
}

impl ShapeDrop {
    /// Where it goes, held over a viewer at `bounds`; none when it is not over it.
    fn over(&self, bounds: Rectangle) -> Option<[f32; 2]> {
        bounds.contains(self.at).then(|| {
            let inside = Point::new(self.at.x - bounds.x, self.at.y - bounds.y);
            landing(self.plate, to_frame(inside, self.view.area(bounds.size(), self.frame)))
        })
    }
}

impl canvas::Program<Message> for ShapeDrop {
    type State = ();

    fn update(
        &self,
        _state: &mut (),
        event: &Event,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let Event::Window(window::Event::RedrawRequested(_)) = event else {
            return None;
        };
        let over = self.over(bounds);
        (over != self.told).then(|| canvas::Action::publish(Message::ShapeOver(over)))
    }

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let area = self.view.area(bounds.size(), self.frame);
        if let Some(at) = self.over(bounds)
            && let Some(shown) = area.intersection(&Rectangle::with_size(bounds.size()))
        {
            let size = Size::new(self.plate.width * area.width, self.plate.height * area.height);
            let middle = to_screen(at, area);
            let corner = Point::new(middle.x - size.width / 2.0, middle.y - size.height / 2.0);
            let [top_left, top_right, bottom_right, bottom_left] =
                self.plate.round.map(|round| round * size.width.min(size.height) / 2.0);
            let path = Path::rounded_rectangle(corner, size, Radius { top_left, top_right, bottom_right, bottom_left });
            // Cut off at the frame's edges, as it will be.
            frame.with_clip(shown, |frame| {
                let offset = iced::Vector::new(-shown.x, -shown.y);
                frame.translate(offset);
                frame.fill(&path, Color { a: 0.75, ..Color::WHITE });
                frame.stroke(&path, Stroke::default().with_color(crate::theme::accent()).with_width(2.0));
            });
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_lands_with_its_middle_under_the_pointer() {
        let plate = Plate { width: 0.5, height: 0.3, round: [0.0; 4], hides: None };
        let bounds = Rectangle::new(Point::new(100.0, 50.0), Size::new(800.0, 450.0));
        let drop = |at, plate| ShapeDrop { plate, at, frame: (1920, 1080), view: FrameView::FIT, told: None };
        let over = drop(Point::new(300.0, 162.5), plate).over(bounds).unwrap();
        assert_eq!(over, [-0.5, 0.5]);
        // Placed so, its middle is a quarter in from the left and from the top.
        let corners = placed(over).corners((1920, 1080), (1920, 1080)).0;
        assert!((corners[4] + 0.5).abs() < 1e-5 && (corners[5] - 0.5).abs() < 1e-5, "{corners:?}");
        assert_eq!(drop(Point::new(99.0, 100.0), plate).over(bounds), None);
        // A background fills the frame wherever it is let go.
        let whole = Plate { width: 1.0, height: 1.0, round: [0.0; 4], hides: None };
        assert_eq!(drop(Point::new(300.0, 162.5), whole).over(bounds), Some([0.0; 2]));
    }
}
