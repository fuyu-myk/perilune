//! Box drawing, U+2500 to U+257F.

use super::Canvas;

/// One of the four lines that leave the cell's centre for an edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Arm {
    Empty,
    Light,
    Heavy,
    Double,
}

const E: Arm = Arm::Empty;
const L: Arm = Arm::Light;
const H: Arm = Arm::Heavy;
const D: Arm = Arm::Double;

/// Arms of each character from U+2500, as `[up, right, down, left]`. Dashed lines,
/// rounded corners and diagonals are drawn specially; their arms say which edges
/// they reach.
const ARMS: [[Arm; 4]; 128] = [
    [E, L, E, L], // ─
    [E, H, E, H], // ━
    [L, E, L, E], // │
    [H, E, H, E], // ┃
    [E, L, E, L], // ┄
    [E, H, E, H], // ┅
    [L, E, L, E], // ┆
    [H, E, H, E], // ┇
    [E, L, E, L], // ┈
    [E, H, E, H], // ┉
    [L, E, L, E], // ┊
    [H, E, H, E], // ┋
    [E, L, L, E], // ┌
    [E, H, L, E], // ┍
    [E, L, H, E], // ┎
    [E, H, H, E], // ┏
    [E, E, L, L], // ┐
    [E, E, L, H], // ┑
    [E, E, H, L], // ┒
    [E, E, H, H], // ┓
    [L, L, E, E], // └
    [L, H, E, E], // ┕
    [H, L, E, E], // ┖
    [H, H, E, E], // ┗
    [L, E, E, L], // ┘
    [L, E, E, H], // ┙
    [H, E, E, L], // ┚
    [H, E, E, H], // ┛
    [L, L, L, E], // ├
    [L, H, L, E], // ┝
    [H, L, L, E], // ┞
    [L, L, H, E], // ┟
    [H, L, H, E], // ┠
    [H, H, L, E], // ┡
    [L, H, H, E], // ┢
    [H, H, H, E], // ┣
    [L, E, L, L], // ┤
    [L, E, L, H], // ┥
    [H, E, L, L], // ┦
    [L, E, H, L], // ┧
    [H, E, H, L], // ┨
    [H, E, L, H], // ┩
    [L, E, H, H], // ┪
    [H, E, H, H], // ┫
    [E, L, L, L], // ┬
    [E, L, L, H], // ┭
    [E, H, L, L], // ┮
    [E, H, L, H], // ┯
    [E, L, H, L], // ┰
    [E, L, H, H], // ┱
    [E, H, H, L], // ┲
    [E, H, H, H], // ┳
    [L, L, E, L], // ┴
    [L, L, E, H], // ┵
    [L, H, E, L], // ┶
    [L, H, E, H], // ┷
    [H, L, E, L], // ┸
    [H, L, E, H], // ┹
    [H, H, E, L], // ┺
    [H, H, E, H], // ┻
    [L, L, L, L], // ┼
    [L, L, L, H], // ┽
    [L, H, L, L], // ┾
    [L, H, L, H], // ┿
    [H, L, L, L], // ╀
    [L, L, H, L], // ╁
    [H, L, H, L], // ╂
    [H, L, L, H], // ╃
    [H, H, L, L], // ╄
    [L, L, H, H], // ╅
    [L, H, H, L], // ╆
    [H, H, L, H], // ╇
    [L, H, H, H], // ╈
    [H, L, H, H], // ╉
    [H, H, H, L], // ╊
    [H, H, H, H], // ╋
    [E, L, E, L], // ╌
    [E, H, E, H], // ╍
    [L, E, L, E], // ╎
    [H, E, H, E], // ╏
    [E, D, E, D], // ═
    [D, E, D, E], // ║
    [E, D, L, E], // ╒
    [E, L, D, E], // ╓
    [E, D, D, E], // ╔
    [E, E, L, D], // ╕
    [E, E, D, L], // ╖
    [E, E, D, D], // ╗
    [L, D, E, E], // ╘
    [D, L, E, E], // ╙
    [D, D, E, E], // ╚
    [L, E, E, D], // ╛
    [D, E, E, L], // ╜
    [D, E, E, D], // ╝
    [L, D, L, E], // ╞
    [D, L, D, E], // ╟
    [D, D, D, E], // ╠
    [L, E, L, D], // ╡
    [D, E, D, L], // ╢
    [D, E, D, D], // ╣
    [E, D, L, D], // ╤
    [E, L, D, L], // ╥
    [E, D, D, D], // ╦
    [L, D, E, D], // ╧
    [D, L, E, L], // ╨
    [D, D, E, D], // ╩
    [L, D, L, D], // ╪
    [D, L, D, L], // ╫
    [D, D, D, D], // ╬
    [E, L, L, E], // ╭
    [E, E, L, L], // ╮
    [L, E, E, L], // ╯
    [L, L, E, E], // ╰
    [E, E, E, E], // ╱
    [E, E, E, E], // ╲
    [E, E, E, E], // ╳
    [E, E, E, L], // ╴
    [L, E, E, E], // ╵
    [E, L, E, E], // ╶
    [E, E, L, E], // ╷
    [E, E, E, H], // ╸
    [H, E, E, E], // ╹
    [E, H, E, E], // ╺
    [E, E, H, E], // ╻
    [E, H, E, L], // ╼
    [L, E, H, E], // ╽
    [E, L, E, H], // ╾
    [H, E, L, E], // ╿
];

