//! Mode 2048: a program that sets it hears the size in band, at once and whenever the
//! pty's size changes. The host owns that size, so it alone sends them; windows ignore the
//! request.

use perilune_proto::WinSize;
use perilune_term::alacritty_terminal::term::TermMode;

use super::Session;

/// `CSI 48 ; rows ; columns ; height ; width t`, the pixels as the pty is told them.
fn size_report(size: WinSize) -> String {
    format!(
        "\x1b[48;{};{};{};{}t",
        size.rows, size.cols, size.pixel_height, size.pixel_width
    )
}

impl Session {
    /// Tells a program that asked the size the pty now has.
    pub(super) fn report_size(&self, size: WinSize) {
        if self.screen.term().mode().contains(TermMode::IN_BAND_RESIZE) {
            self.write_pty(size_report(size).into_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_gives_rows_and_columns_then_height_and_width() {
        let size = WinSize {
            cols: 100,
            rows: 30,
            pixel_width: 800,
            pixel_height: 600,
        };
        assert_eq!(size_report(size), "\x1b[48;30;100;600;800t");
    }
}
