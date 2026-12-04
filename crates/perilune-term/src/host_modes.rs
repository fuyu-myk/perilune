//! Modes a session host must act on too: 2048, whose size reports the host sends, and
//! 2027, whose clusters the host's screen must join as the window's does. A window cannot
//! tell an older host from a newer one, so it answers DECRQM for these as unknown, and a
//! host that knows them puts its own answer in its place on the way to the program. An
//! older host passes the window's on, so no program counts on what it lacks; Neovim, for
//! one, stops watching for SIGWINCH once it has mode 2048.

use alacritty_terminal::term::TermMode;

/// Each mode with the flag that keeps it.
const HOST_MODES: [(u16, TermMode); 2] = [
    (2048, TermMode::IN_BAND_RESIZE),
    (2027, TermMode::GRAPHEME_CLUSTERS),
];

/// A window's answer: DECRQM's reply for one of these modes says it is unknown.
pub fn unconfirmed(reply: String) -> String {
    match host_mode(reply.as_bytes()) {
        Some((mode, _)) => format!("\x1b[?{mode};0$y"),
        None => reply,
    }
}

/// A host's answer in place of a window's reply that left one of these modes unknown: set
/// or reset as `mode` has it.
pub fn confirmed(reply: Vec<u8>, mode: TermMode) -> Vec<u8> {
    match host_mode(&reply) {
        Some((number, flag)) if reply.ends_with(b";0$y") => {
            let state = if mode.contains(flag) { 1 } else { 2 };
            format!("\x1b[?{number};{state}$y").into_bytes()
        }
        _ => reply,
    }
}

/// The mode a reply to DECRQM is for, when it is one of these and the reply is all there is.
fn host_mode(reply: &[u8]) -> Option<(u16, TermMode)> {
    let body = reply.strip_prefix(b"\x1b[?")?.strip_suffix(b"$y")?;
    let (number, state) = body.split_at(body.iter().position(|byte| *byte == b';')?);
    if !matches!(state, [b';', b'0'..=b'4']) {
        return None;
    }
    HOST_MODES
        .into_iter()
        .find(|(mode, _)| mode.to_string().as_bytes() == number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_reports_host_modes_as_unknown_and_leaves_the_rest() {
        assert_eq!(unconfirmed("\x1b[?2048;2$y".into()), "\x1b[?2048;0$y");
        assert_eq!(unconfirmed("\x1b[?2048;1$y".into()), "\x1b[?2048;0$y");
        assert_eq!(unconfirmed("\x1b[?2027;1$y".into()), "\x1b[?2027;0$y");
        assert_eq!(unconfirmed("\x1b[?2031;2$y".into()), "\x1b[?2031;2$y");
        assert_eq!(unconfirmed("\x1b[2048;2$y".into()), "\x1b[2048;2$y");
        assert_eq!(unconfirmed("\x1b[?62;4;22c".into()), "\x1b[?62;4;22c");
    }

    #[test]
    fn a_host_answers_for_itself_only_where_the_window_said_unknown() {
        let on = TermMode::IN_BAND_RESIZE;
        let off = TermMode::empty();
        assert_eq!(confirmed(b"\x1b[?2048;0$y".to_vec(), on), b"\x1b[?2048;1$y");
        assert_eq!(
            confirmed(b"\x1b[?2048;0$y".to_vec(), off),
            b"\x1b[?2048;2$y"
        );
        assert_eq!(
            confirmed(b"\x1b[?2048;1$y".to_vec(), off),
            b"\x1b[?2048;1$y"
        );
        assert_eq!(
            confirmed(b"\x1b[?2027;0$y".to_vec(), on),
            b"\x1b[?2027;2$y",
            "each mode answers for its own flag"
        );
        assert_eq!(
            confirmed(b"\x1b[?2027;0$y".to_vec(), TermMode::GRAPHEME_CLUSTERS),
            b"\x1b[?2027;1$y"
        );
        assert_eq!(confirmed(b"\x1b[?2031;0$y".to_vec(), on), b"\x1b[?2031;0$y");
        assert_eq!(
            confirmed(b"x\x1b[?2048;0$y".to_vec(), on),
            b"x\x1b[?2048;0$y"
        );
    }
}
