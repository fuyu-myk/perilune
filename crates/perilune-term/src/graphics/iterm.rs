//! iTerm2's inline images. Transfers that are not inline would be file downloads in
//! iTerm2; they are ignored here.

use super::{Graphics, Outcome, Placement, Room, Size, decode};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Extent {
    Auto,
    Cells(u32),
    Pixels(u32),
    Percent(u32),
}

impl Extent {
    fn parse(text: &str) -> Self {
        let number = |digits: &str| digits.trim().parse::<u32>().ok();
        if let Some(pixels) = text.strip_suffix("px").and_then(number) {
            Extent::Pixels(pixels)
        } else if let Some(percent) = text.strip_suffix('%').and_then(number) {
            Extent::Percent(percent.min(100))
        } else {
            number(text).map_or(Extent::Auto, Extent::Cells)
        }
    }

    fn cells(self, cell: u32, screen: usize) -> Option<u32> {
        match self {
            Extent::Auto => None,
            Extent::Cells(cells) => Some(cells),
            Extent::Pixels(pixels) => Some(pixels.div_ceil(cell.max(1))),
            Extent::Percent(percent) => Some((screen as u32 * percent).div_ceil(100)),
        }
        .filter(|cells| *cells > 0)
    }
}

impl Graphics {
    pub fn iterm(&mut self, body: &[u8], room: Room) -> Outcome {
        let Some(split) = body.iter().position(|byte| *byte == b':') else {
            return Outcome::default();
        };
        let arguments = String::from_utf8_lossy(&body[..split]);
        let mut inline = false;
        let mut width = Extent::Auto;
        let mut height = Extent::Auto;
        let mut keep_ratio = true;
        for pair in arguments.split(';') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            match key {
                "inline" => inline = value == "1",
                "width" => width = Extent::parse(value),
                "height" => height = Extent::parse(value),
                "preserveAspectRatio" => keep_ratio = value != "0",
                _ => {}
            }
        }
        if !inline {
            return Outcome::default();
        }
        let Ok(pixels) = decode::base64(&body[split + 1..]).and_then(|data| decode::png(&data))
        else {
            return Outcome::default();
        };
        let (cell_width, cell_height) = self.cell();
        let size = Size {
            columns: width.cells(cell_width, room.columns),
            rows: height.cells(cell_height, room.lines),
        };
        let (columns, rows) = self.fit(pixels.width, pixels.height, size, Some(room));
        let id = self.own_id();
        let stretch = !keep_ratio && size.columns.is_some() && size.rows.is_some();
        self.store(id, pixels, columns, rows, stretch);
        Outcome {
            reply: None,
            place: Some(Placement {
                image: id,
                columns,
                rows,
                keep_cursor: false,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    use super::*;

    const ROOM: Room = Room {
        column: 0,
        columns: 80,
        lines: 24,
    };

    fn body(arguments: &str) -> Vec<u8> {
        let png = decode::encode_png(40, 20, &[7; 40 * 20 * 4]);
        format!("{arguments}:{}", STANDARD.encode(png)).into_bytes()
    }

    #[test]
    fn inline_images_are_placed_at_their_natural_size() {
        let mut graphics = Graphics::default();
        graphics.set_cell_size(10, 20);
        let place = graphics
            .iterm(&body("inline=1;width=auto;height=auto"), ROOM)
            .place
            .unwrap();
        assert_eq!((place.columns, place.rows), (4, 1));
    }

    #[test]
    fn sizes_can_be_given_in_cells_pixels_or_percent() {
        assert_eq!(Extent::parse("12").cells(10, 80), Some(12));
        assert_eq!(Extent::parse("25px").cells(10, 80), Some(3));
        assert_eq!(Extent::parse("50%").cells(10, 80), Some(40));
        assert_eq!(Extent::parse("auto").cells(10, 80), None);
    }

    #[test]
    fn downloads_are_ignored() {
        let mut graphics = Graphics::default();
        assert_eq!(
            graphics.iterm(&body("name=eA==;size=4"), ROOM),
            Outcome::default()
        );
    }
}
