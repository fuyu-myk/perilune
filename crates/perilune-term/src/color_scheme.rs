//! Whether the terminal is light or dark, which programs ask with `CSI ? 996 n` and, while
//! they set mode 2031, are told when it changes.

use alacritty_terminal::vte::ansi::Rgb;

/// Dark when the background's luma is under half, the line Neovim draws when it reads the
/// background, so the two always agree.
pub fn is_dark(background: Rgb) -> bool {
    let luma = 299 * u32::from(background.r)
        + 587 * u32::from(background.g)
        + 114 * u32::from(background.b);
    luma < 1000 * 255 / 2
}

/// The answer to `CSI ? 996 n`, also sent unasked to a program that set mode 2031.
pub fn report(dark: bool) -> String {
    format!("\x1b[?997;{}n", if dark { 1 } else { 2 })
}

/// Whether `bytes` are such a report and nothing else.
pub fn is_report(bytes: &[u8]) -> bool {
    [true, false]
        .into_iter()
        .any(|dark| report(dark).as_bytes() == bytes)
}
