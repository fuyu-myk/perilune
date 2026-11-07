//! Block elements, U+2580 to U+259F.

use super::Canvas;

/// Coverage of the light, medium and dark shades.
const SHADES: [u8; 3] = [0x40, 0x80, 0xc0];

const UPPER_LEFT: u8 = 1;
const UPPER_RIGHT: u8 = 2;
const LOWER_LEFT: u8 = 4;
const LOWER_RIGHT: u8 = 8;

/// Quadrants of U+2596 to U+259F.
const QUADRANTS: [u8; 10] = [
    LOWER_LEFT,
    LOWER_RIGHT,
    UPPER_LEFT,
    UPPER_LEFT | LOWER_LEFT | LOWER_RIGHT,
    UPPER_LEFT | LOWER_RIGHT,
    UPPER_LEFT | UPPER_RIGHT | LOWER_LEFT,
    UPPER_LEFT | UPPER_RIGHT | LOWER_RIGHT,
    UPPER_RIGHT,
    UPPER_RIGHT | LOWER_LEFT,
    UPPER_RIGHT | LOWER_LEFT | LOWER_RIGHT,
];

pub(super) fn draw(canvas: &mut Canvas, ch: char) {
    let (width, height) = (canvas.width(), canvas.height());
    let code = ch as i32;
    match ch {
        '▀' => canvas.fill(0, 0, width, part(height, 4)),
        '▁'..='█' => canvas.fill(0, part(height, 0x2588 - code), width, height),
        '▉'..='▏' => canvas.fill(0, 0, part(width, 0x2590 - code), height),
        '▐' => canvas.fill(part(width, 4), 0, width, height),
        '░'..='▓' => {
            let alpha = SHADES[(code - 0x2591) as usize];
            canvas.shade(0, 0, width, height, alpha);
        }
        '▔' => canvas.fill(0, 0, width, part(height, 1)),
        '▕' => canvas.fill(part(width, 7), 0, width, height),
        '▖'..='▟' => quadrants(canvas, QUADRANTS[(code - 0x2596) as usize]),
        _ => {}
    }
}

/// `eighths` of `length`, rounded, so every split of a cell lands on the same pixel.
fn part(length: i32, eighths: i32) -> i32 {
    (length * eighths + 4) / 8
}

fn quadrants(canvas: &mut Canvas, mask: u8) {
    let (width, height) = (canvas.width(), canvas.height());
    let (middle_x, middle_y) = (part(width, 4), part(height, 4));
    let corners = [
        (UPPER_LEFT, 0, 0, middle_x, middle_y),
        (UPPER_RIGHT, middle_x, 0, width, middle_y),
        (LOWER_LEFT, 0, middle_y, middle_x, height),
        (LOWER_RIGHT, middle_x, middle_y, width, height),
    ];
    for (bit, x0, y0, x1, y1) in corners {
        if mask & bit != 0 {
            canvas.fill(x0, y0, x1, y1);
        }
    }
}
