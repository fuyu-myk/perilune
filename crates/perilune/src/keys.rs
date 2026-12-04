//! Key presses encoded for the program in the terminal: legacy xterm sequences,
//! xterm's modifyOtherKeys or the kitty keyboard protocol once a program asks for one.

use iced::keyboard::key::Named;
use iced::keyboard::{Key, Modifiers};
use perilune_term::alacritty_terminal::term::TermMode;

pub struct KeyPress<'a> {
    pub key: &'a Key,
    pub text: Option<&'a str>,
    pub modifiers: Modifiers,
    /// Option acts as Meta rather than composing characters.
    pub alt_is_meta: bool,
    pub repeat: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mods {
    shift: bool,
    alt: bool,
    ctrl: bool,
}

impl Mods {
    fn any(self) -> bool {
        self.shift || self.alt || self.ctrl
    }

    /// The `1 + bits` parameter used by both xterm and kitty.
    fn param(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.ctrl)
    }
}

pub fn encode(press: &KeyPress<'_>, mode: TermMode) -> Option<Vec<u8>> {
    if press.modifiers.logo() {
        return None;
    }
    let mods = Mods {
        shift: press.modifiers.shift(),
        alt: press.modifiers.alt() && press.alt_is_meta,
        ctrl: press.modifiers.control(),
    };
    let kitty = Kitty::from_mode(mode);
    match press.key {
        Key::Named(named) => encode_named(*named, mods, mode, kitty, press.repeat),
        Key::Character(base) => {
            let base = base.chars().next()?;
            let other_keys = OtherKeys::from_mode(mode);
            encode_character(base, press.text, mods, kitty, other_keys, press.repeat)
        }
        Key::Unidentified => press.text.map(|text| text.as_bytes().to_vec()),
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Kitty {
    disambiguate: bool,
    event_types: bool,
    alternates: bool,
    all_as_escapes: bool,
    text: bool,
}

impl Kitty {
    fn from_mode(mode: TermMode) -> Self {
        Self {
            disambiguate: mode.contains(TermMode::DISAMBIGUATE_ESC_CODES),
            event_types: mode.contains(TermMode::REPORT_EVENT_TYPES),
            alternates: mode.contains(TermMode::REPORT_ALTERNATE_KEYS),
            all_as_escapes: mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC),
            text: mode.contains(TermMode::REPORT_ASSOCIATED_TEXT),
        }
    }

    fn active(self) -> bool {
        self.disambiguate || self.all_as_escapes
    }
}

/// xterm's modifyOtherKeys level: which modified keys go as `CSI 27 ; mods ; code ~`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OtherKeys {
    Off,
    /// Level 1: those legacy bytes cannot tell apart, and any with Alt.
    Ambiguous,
    /// Level 2: every key with Ctrl or Alt.
    All,
}

impl OtherKeys {
    fn from_mode(mode: TermMode) -> Self {
        if mode.contains(TermMode::MODIFY_ALL_OTHER_KEYS) {
            Self::All
        } else if mode.contains(TermMode::MODIFY_OTHER_KEYS) {
            Self::Ambiguous
        } else {
            Self::Off
        }
    }

    /// Whether a character key goes by its code, as xterm decides; `control` is whether
    /// Ctrl makes a control byte of it.
    fn character(self, control: bool, mods: Mods) -> bool {
        match self {
            Self::Off => false,
            Self::Ambiguous => mods.alt || (mods.ctrl && (mods.shift || !control)),
            Self::All => mods.alt || mods.ctrl,
        }
    }

    /// The code a named key goes by, if it does.
    fn named_code(self, named: Named, mods: Mods) -> Option<u32> {
        if self == Self::Off || !mods.any() {
            return None;
        }
        let all = self == Self::All;
        let ctrl_only = mods.ctrl && !mods.alt && !mods.shift;
        match named {
            Named::Enter => Some(13),
            Named::Tab => (mods.ctrl || mods.alt).then_some(9),
            Named::Backspace => (all && !ctrl_only).then_some(127),
            Named::Escape => (all || self.character(true, mods)).then_some(27),
            Named::Space => (all || self.character(true, mods)).then_some(32),
            _ => None,
        }
    }
}

fn modified_key(code: u32, mods: Mods) -> Vec<u8> {
    format!("\x1b[27;{};{code}~", mods.param()).into_bytes()
}

