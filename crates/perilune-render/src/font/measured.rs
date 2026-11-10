//! Cell metrics already measured, by scale, since the font last changed. Panes drawn at
//! different zooms switch scale every frame, and measuring takes the font system.

use std::collections::HashMap;

use super::CellMetrics;

/// More scales than this, as when a pane's zoom follows a window being dragged larger,
/// start the cache afresh.
const MAX_SCALES: usize = 16;

#[derive(Debug, Default)]
pub(super) struct Measured(HashMap<u32, CellMetrics>);

impl Measured {
    pub(super) fn get(&self, scale: f32) -> Option<CellMetrics> {
        self.0.get(&scale.to_bits()).copied()
    }

    pub(super) fn insert(&mut self, scale: f32, metrics: CellMetrics) {
        if self.0.len() >= MAX_SCALES {
            self.0.clear();
        }
        self.0.insert(scale.to_bits(), metrics);
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::super::{FontSpec, Rasterizer};
    use super::*;

    fn menlo() -> FontSpec {
        FontSpec {
            family: "Menlo".into(),
            size: 13.0,
            line_height: 1.2,
            ligatures: false,
        }
    }

    const MARKED: CellMetrics = CellMetrics {
        width: 99.0,
        height: 31.0,
        baseline: 24.0,
        stroke: 2.0,
    };

    #[test]
    fn switching_scales_reuses_each_scales_measurements() {
        let mut rasterizer = Rasterizer::default();
        rasterizer.configure(&menlo(), 2.0);
        let retina = rasterizer.metrics();
        assert!(!rasterizer.configure(&menlo(), 1.0));
        assert_ne!(rasterizer.metrics(), retina);
        // Measured again, this would come out as before; kept, nothing is measured.
        rasterizer.measured.insert(2.0, MARKED);
        assert!(!rasterizer.configure(&menlo(), 2.0));
        assert_eq!(rasterizer.metrics(), Some(MARKED));
        let bigger = FontSpec {
            size: 20.0,
            ..menlo()
        };
        assert!(
            rasterizer.configure(&bigger, 2.0),
            "a new font is measured afresh"
        );
        assert_ne!(rasterizer.metrics(), Some(MARKED));
        assert_eq!(rasterizer.measured.0.len(), 1);
    }

    #[test]
    fn many_scales_start_the_cache_afresh() {
        let mut measured = Measured::default();
        for step in 0..MAX_SCALES {
            measured.insert(1.0 + step as f32 / 10.0, MARKED);
        }
        assert_eq!(measured.0.len(), MAX_SCALES);
        measured.insert(9.0, MARKED);
        assert_eq!(measured.0.len(), 1);
        assert_eq!(measured.get(9.0), Some(MARKED));
        assert_eq!(measured.get(1.0), None);
    }
}
