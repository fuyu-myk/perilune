//! How a viewer pane shows a screen sized by its owner, as screen sharing does: drawn
//! smaller when the pane is smaller, with blank margins when it is larger.

use iced::{Point, Rectangle, Size};

/// The smallest a viewer pane draws; smaller panes cut the screen off instead.
const MIN_ZOOM: f32 = 0.25;
/// Fonts shrink in half points, so only a few sizes of each glyph are ever cached.
const FONT_STEP: f32 = 0.5;

/// Where the owner's grid sits in a viewer pane, and how much smaller it is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub zoom: f32,
    /// One cell at that zoom, in logical points.
    pub cell: Size,
    /// The grid with its padding, from the pane's top left. It may run past the pane
    /// when even the smallest zoom does not fit.
    pub bounds: Rectangle,
}

impl Fit {
    /// The grid's rectangle on screen for a pane at `pane`, kept inside it.
    pub fn within(&self, pane: Rectangle) -> Rectangle {
        let placed = Rectangle::new(
            Point::new(pane.x + self.bounds.x, pane.y + self.bounds.y),
            self.bounds.size(),
        );
        placed.intersection(&pane).unwrap_or(pane)
    }
}

/// What a fit depends on, to tell when it must be worked out again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitKey {
    pub available: Size,
    pub grid: (u16, u16),
    pub font_size: f32,
    pub scale: f32,
    pub padding: f32,
}

/// The largest zoom up to 1, in font steps, at which a `grid` of columns and rows fits in
/// `available` with `padding` around it, centred. `measure` gives a cell's logical size at
/// a zoom, as the renderer will draw it.
pub fn fit(key: FitKey, measure: impl Fn(f32) -> Size) -> Fit {
    let (columns, rows) = (f32::from(key.grid.0), f32::from(key.grid.1));
    let content = |cell: Size| {
        Size::new(
            columns * cell.width + 2.0 * key.padding,
            rows * cell.height + 2.0 * key.padding,
        )
    };
    let fits = |cell: Size| {
        let size = content(cell);
        size.width <= key.available.width + 0.5 && size.height <= key.available.height + 0.5
    };
    let mut zoom = 1.0;
    let mut cell = measure(zoom);
    if !fits(cell) {
        let room =
            |extent: f32, cells: f32, cell: f32| (extent - 2.0 * key.padding) / (cells * cell);
        let ratio = room(key.available.width, columns, cell.width).min(room(
            key.available.height,
            rows,
            cell.height,
        ));
        zoom = in_steps(ratio, key.font_size);
        cell = measure(zoom);
        // Cells are whole device pixels, so a zoom can come out a little large.
        while !fits(cell) && zoom > MIN_ZOOM {
            zoom = in_steps(zoom - FONT_STEP / key.font_size, key.font_size);
            cell = measure(zoom);
        }
    }
    let size = content(cell);
    let offset = |room: f32, used: f32| ((room - used) / 2.0).max(0.0).floor();
    Fit {
        zoom,
        cell,
        bounds: Rectangle::new(
            Point::new(
                offset(key.available.width, size.width),
                offset(key.available.height, size.height),
            ),
            size,
        ),
    }
}

/// `zoom` rounded down to a whole step of the font's size, within the bounds.
fn in_steps(zoom: f32, font_size: f32) -> f32 {
    if !zoom.is_finite() || font_size <= 0.0 {
        return MIN_ZOOM;
    }
    let size = (font_size * zoom / FONT_STEP).floor() * FONT_STEP;
    (size / font_size).clamp(MIN_ZOOM, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: Size = Size::new(10.0, 20.0);

    /// Cells as a renderer rounding to whole pixels would draw them.
    fn measure(zoom: f32) -> Size {
        Size::new((CELL.width * zoom).ceil(), (CELL.height * zoom).ceil())
    }

    fn key(available: Size, grid: (u16, u16)) -> FitKey {
        FitKey {
            available,
            grid,
            font_size: 14.0,
            scale: 1.0,
            padding: 4.0,
        }
    }

    #[test]
    fn a_larger_pane_draws_full_size_with_even_margins() {
        let fit = fit(key(Size::new(1000.0, 600.0), (80, 24)), measure);
        assert_eq!(fit.zoom, 1.0);
        assert_eq!(fit.cell, CELL);
        assert_eq!(fit.bounds.size(), Size::new(808.0, 488.0));
        assert_eq!(fit.bounds.position(), Point::new(96.0, 56.0));
    }

    #[test]
    fn a_smaller_pane_shrinks_the_font_in_half_points_until_it_fits() {
        let available = Size::new(408.0, 600.0);
        let fit = fit(key(available, (80, 24)), measure);
        assert!(fit.zoom < 1.0);
        let size = fit.zoom * 14.0;
        assert_eq!(
            size,
            (size * 2.0).round() / 2.0,
            "a half point step: {size}"
        );
        assert!(fit.bounds.width <= available.width);
        assert!(fit.bounds.height <= available.height);
        assert_eq!(fit.bounds.x, 0.0);
        assert!(
            measure(fit.zoom + 0.5 / 14.0).width * 80.0 + 8.0 > available.width,
            "and no larger than needed"
        );
    }

    #[test]
    fn a_tiny_pane_stops_at_the_smallest_zoom_and_cuts_the_screen_off() {
        let fit = fit(key(Size::new(50.0, 40.0), (200, 60)), measure);
        assert_eq!(fit.zoom, MIN_ZOOM);
        assert_eq!(fit.bounds.position(), Point::ORIGIN);
        let pane = Rectangle::new(Point::new(100.0, 100.0), Size::new(50.0, 40.0));
        assert_eq!(fit.within(pane), pane);
    }

    #[test]
    fn the_grid_is_placed_inside_the_pane() {
        let fit = fit(key(Size::new(1000.0, 600.0), (80, 24)), measure);
        let pane = Rectangle::new(Point::new(10.0, 30.0), Size::new(1000.0, 600.0));
        assert_eq!(
            fit.within(pane),
            Rectangle::new(Point::new(106.0, 86.0), Size::new(808.0, 488.0))
        );
    }

    #[test]
    fn steps_round_down_and_stay_in_bounds() {
        assert_eq!(in_steps(0.5, 14.0), 0.5);
        assert_eq!(in_steps(0.52, 14.0), 7.0 / 14.0);
        assert_eq!(in_steps(2.0, 14.0), 1.0);
        assert_eq!(in_steps(0.01, 14.0), MIN_ZOOM);
        assert_eq!(in_steps(f32::NAN, 14.0), MIN_ZOOM);
    }
}