fn csi_u(
    code: u32,
    shifted: Option<char>,
    mods: Mods,
    kitty: Kitty,
    repeat: bool,
    text: Option<&str>,
) -> Vec<u8> {
    let mut sequence = format!("\x1b[{code}");
    if let Some(shifted) = shifted.filter(|_| kitty.alternates) {
        sequence.push_str(&format!(":{}", shifted as u32));
    }
    let event = if repeat && kitty.event_types {
        ":2"
    } else {
        ""
    };
    let associated = text.filter(|_| kitty.text && kitty.all_as_escapes);
    if mods.any() || !event.is_empty() || associated.is_some() {
        sequence.push_str(&format!(";{}{event}", mods.param()));
    }
    if let Some(text) = associated {
        let codepoints: Vec<String> = text.chars().map(|c| (c as u32).to_string()).collect();
        sequence.push_str(&format!(";{}", codepoints.join(":")));
    }
    sequence.push('u');
    sequence.into_bytes()
}

fn encode_character(
    base: char,
    text: Option<&str>,
    mods: Mods,
    kitty: Kitty,
    other_keys: OtherKeys,
    repeat: bool,
) -> Option<Vec<u8>> {
    let lower = base.to_lowercase().next().unwrap_or(base);
    let shifted = text
        .and_then(|text| text.chars().next())
        .filter(|c| *c != lower && !c.is_control());
    if kitty.active() {
        let plain = !mods.ctrl && !mods.alt;
        if plain && !kitty.all_as_escapes {
            return text.map(|text| text.as_bytes().to_vec());
        }
        return Some(csi_u(
            lower as u32,
            shifted,
            mods,
            kitty,
            repeat,
            text.filter(|_| plain),
        ));
    }
    if other_keys.character(control_byte(lower).is_some(), mods) {
        let code = if mods.shift {
            shifted.unwrap_or_else(|| lower.to_uppercase().next().unwrap_or(lower))
        } else {
            lower
        };
        return Some(modified_key(code as u32, mods));
    }
    if mods.ctrl {
        let control = control_byte(lower)?;
        return Some(if mods.alt {
            vec![0x1b, control]
        } else {
            vec![control]
        });
    }
    if mods.alt {
        let typed = if mods.shift {
            shifted.unwrap_or(base)
        } else {
            lower
        };
        let mut bytes = vec![0x1b];
        bytes.extend_from_slice(typed.to_string().as_bytes());
        return Some(bytes);
    }
    text.map(|text| text.as_bytes().to_vec())
}

