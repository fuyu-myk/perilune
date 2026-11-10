//! Keys in copy mode, mapped to commands without a window. Every key maps to one, so
//! none reaches the pane's program.

use iced::keyboard::key::Named;
use iced::keyboard::{Key, Modifiers};
use perilune_term::alacritty_terminal::index::Direction;
use perilune_term::alacritty_terminal::selection::SelectionType;
use perilune_term::alacritty_terminal::vi_mode::ViMotion;

/// Half a screen or a whole one, up or down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    HalfUp,
    HalfDown,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Motion(ViMotion),
    Page(Page),
    /// The top of the scrollback.
    Top,
    /// The bottom of the screen.
    Bottom,
    /// A lone `g`, waiting for the second of `gg`.
    G,
    /// Starts a selection of this kind, turns the current one into it, or clears it
    /// when it already is.
    Select(SelectionType),
    ClearSelection,
    /// Opens the search input, to look forwards (right) or backwards (left).
    Search(Direction),
    /// Repeats the last search, the other way round when reversed.
    SearchAgain {
        reverse: bool,
    },
    Copy,
    Leave,
    /// A key copy mode has no use for, which goes nowhere.
    Nothing,
}

/// The command for a key pressed in copy mode. `key` has Shift applied (`G`, `$`) but
/// not Ctrl; `after_g` says the key before was a lone `g`, and `selecting` that a
/// selection is showing.
pub fn command(key: &Key, modifiers: Modifiers, after_g: bool, selecting: bool) -> Command {
    if modifiers.logo() || modifiers.alt() {
        return Command::Nothing;
    }
    match key {
        Key::Named(named) => named_command(*named, selecting),
        Key::Character(text) if modifiers.control() => control_command(text),
        Key::Character(text) => character_command(text, after_g),
        Key::Unidentified => Command::Nothing,
    }
}

fn named_command(named: Named, selecting: bool) -> Command {
    match named {
        Named::ArrowLeft => Command::Motion(ViMotion::Left),
        Named::ArrowDown => Command::Motion(ViMotion::Down),
        Named::ArrowUp => Command::Motion(ViMotion::Up),
        Named::ArrowRight => Command::Motion(ViMotion::Right),
        Named::Escape if selecting => Command::ClearSelection,
        Named::Escape => Command::Leave,
        _ => Command::Nothing,
    }
}

fn control_command(text: &str) -> Command {
    match text {
        "u" => Command::Page(Page::HalfUp),
        "d" => Command::Page(Page::HalfDown),
        "b" => Command::Page(Page::Up),
        "f" => Command::Page(Page::Down),
        "v" => Command::Select(SelectionType::Block),
        _ => Command::Nothing,
    }
}