/// The arms of a box drawing character as `[up, right, down, left]`.
pub(super) fn arms(ch: char) -> Option<[Arm; 4]> {
    let index = (ch as usize).checked_sub(0x2500)?;
    ARMS.get(index).copied()
}

pub(super) fn draw(canvas: &mut Canvas, ch: char, stroke: i32) {
    let Some(arms) = arms(ch).map(Arms::from) else {
        return;
    };
    match ch {
        '┄'..='┇' => dashed(canvas, arms, stroke, 3),
        '┈'..='┋' => dashed(canvas, arms, stroke, 4),
        '╌'..='╏' => dashed(canvas, arms, stroke, 2),
        '╭'..='╰' => arc(canvas, arms, stroke),
        '╱'..='╳' => diagonal(canvas, ch, stroke),
        _ => {
            side_arms(canvas, arms, stroke);
            side_arms(&mut Transposed(canvas), arms.transposed(), stroke);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Arms {
    up: Arm,
    right: Arm,
    down: Arm,
    left: Arm,
}

impl From<[Arm; 4]> for Arms {
    fn from([up, right, down, left]: [Arm; 4]) -> Self {
        Self {
            up,
            right,
            down,
            left,
        }
    }
}

impl Arms {
    /// The same arms with x and y swapped.
    fn transposed(self) -> Self {
        Self {
            up: self.left,
            right: self.down,
            down: self.right,
            left: self.up,
        }
    }
}

/// Where the arm rules draw: written once for left and right arms, and reused for up
/// and down through [`Transposed`].
trait Surface {
    fn size(&self) -> (i32, i32);
    fn fill(&mut self, x0: i32, y0: i32, x1: i32, y1: i32);
}

impl Surface for Canvas {
    fn size(&self) -> (i32, i32) {
        (self.width(), self.height())
    }

    fn fill(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        Canvas::fill(self, x0, y0, x1, y1);
    }
}

struct Transposed<'a>(&'a mut Canvas);

impl Surface for Transposed<'_> {
    fn size(&self) -> (i32, i32) {
        (self.0.height(), self.0.width())
    }

    fn fill(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.0.fill(y0, x0, y1, x1);
    }
}

/// Start of a stroke `thickness` wide centred across `length`. Every cell rounds the
/// same way, so strokes line up with their neighbours.
fn centred(length: i32, thickness: i32) -> i32 {
    (length - thickness).div_euclid(2)
}

/// The middle of a heavy line across `length`, where shapes that meet lines sit.
pub(super) fn heavy_middle(length: i32, stroke: i32) -> f32 {
    let thickness = thickness(Arm::Heavy, stroke);
    centred(length, thickness) as f32 + thickness as f32 / 2.0
}

fn thickness(arm: Arm, stroke: i32) -> i32 {
    match arm {
        Arm::Empty => 0,
        Arm::Light | Arm::Double => stroke,
        Arm::Heavy => 2 * stroke,
    }
}

fn single(arm: Arm) -> bool {
    matches!(arm, Arm::Light | Arm::Heavy)
}

/// Draws the left and right arms; the up and down arms decide where they stop. A
/// double line is two light rails a stroke apart. Spans are `(start, end)`: where a
/// right arm starts and where a left arm ends.
fn side_arms(surface: &mut impl Surface, arms: Arms, stroke: i32) {
    let (width, height) = surface.size();
    let double_x = centred(width, 3 * stroke);
    let double_y = centred(height, 3 * stroke);
    let through = (double_x, double_x + 3 * stroke);
    let inner = (double_x + 2 * stroke, double_x + stroke);
    let column = |thickness: i32| {
        let start = centred(width, thickness);
        (start, start + thickness)
    };
    let double_across = arms.up == Arm::Double || arms.down == Arm::Double;
    let rails_across = arms.up == Arm::Double && arms.down == Arm::Double;
    let single_across = thickness(arms.up, stroke).max(thickness(arms.down, stroke));
    for (arm, right) in [(arms.left, false), (arms.right, true)] {
        let other = if right { arms.left } else { arms.right };
        let mut paint = |(start, end): (i32, i32), top: i32, thickness: i32| match right {
            true => surface.fill(start, top, width, top + thickness),
            false => surface.fill(0, top, end, top + thickness),
        };
        if single(arm) {
            let own = thickness(arm, stroke);
            let span = match (double_across, other) {
                (true, Arm::Empty) if rails_across => inner,
                (true, _) => through,
                (false, _) if single_across > 0 => column(single_across),
                (false, _) => column(own),
            };
            paint(span, centred(height, own), own);
        } else if arm == Arm::Double {
            let rails = [
                (double_y, arms.up, arms.down),
                (double_y + 2 * stroke, arms.down, arms.up),
            ];
            for (top, near, far) in rails {
                let span = match near {
                    Arm::Double => inner,
                    Arm::Light | Arm::Heavy => column(thickness(near, stroke)),
                    Arm::Empty if other == Arm::Empty && single(far) => {
                        column(thickness(far, stroke))
                    }
                    Arm::Empty => through,
                };
                paint(span, top, stroke);
            }
        }
    }
}

/// Evenly spaced dashes with half a gap at each end, so the pattern repeats across cells.
fn dashed(canvas: &mut Canvas, arms: Arms, stroke: i32, dashes: i32) {
    if arms.left == Arm::Empty {
        dashes_along(&mut Transposed(canvas), thickness(arms.up, stroke), dashes);
    } else {
        dashes_along(canvas, thickness(arms.left, stroke), dashes);
    }
}

fn dashes_along(surface: &mut impl Surface, thickness: i32, dashes: i32) {
    let (length, height) = surface.size();
    let top = centred(height, thickness);
    // Each dash and each gap needs a pixel; a short cell draws fewer dashes.
    let dashes = dashes.min(length / 2).max(1);
    let gap = ((length as f32 / dashes as f32 * 0.4).round() as i32).max(1);
    for dash in 0..dashes {
        let start = length * dash / dashes + gap / 2;
        let end = length * (dash + 1) / dashes - (gap - gap / 2);
        surface.fill(start, top, end.max(start + 1), top + thickness);
    }
}

/// A quarter circle between the midpoints of two edges, ending in straight stubs at
/// least a pixel long so it meets straight lines exactly.
fn arc(canvas: &mut Canvas, arms: Arms, stroke: i32) {
    let (width, height) = (canvas.width() as f32, canvas.height() as f32);
    let half = stroke as f32 / 2.0;
    let x = centred(canvas.width(), stroke) as f32 + half;
    let y = centred(canvas.height(), stroke) as f32 + half;
    let radius = (x.min(width - x).min(y).min(height - y) - 1.0).max(0.0);
    let toward_x = if arms.right == Arm::Empty { -1.0 } else { 1.0 };
    let toward_y = if arms.down == Arm::Empty { -1.0 } else { 1.0 };
    let (centre_x, centre_y) = (x + toward_x * radius, y + toward_y * radius);
    canvas.paint(|px, py| {
        let distance = if (px - centre_x) * toward_x >= 0.0 {
            (py - y).abs()
        } else if (py - centre_y) * toward_y >= 0.0 {
            (px - x).abs()
        } else {
            ((px - centre_x).hypot(py - centre_y) - radius).abs()
        };
        half + 0.5 - distance
    });
}

/// Lines through opposite corners, so diagonals join across cells.
fn diagonal(canvas: &mut Canvas, ch: char, stroke: i32) {
    let (width, height) = (canvas.width() as f32, canvas.height() as f32);
    let length = width.hypot(height);
    let half = stroke as f32 / 2.0;
    canvas.paint(|x, y| {
        let rising = (height * x + width * y - width * height).abs() / length;
        let falling = (height * x - width * y).abs() / length;
        let distance = match ch {
            '╱' => rising,
            '╲' => falling,
            _ => rising.min(falling),
        };
        half + 0.5 - distance
    });
}
