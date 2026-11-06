//! Mouse events reported to programs that enabled mouse tracking.

use perilune_term::alacritty_terminal::term::TermMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    Hover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Press,
    Release,
    Motion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

pub fn wants_reports(mode: TermMode) -> bool {
    mode.intersects(TermMode::MOUSE_MODE)
}

/// The bytes to send, or `None` when the program did not ask for this kind of event.
pub fn encode(
    button: Button,
    action: Action,
    column: usize,
    line: usize,
    mods: Mods,
    mode: TermMode,
) -> Option<Vec<u8>> {
    let wanted = match action {
        Action::Press | Action::Release => mode.intersects(TermMode::MOUSE_MODE),
        Action::Motion if button == Button::Hover => mode.contains(TermMode::MOUSE_MOTION),
        Action::Motion => mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION),
    };
    if !wanted {
        return None;
    }
    let base = match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
        Button::Hover => 3,
        Button::WheelUp => 64,
        Button::WheelDown => 65,
    };
    let is_wheel = matches!(button, Button::WheelUp | Button::WheelDown);
    if is_wheel && action == Action::Release {
        return None;
    }
    let mut code =
        base + 4 * u32::from(mods.shift) + 8 * u32::from(mods.alt) + 16 * u32::from(mods.ctrl);
    if action == Action::Motion {
        code += 32;
    }
    let (x, y) = (column + 1, line + 1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if action == Action::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    let legacy_code = if action == Action::Release && !is_wheel {
        3 + (code & !3)
    } else {
        code
    };
    let mut bytes = b"\x1b[M".to_vec();
    for value in [legacy_code as usize, x, y] {
        let encoded = 32 + value;
        if mode.contains(TermMode::UTF8_MOUSE) {
            let c = char::from_u32(encoded as u32)?;
            bytes.extend_from_slice(c.to_string().as_bytes());
        } else {
            bytes.push(u8::try_from(encoded).ok()?);
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SGR: TermMode = TermMode::MOUSE_REPORT_CLICK.union(TermMode::SGR_MOUSE);

    #[test]
    fn nothing_is_reported_without_tracking() {
        assert!(
            encode(
                Button::Left,
                Action::Press,
                0,
                0,
                Mods::default(),
                TermMode::empty()
            )
            .is_none()
        );
    }

    #[test]
    fn sgr_reports_press_release_and_modifiers() {
        assert_eq!(
            encode(Button::Left, Action::Press, 4, 2, Mods::default(), SGR).unwrap(),
            b"\x1b[<0;5;3M"
        );
        assert_eq!(
            encode(Button::Left, Action::Release, 4, 2, Mods::default(), SGR).unwrap(),
            b"\x1b[<0;5;3m"
        );
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert_eq!(
            encode(Button::Right, Action::Press, 0, 0, ctrl, SGR).unwrap(),
            b"\x1b[<18;1;1M"
        );
        assert_eq!(
            encode(Button::WheelUp, Action::Press, 0, 0, Mods::default(), SGR).unwrap(),
            b"\x1b[<64;1;1M"
        );
    }

    #[test]
    fn motion_needs_drag_or_any_motion_mode() {
        assert!(encode(Button::Left, Action::Motion, 0, 0, Mods::default(), SGR).is_none());
        let drag = SGR | TermMode::MOUSE_DRAG;
        assert_eq!(
            encode(Button::Left, Action::Motion, 1, 1, Mods::default(), drag).unwrap(),
            b"\x1b[<32;2;2M"
        );
        assert!(encode(Button::Hover, Action::Motion, 1, 1, Mods::default(), drag).is_none());
    }

    #[test]
    fn legacy_encoding_offsets_by_32_and_refuses_out_of_range() {
        let mode = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(
            encode(Button::Left, Action::Press, 0, 0, Mods::default(), mode).unwrap(),
            b"\x1b[M !!"
        );
        assert_eq!(
            encode(Button::Left, Action::Release, 0, 0, Mods::default(), mode).unwrap(),
            b"\x1b[M#!!"
        );
        assert!(encode(Button::Left, Action::Press, 300, 0, Mods::default(), mode).is_none());
        let utf8 = mode | TermMode::UTF8_MOUSE;
        assert!(encode(Button::Left, Action::Press, 300, 0, Mods::default(), utf8).is_some());
    }
}
