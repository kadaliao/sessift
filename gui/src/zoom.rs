//! Zoom and pan of the enlarged image. It opens fitted to the window, and zooms by pinching,
//! ⌘-scrolling, ⌘+ / ⌘- / ⌘0, a double click or the buttons under it; bigger than the window,
//! it moves by dragging or scrolling.
//!
//! Sizes are in points. `actual` is the image at its actual size, one image pixel to a screen
//! pixel; `room` is the space it is shown in.

use eframe::egui::Vec2;

/// The most it enlarges: eight screen pixels to an image pixel.
pub const MAX: f32 = 8.0;
/// One press of ⌘+ or ⌘-, or of a button.
pub const STEP: f32 = 1.25;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Zoom {
    /// Screen pixels per image pixel. `None` fits the image in its room, never past its
    /// actual size, and keeps fitting it as the window resizes.
    scale: Option<f32>,
    /// The image's center from the room's.
    offset: Vec2,
}

impl Zoom {
    /// The scale that shows all of the image, at most its actual size.
    pub fn fit(actual: Vec2, room: Vec2) -> f32 {
        (room.x / actual.x).min(room.y / actual.y).min(1.0)
    }

    pub fn scale(&self, actual: Vec2, room: Vec2) -> f32 {
        self.scale.unwrap_or_else(|| Self::fit(actual, room))
    }

    pub fn fitted(&self) -> bool {
        self.scale.is_none()
    }

    /// The image's size and its center from the room's center.
    pub fn shown(&mut self, actual: Vec2, room: Vec2) -> (Vec2, Vec2) {
        self.clamp(actual, room);
        (actual * self.scale(actual, room), self.offset)
    }

    /// Bigger than its room in some direction, so dragging moves it.
    pub fn pannable(&self, actual: Vec2, room: Vec2) -> bool {
        let size = actual * self.scale(actual, room);
        size.x > room.x + 0.5 || size.y > room.y + 0.5
    }

    pub fn can_zoom_in(&self, actual: Vec2, room: Vec2) -> bool {
        self.scale(actual, room) < MAX.max(Self::fit(actual, room)) - 1e-3
    }

    pub fn can_zoom_out(&self) -> bool {
        !self.fitted()
    }

    /// Zoom by `factor`, keeping the point `anchor` (from the room's center) where it is.
    /// Down to the fitting scale, which then follows the window again.
    pub fn zoom_by(&mut self, factor: f32, anchor: Vec2, actual: Vec2, room: Vec2) {
        let fit = Self::fit(actual, room);
        let old = self.scale(actual, room);
        let new = (old * factor).clamp(fit, MAX.max(fit));
        if new <= fit * 1.001 {
            *self = Self::default();
            return;
        }
        self.offset = anchor - (anchor - self.offset) * (new / old);
        self.scale = Some(new);
        self.clamp(actual, room);
    }

    /// A double click: from fitted to the actual size (twice that for an image that already
    /// shows at its actual size), around the point clicked; zoomed, back to fitted.
    pub fn toggle(&mut self, anchor: Vec2, actual: Vec2, room: Vec2) {
        if !self.fitted() {
            *self = Self::default();
            return;
        }
        let fit = Self::fit(actual, room);
        let target = if fit < 0.999 { 1.0 } else { 2.0 };
        self.zoom_by(target / fit, anchor, actual, room);
    }

    pub fn pan(&mut self, by: Vec2, actual: Vec2, room: Vec2) {
        if self.fitted() {
            return;
        }
        self.offset += by;
        self.clamp(actual, room);
    }

