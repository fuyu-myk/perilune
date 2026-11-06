use etagere::{AtlasAllocator, size2};

pub const ATLAS_SIZE: u32 = 2048;
const GUTTER: u32 = 1;

pub struct Upload {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Packs glyph images into one texture. When it fills up everything is evicted
/// and glyphs are rasterized again on demand.
pub struct Atlas {
    allocator: AtlasAllocator,
    pending: Vec<Upload>,
}

impl Default for Atlas {
    fn default() -> Self {
        Self {
            allocator: AtlasAllocator::new(size2(ATLAS_SIZE as i32, ATLAS_SIZE as i32)),
            pending: Vec::new(),
        }
    }
}

impl Atlas {
    /// Places an image and returns its top-left texel, or hands the pixels back when full.
    pub fn insert(
        &mut self,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<(u32, u32), Vec<u8>> {
        let padded = size2((width + GUTTER) as i32, (height + GUTTER) as i32);
        let Some(allocation) = self.allocator.allocate(padded) else {
            return Err(rgba);
        };
        let x = allocation.rectangle.min.x as u32;
        let y = allocation.rectangle.min.y as u32;
        self.pending.push(Upload {
            x,
            y,
            width,
            height,
            rgba,
        });
        Ok((x, y))
    }

    pub fn clear(&mut self) {
        self.allocator.clear();
        self.pending.clear();
    }

    pub fn take_uploads(&mut self) -> Vec<Upload> {
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placements_do_not_overlap() {
        let mut atlas = Atlas::default();
        let a = atlas.insert(10, 20, vec![0; 800]).unwrap();
        let b = atlas.insert(10, 20, vec![0; 800]).unwrap();
        assert_ne!(a, b);
        assert_eq!(atlas.take_uploads().len(), 2);
        assert!(atlas.take_uploads().is_empty());
    }

    #[test]
    fn a_full_atlas_refuses_until_cleared() {
        let mut atlas = Atlas::default();
        assert!(
            atlas
                .insert(ATLAS_SIZE - 1, ATLAS_SIZE - 1, Vec::new())
                .is_ok()
        );
        assert!(atlas.insert(16, 16, Vec::new()).is_err());
        atlas.clear();
        assert!(atlas.insert(16, 16, Vec::new()).is_ok());
    }
}