fn control_byte(c: char) -> Option<u8> {
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | '2' | ' ' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

fn encode_named(
    named: Named,
    mods: Mods,
    mode: TermMode,
    kitty: Kitty,
    repeat: bool,
) -> Option<Vec<u8>> {
    let other_code = OtherKeys::from_mode(mode).named_code(named, mods);
    if let Some(code) = other_code.filter(|_| !kitty.active()) {
        return Some(modified_key(code, mods));
    }
    let text_key = |code: u32, legacy: &[u8], legacy_mods: Option<&[u8]>| -> Vec<u8> {
        if kitty.all_as_escapes || (kitty.disambiguate && mods.any()) {
            return csi_u(code, None, mods, kitty, repeat, None);
        }
        let base = legacy_mods.filter(|_| mods.ctrl).unwrap_or(legacy);
        if mods.alt {
            [&[0x1b], base].concat()
        } else {
            base.to_vec()
        }
    };
    let bytes = match named {
        Named::Enter => {
            let legacy: &[u8] = if mode.contains(TermMode::LINE_FEED_NEW_LINE) {
                b"\r\n"
            } else {
                b"\r"
            };
            text_key(13, legacy, None)
        }
        Named::Tab if mods.shift && !kitty.active() => b"\x1b[Z".to_vec(),
        Named::Tab => text_key(9, b"\t", None),
        Named::Backspace => text_key(127, b"\x7f", Some(b"\x08")),
        Named::Escape if kitty.active() => csi_u(27, None, mods, kitty, repeat, None),
        Named::Escape => text_key(27, b"\x1b", None),
        Named::Space => {
            if kitty.active() && (mods.ctrl || mods.alt || kitty.all_as_escapes) {
                csi_u(32, None, mods, kitty, repeat, None)
            } else if mods.ctrl {
                if mods.alt { vec![0x1b, 0] } else { vec![0] }
            } else if mods.alt {
                b"\x1b ".to_vec()
            } else {
                b" ".to_vec()
            }
        }
        Named::ArrowUp => cursor_key(b'A', mods, mode),
        Named::ArrowDown => cursor_key(b'B', mods, mode),
        Named::ArrowRight => cursor_key(b'C', mods, mode),
        Named::ArrowLeft => cursor_key(b'D', mods, mode),
        Named::Home => cursor_key(b'H', mods, mode),
        Named::End => cursor_key(b'F', mods, mode),
        Named::Insert => tilde_key(2, mods),
        Named::Delete => tilde_key(3, mods),
        Named::PageUp => tilde_key(5, mods),
        Named::PageDown => tilde_key(6, mods),
        Named::F1 => function_key(b'P', mods),
        Named::F2 => function_key(b'Q', mods),
        Named::F3 => function_key(b'R', mods),
        Named::F4 => function_key(b'S', mods),
        Named::F5 => tilde_key(15, mods),
        Named::F6 => tilde_key(17, mods),
        Named::F7 => tilde_key(18, mods),
        Named::F8 => tilde_key(19, mods),
        Named::F9 => tilde_key(20, mods),
        Named::F10 => tilde_key(21, mods),
        Named::F11 => tilde_key(23, mods),
        Named::F12 => tilde_key(24, mods),
        _ => return None,
    };
    Some(bytes)
}

fn cursor_key(letter: u8, mods: Mods, mode: TermMode) -> Vec<u8> {
    if mods.any() {
        format!("\x1b[1;{}{}", mods.param(), letter as char).into_bytes()
    } else if mode.contains(TermMode::APP_CURSOR) {
        vec![0x1b, b'O', letter]
    } else {
        vec![0x1b, b'[', letter]
    }
}

fn tilde_key(number: u8, mods: Mods) -> Vec<u8> {
    if mods.any() {
        format!("\x1b[{number};{}~", mods.param()).into_bytes()
    } else {
        format!("\x1b[{number}~").into_bytes()
    }
}

fn function_key(letter: u8, mods: Mods) -> Vec<u8> {
    if mods.any() {
        format!("\x1b[1;{}{}", mods.param(), letter as char).into_bytes()
    } else {
        vec![0x1b, b'O', letter]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(
        key: Key,
        text: Option<&str>,
        modifiers: Modifiers,
        mode: TermMode,
    ) -> Option<Vec<u8>> {
        encode(
            &KeyPress {
                key: &key,
                text,
                modifiers,
                alt_is_meta: true,
                repeat: false,
            },
            mode,
        )
    }

    fn character(c: &str) -> Key {
        Key::Character(c.into())
    }

    const LEGACY: TermMode = TermMode::empty();

    #[test]
    fn plain_text_and_control_characters() {
        assert_eq!(
            press(character("a"), Some("a"), Modifiers::empty(), LEGACY).unwrap(),
            b"a"
        );
        assert_eq!(
            press(character("c"), Some("\u{3}"), Modifiers::CTRL, LEGACY).unwrap(),
            b"\x03"
        );
        assert_eq!(
            press(character("["), None, Modifiers::CTRL, LEGACY).unwrap(),
            b"\x1b"
        );
        assert_eq!(
            press(character("\\"), None, Modifiers::CTRL, LEGACY).unwrap(),
            b"\x1c"
        );
    }

    #[test]
    fn option_as_meta_prefixes_escape() {
        assert_eq!(
            press(character("b"), Some("∫"), Modifiers::ALT, LEGACY).unwrap(),
            b"\x1bb"
        );
        let composed = encode(
            &KeyPress {
                key: &character("c"),
                text: Some("ç"),
                modifiers: Modifiers::ALT,
                alt_is_meta: false,
                repeat: false,
            },
            LEGACY,
        );
        assert_eq!(composed.unwrap(), "ç".as_bytes());
    }

    #[test]
    fn command_chords_never_reach_the_program() {
        assert!(press(character("t"), Some("t"), Modifiers::LOGO, LEGACY).is_none());
    }

    #[test]
    fn cursor_keys_follow_application_mode_and_modifiers() {
        let up = Key::Named(Named::ArrowUp);
        assert_eq!(
            press(up.clone(), None, Modifiers::empty(), LEGACY).unwrap(),
            b"\x1b[A"
        );
        assert_eq!(
            press(up.clone(), None, Modifiers::empty(), TermMode::APP_CURSOR).unwrap(),
            b"\x1bOA"
        );
        assert_eq!(
            press(up, None, Modifiers::CTRL, TermMode::APP_CURSOR).unwrap(),
            b"\x1b[1;5A"
        );
        assert_eq!(
            press(Key::Named(Named::Delete), None, Modifiers::SHIFT, LEGACY).unwrap(),
            b"\x1b[3;2~"
        );
        assert_eq!(
            press(Key::Named(Named::F1), None, Modifiers::empty(), LEGACY).unwrap(),
            b"\x1bOP"
        );
        assert_eq!(
            press(Key::Named(Named::F5), None, Modifiers::empty(), LEGACY).unwrap(),
            b"\x1b[15~"
        );
    }

    #[test]
    fn editing_keys_in_legacy_mode() {
        assert_eq!(
            press(Key::Named(Named::Enter), None, Modifiers::empty(), LEGACY).unwrap(),
            b"\r"
        );
        assert_eq!(
            press(
                Key::Named(Named::Backspace),
                None,
                Modifiers::empty(),
                LEGACY
            )
            .unwrap(),
            b"\x7f"
        );
        assert_eq!(
            press(Key::Named(Named::Backspace), None, Modifiers::CTRL, LEGACY).unwrap(),
            b"\x08"
        );
        assert_eq!(
            press(Key::Named(Named::Backspace), None, Modifiers::ALT, LEGACY).unwrap(),
            b"\x1b\x7f"
        );
        assert_eq!(
            press(Key::Named(Named::Tab), None, Modifiers::SHIFT, LEGACY).unwrap(),
            b"\x1b[Z"
        );
        assert_eq!(
            press(Key::Named(Named::Space), None, Modifiers::CTRL, LEGACY).unwrap(),
            b"\0"
        );
    }

    #[test]
    fn kitty_disambiguates_modified_keys_and_escape() {
        let mode = TermMode::DISAMBIGUATE_ESC_CODES;
        assert_eq!(
            press(character("a"), Some("a"), Modifiers::empty(), mode).unwrap(),
            b"a"
        );
        assert_eq!(
            press(character("c"), Some("\u{3}"), Modifiers::CTRL, mode).unwrap(),
            b"\x1b[99;5u"
        );
        assert_eq!(
            press(character("x"), Some("≈"), Modifiers::ALT, mode).unwrap(),
            b"\x1b[120;3u"
        );
        assert_eq!(
            press(Key::Named(Named::Escape), None, Modifiers::empty(), mode).unwrap(),
            b"\x1b[27u"
        );
        assert_eq!(
            press(Key::Named(Named::Enter), None, Modifiers::empty(), mode).unwrap(),
            b"\r"
        );
        assert_eq!(
            press(Key::Named(Named::Enter), None, Modifiers::SHIFT, mode).unwrap(),
            b"\x1b[13;2u"
        );
        assert_eq!(
            press(Key::Named(Named::ArrowLeft), None, Modifiers::CTRL, mode).unwrap(),
            b"\x1b[1;5D"
        );
    }

    #[test]
    fn kitty_reports_shifted_alternates_and_all_keys_when_asked() {
        let alternates = TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALTERNATE_KEYS;
        let shift_ctrl = Modifiers::SHIFT | Modifiers::CTRL;
        assert_eq!(
            press(character("a"), Some("A"), shift_ctrl, alternates).unwrap(),
            b"\x1b[97:65;6u"
        );
        let all = TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALL_KEYS_AS_ESC;
        assert_eq!(
            press(character("a"), Some("a"), Modifiers::empty(), all).unwrap(),
            b"\x1b[97u"
        );
        assert_eq!(
            press(Key::Named(Named::Enter), None, Modifiers::empty(), all).unwrap(),
            b"\x1b[13u"
        );
        let with_text = all | TermMode::REPORT_ASSOCIATED_TEXT;
        assert_eq!(
            press(character("a"), Some("a"), Modifiers::empty(), with_text).unwrap(),
            b"\x1b[97;1;97u"
        );
    }

    const SOME_KEYS: TermMode = TermMode::MODIFY_OTHER_KEYS;
    const ALL_KEYS: TermMode = TermMode::MODIFY_ALL_OTHER_KEYS;

    fn named(key: Named, modifiers: Modifiers, mode: TermMode) -> Vec<u8> {
        press(Key::Named(key), None, modifiers, mode).unwrap()
    }

    #[test]
    fn modify_other_keys_level_2_sends_each_key_with_ctrl_or_alt_by_its_code() {
        let shift_ctrl = Modifiers::SHIFT | Modifiers::CTRL;
        let ctrl_a = press(character("a"), Some("\x01"), Modifiers::CTRL, ALL_KEYS);
        assert_eq!(ctrl_a.unwrap(), b"\x1b[27;5;97~");
        let shifted = press(character("a"), Some("A"), shift_ctrl, ALL_KEYS);
        assert_eq!(shifted.unwrap(), b"\x1b[27;6;65~");
        let no_text = press(character("a"), None, shift_ctrl, ALL_KEYS);
        assert_eq!(no_text.unwrap(), b"\x1b[27;6;65~", "Shift still shifts");
        let alt_a = press(character("a"), Some("a"), Modifiers::ALT, ALL_KEYS);
        assert_eq!(alt_a.unwrap(), b"\x1b[27;3;97~");
        let ctrl_1 = press(character("1"), Some("1"), Modifiers::CTRL, ALL_KEYS);
        assert_eq!(ctrl_1.unwrap(), b"\x1b[27;5;49~");
        let typed = press(character("a"), Some("A"), Modifiers::SHIFT, ALL_KEYS);
        assert_eq!(typed.unwrap(), b"A", "Shift alone types");
        assert_eq!(
            named(Named::Space, Modifiers::SHIFT, ALL_KEYS),
            b"\x1b[27;2;32~"
        );
        assert_eq!(named(Named::Space, Modifiers::empty(), ALL_KEYS), b" ");
        assert_eq!(
            named(Named::Enter, Modifiers::SHIFT, ALL_KEYS),
            b"\x1b[27;2;13~"
        );
        assert_eq!(
            named(Named::Tab, Modifiers::CTRL, ALL_KEYS),
            b"\x1b[27;5;9~"
        );
        assert_eq!(named(Named::Tab, shift_ctrl, ALL_KEYS), b"\x1b[27;6;9~");
        assert_eq!(named(Named::Tab, Modifiers::SHIFT, ALL_KEYS), b"\x1b[Z");
        assert_eq!(
            named(Named::Escape, Modifiers::ALT, ALL_KEYS),
            b"\x1b[27;3;27~"
        );
        assert_eq!(
            named(Named::Backspace, Modifiers::ALT, ALL_KEYS),
            b"\x1b[27;3;127~"
        );
        assert_eq!(
            named(Named::Backspace, Modifiers::CTRL, ALL_KEYS),
            b"\x08",
            "as xterm leaves it"
        );
        assert_eq!(
            named(Named::ArrowUp, Modifiers::CTRL, ALL_KEYS),
            b"\x1b[1;5A",
            "keys with sequences of their own keep them"
        );
    }

    #[test]
    fn modify_other_keys_level_1_sends_by_code_what_legacy_bytes_cannot_tell_apart() {
        let shift_ctrl = Modifiers::SHIFT | Modifiers::CTRL;
        let ctrl_a = press(character("a"), Some("\x01"), Modifiers::CTRL, SOME_KEYS);
        assert_eq!(ctrl_a.unwrap(), b"\x01");
        let shifted = press(character("a"), Some("A"), shift_ctrl, SOME_KEYS);
        assert_eq!(shifted.unwrap(), b"\x1b[27;6;65~");
        let ctrl_1 = press(character("1"), Some("1"), Modifiers::CTRL, SOME_KEYS);
        assert_eq!(ctrl_1.unwrap(), b"\x1b[27;5;49~");
        let alt_a = press(character("a"), Some("a"), Modifiers::ALT, SOME_KEYS);
        assert_eq!(alt_a.unwrap(), b"\x1b[27;3;97~");
        assert_eq!(
            named(Named::Enter, Modifiers::CTRL, SOME_KEYS),
            b"\x1b[27;5;13~"
        );
        assert_eq!(named(Named::Tab, Modifiers::SHIFT, SOME_KEYS), b"\x1b[Z");
        assert_eq!(
            named(Named::Backspace, Modifiers::ALT, SOME_KEYS),
            b"\x1b\x7f"
        );
        assert_eq!(named(Named::Space, Modifiers::CTRL, SOME_KEYS), b"\x00");
        assert_eq!(named(Named::Escape, Modifiers::CTRL, SOME_KEYS), b"\x1b");
    }

    #[test]
    fn kitty_keys_win_over_modify_other_keys() {
        let both = TermMode::DISAMBIGUATE_ESC_CODES | ALL_KEYS;
        let ctrl_a = press(character("a"), Some("\x01"), Modifiers::CTRL, both);
        assert_eq!(ctrl_a.unwrap(), b"\x1b[97;5u");
        assert_eq!(named(Named::Enter, Modifiers::SHIFT, both), b"\x1b[13;2u");
    }
}
