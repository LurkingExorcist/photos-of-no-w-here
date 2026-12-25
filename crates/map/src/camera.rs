/// What part of the map is on the screen. Map units are cells, screen units are CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub x: f64,
    pub y: f64,
    /// Pixels per cell.
    pub zoom: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

const MAX_ZOOM: f64 = 700.0;

impl Bounds {
    pub fn of(cells: &[(i32, i32)]) -> Self {
        let edge = |axis: fn(&(i32, i32)) -> i32| {
            let min = cells.iter().map(axis).min().unwrap_or(0);
            let max = cells.iter().map(axis).max().unwrap_or(0);
            (min as f64, max as f64 + 1.0)
        };
        let ((left, right), (top, bottom)) = (edge(|c| c.0), edge(|c| c.1));
        Self { left, top, right, bottom }
    }

    fn fitting_zoom(&self, (w, h): (f64, f64)) -> f64 {
        (w / (self.right - self.left)).min(h / (self.bottom - self.top)) * 0.92
    }
}

impl Camera {
    pub fn fit(bounds: &Bounds, screen: (f64, f64)) -> Self {
        Self {
            x: (bounds.left + bounds.right) / 2.0,
            y: (bounds.top + bounds.bottom) / 2.0,
            zoom: bounds.fitting_zoom(screen).min(MAX_ZOOM),
        }
    }

    pub fn to_map(self, (px, py): (f64, f64), (w, h): (f64, f64)) -> (f64, f64) {
        (self.x + (px - w / 2.0) / self.zoom, self.y + (py - h / 2.0) / self.zoom)
    }

    pub fn pan(&mut self, dx: f64, dy: f64, bounds: &Bounds) {
        self.x = (self.x - dx / self.zoom).clamp(bounds.left, bounds.right);
        self.y = (self.y - dy / self.zoom).clamp(bounds.top, bounds.bottom);
    }

    /// Zooms so that the map point under `at` stays there.
    pub fn zoom_at(&mut self, at: (f64, f64), factor: f64, screen: (f64, f64), bounds: &Bounds) {
        let before = self.to_map(at, screen);
        let min = bounds.fitting_zoom(screen).min(MAX_ZOOM) * 0.6;
        self.zoom = (self.zoom * factor).clamp(min, MAX_ZOOM);
        let after = self.to_map(at, screen);
        self.x += before.0 - after.0;
        self.y += before.1 - after.1;
        self.pan(0.0, 0.0, bounds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f64, f64) = (800.0, 600.0);

    #[test]
    fn zoom_keeps_the_point_under_the_cursor() {
        let bounds = Bounds::of(&[(-30, -20), (29, 19)]);
        let mut camera = Camera::fit(&bounds, SCREEN);
        let before = camera.to_map((500.0, 250.0), SCREEN);
        camera.zoom_at((500.0, 250.0), 4.0, SCREEN, &bounds);
        let after = camera.to_map((500.0, 250.0), SCREEN);
        assert!((before.0 - after.0).abs() < 1e-9 && (before.1 - after.1).abs() < 1e-9);
    }

    #[test]
    fn camera_never_loses_the_map() {
        let bounds = Bounds::of(&[(0, 0), (9, 9)]);
        let mut camera = Camera::fit(&bounds, SCREEN);
        camera.pan(1e6, -1e6, &bounds);
        assert_eq!((camera.x, camera.y), (0.0, 10.0));
        camera.zoom_at((0.0, 0.0), 1e9, SCREEN, &bounds);
        assert_eq!(camera.zoom, MAX_ZOOM);
    }
}
