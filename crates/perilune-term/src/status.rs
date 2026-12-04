//! Answers to DECRQSS, which asks for a setting as the sequence that would make it, and to
//! DECXCPR, the cursor report that also names the page.

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::CursorShape;

use crate::snapshot::sgr_params;

/// The reply to `DCS $ q <request> ST`, worded as xterm's: the setting after `1 $ r`, or
/// `0 $ r` for a request Perilune does not answer.
pub(crate) fn reply<L>(term: &Term<L>, request: &[u8]) -> String {
    let setting = match request {
        b"m" => Some(format!("0{}m", sgr_params(&term.grid().cursor.template))),
        b"r" => {
            let region = term.scroll_region();
            Some(format!("{};{}r", region.start.0 + 1, region.end.0))
        }
        b" q" => Some(format!("{} q", cursor_style_number(term))),
        b"s" => {
            let (left, right) = term.margins().map_or((0, term.last_column().0), |margins| {
                (margins.left.0, margins.right.0)
            });
            Some(format!("{};{}s", left + 1, right + 1))
        }
        _ => None,
    };
    match setting {
        Some(setting) => format!("\x1bP1$r{setting}\x1b\\"),
        None => "\x1bP0$r\x1b\\".to_owned(),
    }
}

/// DECSCUSR's number for the cursor's shape and whether it blinks.
fn cursor_style_number<L>(term: &Term<L>) -> u8 {
    let style = term.cursor_style();
    let steady = u8::from(!style.blinking);
    match style.shape {
        CursorShape::Underline => 3 + steady,
        CursorShape::Beam => 5 + steady,
        CursorShape::Block | CursorShape::HollowBlock | CursorShape::Hidden => 1 + steady,
    }
}

/// The reply to `CSI ? 6 n`: the cursor's line and column, from the region's top in origin
/// mode as a cursor report counts them, on page 1.
pub(crate) fn extended_cursor_report<L>(term: &Term<L>) -> String {
    let point = term.grid().cursor.point;
    let top = if term.mode().contains(TermMode::ORIGIN) {
        term.scroll_region().start.0
    } else {
        0
    };
    // A cursor restored above the region still reports its first row, as CPR does. The
    // column counts from the left margin likewise.
    let line = (point.line.0 - top).max(0);
    let left = match term.margins() {
        Some(margins) if term.mode().contains(TermMode::ORIGIN) => margins.left.0,
        _ => 0,
    };
    let column = point.column.0.saturating_sub(left);
    format!("\x1b[?{};{};1R", line + 1, column + 1)
}
