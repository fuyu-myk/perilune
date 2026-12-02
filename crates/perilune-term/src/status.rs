//! Answers to DECRQSS, which asks for a setting as the sequence that would make it, and to
//! DECXCPR, the cursor report that also names the page.

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::CursorShape;

use crate::snapshot::{ScrollRegion, sgr_params};

/// The reply to `DCS $ q <request> ST`, worded as xterm's: the setting after `1 $ r`, or
/// `0 $ r` for a request Perilune does not answer.
pub(crate) fn reply<L>(term: &Term<L>, region: Option<ScrollRegion>, request: &[u8]) -> String {
    let setting = match request {
        b"m" => Some(format!("0{}m", sgr_params(&term.grid().cursor.template))),
        b"r" => {
            let (top, bottom) = region.map_or((1, term.screen_lines()), |region| {
                (region.top, region.bottom)
            });
            Some(format!("{top};{bottom}r"))
        }
        b" q" => Some(format!("{} q", cursor_style_number(term))),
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
pub(crate) fn extended_cursor_report<L>(term: &Term<L>, region: Option<ScrollRegion>) -> String {
    let point = term.grid().cursor.point;
    let top = match region {
        Some(region) if term.mode().contains(TermMode::ORIGIN) => region.top - 1,
        _ => 0,
    };
    let line = usize::try_from(point.line.0)
        .unwrap_or(0)
        .saturating_sub(top);
    format!("\x1b[?{};{};1R", line + 1, point.column.0 + 1)
}