    /// Keep the window covered: an edge of an image bigger than its room stops at the
    /// room's edge, and one smaller sits in the middle.
    fn clamp(&mut self, actual: Vec2, room: Vec2) {
        let size = actual * self.scale(actual, room);
        let slack = ((size - room) / 2.0).max(Vec2::ZERO);
        self.offset = self.offset.clamp(-slack, slack);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    const ROOM: Vec2 = vec2(800.0, 600.0);

    #[test]
    fn opens_fitted_and_never_enlarges_past_actual_size() {
        let mut z = Zoom::default();
        // A big screenshot shrinks to the room's height.
        let big = vec2(1600.0, 1000.0);
        assert_eq!(z.shown(big, ROOM), (vec2(800.0, 500.0), Vec2::ZERO));
        // A small one stays at its actual size.
        let small = vec2(200.0, 100.0);
        assert_eq!(z.shown(small, ROOM).0, small);
        assert!(!z.pannable(big, ROOM));
        assert!(!z.can_zoom_out());
    }

    #[test]
    fn zooms_around_the_anchor() {
        let big = vec2(1600.0, 1000.0);
        let mut z = Zoom::default();
        // Double the scale around a point 100 to the right of the middle: it stays put, so
        // the image's center moves 100 to the left.
        z.zoom_by(2.0, vec2(100.0, 0.0), big, ROOM);
        assert_eq!(z.scale(big, ROOM), 1.0);
        let (size, offset) = z.shown(big, ROOM);
        assert_eq!(size, big);
        assert_eq!(offset, vec2(-100.0, 0.0));
        assert!(z.pannable(big, ROOM));
    }

    #[test]
    fn pans_only_as_far_as_the_edges() {
        let big = vec2(1600.0, 1000.0);
        let mut z = Zoom::default();
        z.pan(vec2(50.0, 0.0), big, ROOM);
        assert_eq!(z.shown(big, ROOM).1, Vec2::ZERO, "fitted: nothing to pan");
        z.zoom_by(2.0, Vec2::ZERO, big, ROOM);
        z.pan(vec2(10_000.0, -10_000.0), big, ROOM);
        // 1600×1000 in 800×600: 400 to each side, 200 up and down.
        assert_eq!(z.shown(big, ROOM).1, vec2(400.0, -200.0));
    }

    #[test]
    fn zooming_out_to_the_fit_fits_again() {
        let big = vec2(1600.0, 1000.0);
        let mut z = Zoom::default();
        z.zoom_by(STEP, Vec2::ZERO, big, ROOM);
        assert!(!z.fitted());
        z.zoom_by(1.0 / STEP / STEP, Vec2::ZERO, big, ROOM);
        assert!(
            z.fitted(),
            "no smaller than fitted, and back to following the window"
        );
        // Fitted follows the room as the window grows.
        assert_eq!(z.shown(big, vec2(1600.0, 1200.0)).0, big);
    }

    #[test]
    fn stops_at_the_most() {
        let big = vec2(1600.0, 1000.0);
        let mut z = Zoom::default();
        for _ in 0..50 {
            z.zoom_by(STEP, Vec2::ZERO, big, ROOM);
        }
        assert_eq!(z.scale(big, ROOM), MAX);
        assert!(!z.can_zoom_in(big, ROOM));
    }

    #[test]
    fn double_click_goes_to_actual_size_and_back() {
        let big = vec2(1600.0, 1000.0);
        let mut z = Zoom::default();
        z.toggle(Vec2::ZERO, big, ROOM);
        assert_eq!(z.scale(big, ROOM), 1.0);
        z.toggle(Vec2::ZERO, big, ROOM);
        assert!(z.fitted());
        // Already at its actual size: twice that.
        let small = vec2(200.0, 100.0);
        z.toggle(Vec2::ZERO, small, ROOM);
        assert_eq!(z.scale(small, ROOM), 2.0);
    }

    #[test]
    fn a_window_big_enough_centers_the_image() {
        let big = vec2(1600.0, 1000.0);
        let mut z = Zoom::default();
        z.zoom_by(2.0, Vec2::ZERO, big, ROOM);
        z.pan(vec2(400.0, 0.0), big, ROOM);
        // The window grows to show all of it: the image goes back to the middle.
        assert_eq!(z.shown(big, vec2(1700.0, 1100.0)).1, Vec2::ZERO);
    }
}