fn character_command(text: &str, after_g: bool) -> Command {
    let motion = match text {
        "h" => ViMotion::Left,
        "j" => ViMotion::Down,
        "k" => ViMotion::Up,
        "l" => ViMotion::Right,
        "w" => ViMotion::SemanticRight,
        "b" => ViMotion::SemanticLeft,
        "e" => ViMotion::SemanticRightEnd,
        "W" => ViMotion::WordRight,
        "B" => ViMotion::WordLeft,
        "E" => ViMotion::WordRightEnd,
        "0" => ViMotion::First,
        "$" => ViMotion::Last,
        "^" => ViMotion::FirstOccupied,
        "H" => ViMotion::High,
        "M" => ViMotion::Middle,
        "L" => ViMotion::Low,
        "%" => ViMotion::Bracket,
        "{" => ViMotion::ParagraphUp,
        "}" => ViMotion::ParagraphDown,
        "g" if after_g => return Command::Top,
        "g" => return Command::G,
        "G" => return Command::Bottom,
        "v" => return Command::Select(SelectionType::Simple),
        "V" => return Command::Select(SelectionType::Lines),
        "/" => return Command::Search(Direction::Right),
        "?" => return Command::Search(Direction::Left),
        "n" => return Command::SearchAgain { reverse: false },
        "N" => return Command::SearchAgain { reverse: true },
        "y" => return Command::Copy,
        "q" => return Command::Leave,
        _ => return Command::Nothing,
    };
    Command::Motion(motion)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str) -> Key {
        Key::Character(text.into())
    }

    fn plain(pressed: Key) -> Command {
        command(&pressed, Modifiers::empty(), false, false)
    }

    fn ctrl(text: &str) -> Command {
        command(&key(text), Modifiers::CTRL, false, false)
    }

    #[test]
    fn vi_keys_and_arrows_move() {
        use ViMotion::*;
        let keys = [
            ("h", Left),
            ("j", Down),
            ("k", Up),
            ("l", Right),
            ("w", SemanticRight),
            ("b", SemanticLeft),
            ("e", SemanticRightEnd),
            ("W", WordRight),
            ("B", WordLeft),
            ("E", WordRightEnd),
            ("0", First),
            ("$", Last),
            ("^", FirstOccupied),
            ("H", High),
            ("M", Middle),
            ("L", Low),
            ("%", Bracket),
            ("{", ParagraphUp),
            ("}", ParagraphDown),
        ];
        for (pressed, motion) in keys {
            assert_eq!(plain(key(pressed)), Command::Motion(motion), "{pressed}");
        }
        let arrows = [
            (Named::ArrowLeft, Left),
            (Named::ArrowDown, Down),
            (Named::ArrowUp, Up),
            (Named::ArrowRight, Right),
        ];
        for (arrow, motion) in arrows {
            assert_eq!(plain(Key::Named(arrow)), Command::Motion(motion));
        }
    }

    #[test]
    fn gg_is_the_top_and_a_lone_g_waits_for_it() {
        assert_eq!(plain(key("g")), Command::G);
        let after_g = |pressed| command(&key(pressed), Modifiers::empty(), true, false);
        assert_eq!(after_g("g"), Command::Top);
        assert_eq!(
            after_g("j"),
            Command::Motion(ViMotion::Down),
            "another key after g is itself"
        );
        assert_eq!(plain(key("G")), Command::Bottom);
    }

    #[test]
    fn control_keys_page_through_the_scrollback() {
        assert_eq!(ctrl("u"), Command::Page(Page::HalfUp));
        assert_eq!(ctrl("d"), Command::Page(Page::HalfDown));
        assert_eq!(ctrl("b"), Command::Page(Page::Up));
        assert_eq!(ctrl("f"), Command::Page(Page::Down));
        assert_eq!(plain(key("u")), Command::Nothing);
        assert_eq!(plain(key("d")), Command::Nothing);
        assert_eq!(plain(key("f")), Command::Nothing);
    }

    #[test]
    fn v_selects_characters_lines_or_a_block_and_y_copies() {
        assert_eq!(plain(key("v")), Command::Select(SelectionType::Simple));
        assert_eq!(plain(key("V")), Command::Select(SelectionType::Lines));
        assert_eq!(ctrl("v"), Command::Select(SelectionType::Block));
        assert_eq!(plain(key("y")), Command::Copy);
    }

    #[test]
    fn slash_and_question_mark_search_and_n_repeats() {
        assert_eq!(plain(key("/")), Command::Search(Direction::Right));
        assert_eq!(plain(key("?")), Command::Search(Direction::Left));
        assert_eq!(plain(key("n")), Command::SearchAgain { reverse: false });
        assert_eq!(plain(key("N")), Command::SearchAgain { reverse: true });
    }

    #[test]
    fn escape_clears_a_selection_before_leaving_and_q_just_leaves() {
        let escape = Key::Named(Named::Escape);
        assert_eq!(
            command(&escape, Modifiers::empty(), false, true),
            Command::ClearSelection
        );
        assert_eq!(plain(escape), Command::Leave);
        assert_eq!(
            command(&key("q"), Modifiers::empty(), false, true),
            Command::Leave
        );
    }

    #[test]
    fn typing_goes_nowhere() {
        let typed = [
            key("a"),
            key("i"),
            key(":"),
            Key::Named(Named::Enter),
            Key::Named(Named::Tab),
            Key::Named(Named::Backspace),
            Key::Named(Named::Space),
            Key::Unidentified,
        ];
        for pressed in typed {
            assert_eq!(plain(pressed.clone()), Command::Nothing, "{pressed:?}");
        }
        assert_eq!(ctrl("c"), Command::Nothing);
        assert_eq!(
            command(&key("j"), Modifiers::ALT, false, false),
            Command::Nothing,
            "Option composes other characters"
        );
        assert_eq!(
            command(&key("j"), Modifiers::LOGO, false, false),
            Command::Nothing
        );
    }
}
