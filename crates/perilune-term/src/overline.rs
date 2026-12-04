//! Overline, SGR 53 and 55, which the parser drops. An SGR holding either is fed to the
//! parser as the SGRs around it with Perilune's overline mode between them, so overline
//! lands in order, even inside a synchronized update.

use alacritty_terminal::term::OVERLINE;

/// The parser ignores a sequence with more values than this, sub-parameters included.
const MAX_VALUES: usize = 32;

/// What to feed the parser in place of `CSI <params> m`, or `None` when it holds no 53 or
/// 55 to set apart. Colour values are read as the parser reads them, so a 53 or 55 inside
/// `38;5;53` or `48;2;53;55;53` stays a colour.
pub(crate) fn rewrite(params: &[u8]) -> Option<Vec<u8>> {
    let mut groups = params.split(|byte| *byte == b';');
    if !groups.any(|group| matches!(single(group), Some(53 | 55))) {
        return None;
    }
    if parser_ignores(params) {
        return None;
    }
    let groups: Vec<&[u8]> = params.split(|byte| *byte == b';').collect();
    let mut out = Vec::new();
    let mut segment: Vec<&[u8]> = Vec::new();
    let mut index = 0;
    let mut found = false;
    while let Some(&group) = groups.get(index) {
        index += 1;
        match single(group) {
            Some(value @ (53 | 55)) => {
                flush(&mut out, &mut segment);
                found = true;
                let action = if value == 53 { 'h' } else { 'l' };
                out.extend_from_slice(format!("\x1b[?{OVERLINE}{action}").as_bytes());
            }
            Some(38 | 48 | 58) => {
                let taken = colour_values(&groups[index..]);
                segment.extend_from_slice(&groups[index - 1..index + taken]);
                index += taken;
            }
            _ => segment.push(group),
        }
    }
    flush(&mut out, &mut segment);
    found.then_some(out)
}

/// Whether the parser ignores a control sequence with these parameters, for holding too
/// many values.
pub(crate) fn parser_ignores(params: &[u8]) -> bool {
    let values = params
        .iter()
        .filter(|byte| matches!(byte, b';' | b':'))
        .count()
        + 1;
    values > MAX_VALUES
}

/// A parameter's value when it has no sub-parameters; empty is 0, as the parser reads it.
fn single(group: &[u8]) -> Option<u16> {
    if group.contains(&b':') {
        return None;
    }
    Some(group.iter().fold(0u16, |value, digit| {
        value
            .saturating_mul(10)
            .saturating_add(u16::from(digit - b'0'))
    }))
}

/// How many parameters after `38`, `48` or `58` the parser takes as the colour: `5` and an
/// index, or `2` and up to three values, stopping after one over 255.
fn colour_values(rest: &[&[u8]]) -> usize {
    let mut values = rest.iter().map(|group| first_value(group));
    match values.next() {
        None => 0,
        Some(2) => {
            let mut taken = 1;
            for value in values.take(3) {
                taken += 1;
                if value > 255 {
                    break;
                }
            }
            taken
        }
        Some(5) => 1 + usize::from(values.next().is_some()),
        Some(_) => 1,
    }
}

/// The value before any `:`, as the parser takes it for a colour.
fn first_value(group: &[u8]) -> u16 {
    let value = group.split(|byte| *byte == b':').next().unwrap_or_default();
    single(value).unwrap_or_default()
}

fn flush(out: &mut Vec<u8>, segment: &mut Vec<&[u8]>) {
    if segment.is_empty() {
        return;
    }
    out.extend_from_slice(b"\x1b[");
    out.extend_from_slice(&segment.join(&b';'));
    out.push(b'm');
    segment.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewritten(params: &str) -> Option<String> {
        rewrite(params.as_bytes()).map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn only_an_sgr_with_overline_is_rewritten() {
        assert_eq!(rewritten("1;31"), None);
        assert_eq!(rewritten("38;5;53"), None, "53 is the colour's index");
        assert_eq!(
            rewritten("1;53;31"),
            Some("\x1b[1m\x1b[?53053h\x1b[31m".to_owned())
        );
        assert_eq!(rewritten("55"), Some("\x1b[?53053l".to_owned()));
        assert_eq!(rewritten(";53"), Some("\x1b[m\x1b[?53053h".to_owned()));
    }

    #[test]
    fn a_colour_keeps_its_values_together() {
        assert_eq!(
            rewritten("38;5;53;53"),
            Some("\x1b[38;5;53m\x1b[?53053h".to_owned())
        );
        assert_eq!(
            rewritten("53;48;2;1;2"),
            Some("\x1b[?53053h\x1b[48;2;1;2m".to_owned())
        );
    }

    #[test]
    fn too_many_values_are_left_for_the_parser_to_ignore() {
        let params = format!("53{}", ";1".repeat(MAX_VALUES));
        assert_eq!(rewritten(&params), None);
        let params = format!("53{}", ";1".repeat(MAX_VALUES - 1));
        assert!(rewritten(&params).is_some());
    }
}
