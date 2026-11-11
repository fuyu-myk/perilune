//! What is spoken, made fit to speak. Text from programs passes through here first.

use accesskit::{Live, Node, Role};
use perilune_safety::text::strip;

/// The most characters spoken at once.
const MOST_CHARACTERS: usize = 400;
/// The most characters of a command's name.
const NAME_CHARACTERS: usize = 32;
/// A run of punctuation or symbols this long or more is said as its first.
const REPEATED: usize = 4;

/// Text from a program made fit to speak: escapes and invisible characters removed, runs
/// of box drawing, block and braille characters dropped, whitespace collapsed, a run of
/// four or more punctuation marks, symbols, arrows or emoji said as its first, and the
/// whole cut to 400 characters.
pub fn sanitise(text: &str) -> String {
    let chars: Vec<char> = strip(text)
        .chars()
        .map(|c| {
            if c.is_whitespace() || is_drawing(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut spoken = String::new();
    let mut count = 0;
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        // ASCII punctuation runs only of one mark, as `../../src` must keep its dots;
        // symbols, arrows and emoji run of any mix.
        let alike = |next: &char| match c {
            ' ' => *next == ' ',
            c if c.is_ascii() && is_punctuation(c) => *next == c,
            c if is_punctuation(c) => !next.is_ascii() && is_punctuation(*next),
            _ => false,
        };
        let end = index
            + chars[index..]
                .iter()
                .take_while(|next| alike(next))
                .count()
                .max(1);
        let run = &chars[index..end];
        index = end;
        let said = if c == ' ' || run.len() >= REPEATED {
            &run[..1]
        } else {
            run
        };
        if c == ' ' && spoken.is_empty() {
            continue;
        }
        for ch in said {
            if count == MOST_CHARACTERS {
                return spoken.trim_end().to_owned();
            }
            spoken.push(*ch);
            count += 1;
        }
    }
    spoken.trim_end().to_owned()
}

/// Box drawing, block elements and braille patterns, which draw rather than say.
fn is_drawing(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}' | '\u{2800}'..='\u{28ff}')
}

fn is_punctuation(c: char) -> bool {
    !c.is_alphanumeric() && !c.is_whitespace()
}

/// The name a command is known by: its first word that sets no variable, without its
/// directory, fit to speak and at most 32 characters.
pub fn command_name(command: &str) -> Option<String> {
    let command = strip(command);
    let word = command
        .split_whitespace()
        .find(|word| !word.contains('='))?;
    let base = word.rsplit_once('/').map_or(word, |(_, base)| base);
    let name: String = sanitise(base).chars().take(NAME_CHARACTERS).collect();
    (!name.is_empty()).then_some(name)
}

/// What is said when a command ends: "make finished", or "make failed, exit 2".
pub fn finished(command: Option<&str>, exit: Option<i32>) -> String {
    let name = command
        .and_then(command_name)
        .unwrap_or_else(|| "Command".to_owned());
    match exit {
        Some(code) if code != 0 => format!("{name} failed, exit {code}"),
        _ => format!("{name} finished"),
    }
}

/// A node a screen reader speaks as it is added: politely after what it is saying, or
/// assertively, which on macOS is spoken at high priority and not cut short. Each needs
/// an id of its own, so the same words added again are spoken again.
pub fn announcement(text: &str, live: Live) -> Node {
    let mut node = Node::new(Role::Label);
    node.set_value(text);
    node.set_live(live);
    node
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_characters_and_escapes_are_never_spoken() {
        assert_eq!(
            sanitise("\x1b[31mred\x1b[0m a\u{200b}b\u{202e}c\x07"),
            "red abc"
        );
    }

    #[test]
    fn drawing_characters_go_and_whitespace_and_long_punctuation_collapse() {
        assert_eq!(sanitise("│ cell ├──┤ ▓▓▓ ⣿⣿ done"), "cell done");
        assert_eq!(sanitise("  a \t\n  b  "), "a b");
        assert_eq!(sanitise("=====  passed !!! ????"), "= passed !!! ?");
        assert_eq!(sanitise("1000 items..."), "1000 items...");
        assert_eq!(sanitise("done ✅🎉🚀✨🔥 ok"), "done ✅ ok");
        assert_eq!(sanitise("a → ←→↑↓ b"), "a → ← b");
        assert_eq!(sanitise("cd ../../src \"...\")"), "cd ../../src \"...\")");
    }

    #[test]
    fn speech_is_cut_at_four_hundred_characters_on_a_character() {
        let long = "é".repeat(500);
        let spoken = sanitise(&long);
        assert_eq!(spoken.chars().count(), 400);
        assert!(spoken.chars().all(|c| c == 'é'));
    }

    #[test]
    fn a_command_is_named_by_its_first_word_that_sets_nothing() {
        assert_eq!(command_name("make -j8").as_deref(), Some("make"));
        assert_eq!(
            command_name("RUST_LOG=debug CI=1 /usr/bin/cargo test").as_deref(),
            Some("cargo")
        );
        assert_eq!(
            command_name("./scripts/release.sh").as_deref(),
            Some("release.sh")
        );
        assert_eq!(
            command_name(&format!("{} -v", "x".repeat(50))).map(|name| name.len()),
            Some(32)
        );
        assert_eq!(command_name("\x1b]0;evil\x07ls").as_deref(), Some("ls"));
        assert_eq!(command_name("   "), None);
        assert_eq!(command_name("A=1 B=2"), None);
        assert_eq!(command_name("dir/"), None);
    }

    #[test]
    fn a_finish_says_whether_it_failed_and_how() {
        assert_eq!(finished(Some("make"), Some(0)), "make finished");
        assert_eq!(finished(Some("make all"), Some(2)), "make failed, exit 2");
        assert_eq!(finished(Some("sleep 9"), None), "sleep finished");
        assert_eq!(finished(None, Some(1)), "Command failed, exit 1");
    }

    #[test]
    fn an_announcement_is_a_live_label_holding_its_words() {
        let node = announcement("make finished", Live::Assertive);
        assert_eq!(node.role(), Role::Label);
        assert_eq!(node.value(), Some("make finished"));
        assert_eq!(node.live(), Some(Live::Assertive));
        let line = announcement("output", Live::Polite);
        assert_eq!(line.live(), Some(Live::Polite));
    }
}
