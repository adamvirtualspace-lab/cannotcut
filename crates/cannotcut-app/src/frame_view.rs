//! How the viewer looks at the film's frame: fitted in it, or closer by and moved about. Only
//! what is seen while editing: the film stays as it is.

use iced::{Point, Rectangle, Size, Vector};

use crate::gizmo::frame_area;

/// How far out and in it goes, with the frame fitted in the viewer as 1.
const LEAST: f32 = 0.1;
const MOST: f32 = 16.0;
/// However it is moved, this much of the frame stays in sight, in logical pixels.
const KEPT: f32 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameView {
    pub zoom: f32,
    /// How far the frame's middle is from the viewer's, as shares of the frame when fitted, so
    /// that it stays with the viewer made larger or smaller.
    pan: [f32; 2],
}

impl FrameView {
    /// All of the frame, as large as it goes.
    pub const FIT: Self = Self { zoom: 1.0, pan: [0.0; 2] };

    /// Where the frame is in a viewer of `size`.
    pub fn area(&self, size: Size, frame: (u32, u32)) -> Rectangle {
        let fitted = frame_area(size, frame);
        let (width, height) = (fitted.width * self.zoom, fitted.height * self.zoom);
        let centre = fitted.center() + Vector::new(self.pan[0] * fitted.width, self.pan[1] * fitted.height);
        Rectangle { x: centre.x - width / 2.0, y: centre.y - height / 2.0, width, height }
    }

    /// At `zoom`, the point of the frame at `at` staying there.
    pub fn zoomed(self, zoom: f32, at: Point, size: Size, frame: (u32, u32)) -> Self {
        let zoom = zoom.clamp(LEAST, MOST);
        let (before, times) = (self.area(size, frame).center(), zoom / self.zoom);
        let centre = at + (before - at) * times;
        Self { zoom, ..self }.centred(centre, size, frame)
    }

    pub fn moved(self, by: Vector, size: Size, frame: (u32, u32)) -> Self {
        let centre = self.area(size, frame).center() + by;
        self.centred(centre, size, frame)
    }

    /// With the frame's middle at `centre`, or as near to it as keeps some of it in sight.
    fn centred(self, centre: Point, size: Size, frame: (u32, u32)) -> Self {
        let fitted = frame_area(size, frame);
        let share = |at: f32, view: f32, fitted: f32| {
            let most = ((view + fitted * self.zoom) / 2.0 - KEPT).max(0.0);
            (at - view / 2.0).clamp(-most, most) / fitted.max(1.0)
        };
        let pan = [share(centre.x, size.width, fitted.width), share(centre.y, size.height, fitted.height)];
        Self { pan, ..self }
    }

    /// The zoom at which each pixel of the frame is one of the screen, which has `scale` of them
    /// to a logical one.
    pub fn pixel_zoom(size: Size, frame: (u32, u32), scale: f32) -> f32 {
        let across = frame_area(size, frame).width * scale;
        (frame.0 as f32 / across.max(1.0)).clamp(LEAST, MOST)
    }

    /// Where the zoom is on a slider from 0 to 1 with the frame fitted in the middle, and back.
    pub fn place(&self) -> f32 {
        let far = if self.zoom < 1.0 { -LEAST.ln() } else { MOST.ln() };
        0.5 + 0.5 * (self.zoom.ln() / far).clamp(-1.0, 1.0)
    }

    pub fn zoom_at(place: f32) -> f32 {
        let along = (place.clamp(0.0, 1.0) - 0.5) * 2.0;
        if along < 0.0 { LEAST.powf(-along) } else { MOST.powf(along) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: (u32, u32) = (1920, 1080);
    const SIZE: Size = Size::new(960.0, 640.0);

    fn near(one: f32, other: f32) -> bool {
        (one - other).abs() < 0.01
    }

    #[test]
    fn zooming_keeps_what_is_under_the_pointer_there() {
        let at = Point::new(200.0, 150.0);
        let share = |view: FrameView| {
            let area = view.area(SIZE, FRAME);
            [(at.x - area.x) / area.width, (at.y - area.y) / area.height]
        };
        let near_by = FrameView::FIT.zoomed(3.0, at, SIZE, FRAME);
        assert_eq!(near_by.zoom, 3.0);
        let nearer = near_by.zoomed(5.0, at, SIZE, FRAME);
        for view in [near_by, nearer] {
            let (one, other) = (share(FrameView::FIT), share(view));
            assert!(near(one[0], other[0]) && near(one[1], other[1]), "{one:?} {other:?}");
        }
    }

    #[test]
    fn the_frame_follows_a_drag_but_never_leaves_sight() {
        let view = FrameView::FIT.zoomed(2.0, Point::new(480.0, 320.0), SIZE, FRAME);
        let from = view.area(SIZE, FRAME);
        let to = view.moved(Vector::new(30.0, -20.0), SIZE, FRAME).area(SIZE, FRAME);
        assert!(near(to.x - from.x, 30.0) && near(to.y - from.y, -20.0));
        let gone = view.moved(Vector::new(99_999.0, 0.0), SIZE, FRAME).area(SIZE, FRAME);
        assert!(near(gone.x, SIZE.width - KEPT));
    }

    #[test]
    fn pixel_for_pixel_the_frame_is_as_wide_as_it_says() {
        for scale in [1.0, 1.25, 2.0] {
            let zoom = FrameView::pixel_zoom(SIZE, FRAME, scale);
            let view = FrameView::FIT.zoomed(zoom, Point::new(480.0, 320.0), SIZE, FRAME);
            assert!((view.area(SIZE, FRAME).width * scale - 1920.0).abs() < 0.1);
        }
    }

    #[test]
    fn the_slider_goes_both_ways_from_the_middle() {
        for zoom in [LEAST, 0.5, 1.0, 4.0, MOST] {
            let view = FrameView { zoom, ..FrameView::FIT };
            assert!((FrameView::zoom_at(view.place()) - zoom).abs() < 0.001);
        }
        assert_eq!(FrameView::FIT.place(), 0.5);
        assert_eq!(FrameView::zoom_at(0.5), 1.0);
    }
}
