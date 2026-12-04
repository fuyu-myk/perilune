#[test]
fn scroll_regions_and_resets_are_picked_out_even_when_split() {
    let mut extractor = Extractor::default();
    let (_, pieces) = extractor.split(b"a\x1b[2;");
    assert_eq!(pieces, vec![Piece::Text(0..1)]);
    let (data, pieces) = extractor.split(b"9rb\x1bc\x1b[r");
    assert_eq!(
        pieces,
        vec![
            Piece::Text(0..6),
            Piece::ScrollRegion {
                top: 2,
                bottom: Some(9)
            },
            Piece::Text(6..9),
            Piece::Reset,
            Piece::Text(9..12),
            Piece::ScrollRegion {
                top: 1,
                bottom: None
            },
        ]
    );
    assert_eq!(&data[..], b"\x1b[2;9rb\x1bc\x1b[r");
}

#[test]
fn other_sequences_ending_in_r_are_left_alone() {
    let mut extractor = Extractor::default();
    let input = b"\x1b[?1;2r\x1b[1;31mred\x1b[2 r";
    let (data, pieces) = extractor.split(input);
    assert_eq!(pieces, vec![Piece::Text(0..input.len())]);
    assert_eq!(&data[..], input);
}

use super::*;

/// Feeds the chunks in order and reassembles what each piece stands for.
fn run(chunks: &[&[u8]]) -> Vec<String> {
    let mut extractor = Extractor::default();
    let mut out = Vec::new();
    for chunk in chunks {
        let (data, pieces) = extractor.split(chunk);
        for piece in pieces {
            out.push(match piece {
                Piece::Text(range) => format!("text:{}", String::from_utf8_lossy(&data[range])),
                Piece::Kitty(body) => format!("kitty:{}", String::from_utf8_lossy(&body)),
                Piece::Iterm(body) => format!("iterm:{}", String::from_utf8_lossy(&body)),
                Piece::Sixel(body) => format!("sixel:{}", String::from_utf8_lossy(&body)),
                Piece::CellSizeQuery => "cell-size?".to_owned(),
                Piece::DeviceAttributes => "attributes?".to_owned(),
                Piece::VersionQuery => "version?".to_owned(),
                Piece::ExtendedCursorQuery => "cursor-page?".to_owned(),
                Piece::ColorSchemeQuery => "scheme?".to_owned(),
                Piece::StatusRequest(body) => {
                    format!("status:{}", String::from_utf8_lossy(&body))
                }
                Piece::GraphicsAttributes { item, action } => {
                    format!("graphics:{item}:{action}")
                }
                Piece::ScrollRegion { top, bottom } => format!("region:{top}:{bottom:?}"),
                Piece::Reset => "reset".to_owned(),
                Piece::Rewritten(bytes) => {
                    format!("rewritten:{}", String::from_utf8_lossy(&bytes))
                }
            });
        }
    }
    out
}

#[test]
fn an_sgr_with_overline_is_rewritten_and_others_are_left_alone() {
    assert_eq!(
        run(&[b"a\x1b[1;31mb\x1b[1;5", b"3mc"]),
        [
            "text:a\x1b[1;31mb",
            "rewritten:\x1b[1m\x1b[?53053h",
            "text:c"
        ]
    );
}

#[test]
fn a_saved_cursor_or_margins_go_to_the_terminal_to_tell_apart() {
    assert_eq!(
        run(&[b"a\x1b[s", b"b\x1b[3;", b"6sc\x1b[?s"]),
        [
            "text:a",
            "rewritten:\x1b[?53069h\x1b[r",
            "text:b",
            "rewritten:\x1b[?53069h\x1b[3;6r",
            "text:c\x1b[?s",
        ]
    );
}

#[test]
fn what_the_screen_follows_is_read_past_the_introducer_window() {
    let zeros = "0".repeat(MAX_INTRODUCER);
    let region = format!("\x1b[{zeros}2;4r");
    let margins = format!("\x1b[{zeros}3;6s");
    let mode = format!("\x1b[?{zeros}53069h");
    let moved = format!("\x1b[{zeros}2;4H");
    assert_eq!(
        run(&[
            region.as_bytes(),
            margins.as_bytes(),
            mode.as_bytes(),
            moved.as_bytes()
        ]),
        [
            format!("text:{region}"),
            "region:2:Some(4)".to_owned(),
            format!("rewritten:\x1b[?53069h\x1b[{zeros}3;6r"),
            "rewritten:".to_owned(),
            format!("text:{moved}"),
        ]
    );
    let values = ["2"; 33].join(";");
    for end in ['r', 's'] {
        let long = format!("\x1b[{values}{end}");
        assert!(long.len() <= MAX_CONTROL_SEQUENCE);
        assert_eq!(
            run(&[long.as_bytes()]),
            [format!("text:{long}")],
            "the parser ignores 33 values, so they go to it as they are"
        );
    }
}

#[test]
fn a_program_cannot_set_perilunes_own_modes() {
    assert_eq!(
        run(&[b"a\x1b[?53069h\x1b[2;4rb\x1b[?1;53053:1;25lc\x1b[?1049h"]),
        [
            "text:a",
            "rewritten:",
            "text:\x1b[2;4r",
            "region:2:Some(4)",
            "text:b",
            "rewritten:\x1b[?1;25l",
            "text:c\x1b[?1049h",
        ]
    );
}

#[test]
fn image_sequences_are_lifted_out_of_the_text() {
    assert_eq!(
        run(&[b"a\x1b_Ga=T,f=100;QUJD\x1b\\b\x1b]1337;File=inline=1:QUJD\x07c"]),
        [
            "text:a",
            "kitty:a=T,f=100;QUJD",
            "text:b",
            "iterm:inline=1:QUJD",
            "text:c"
        ]
    );
}

#[test]
fn cell_size_queries_are_lifted_out_even_when_split() {
    assert_eq!(
        run(&[b"a\x1b[1", b"6tb"]),
        ["text:a", "cell-size?", "text:b"]
    );
    assert_eq!(run(&[b"\x1b[14t"]), ["text:\x1b[14t"]);
}

#[test]
fn an_escape_ending_a_sequence_at_a_read_boundary_starts_the_next_one() {
    assert_eq!(
        run(&[b"\x1b_Gi=1;AA\x1b", b"[31mred"]),
        ["kitty:i=1;AA", "text:\x1b[31mred"]
    );
    assert_eq!(
        run(&[b"\x1b_Gi=1;AA\x1b", b"\\z"]),
        ["kitty:i=1;AA", "text:z"]
    );
}

#[test]
fn a_half_received_sequence_can_be_handed_to_another_parser() {
    let mut first = Extractor::default();
    first.split(b"text\x1b_Ga=T;QUJ");
    let mut second = Extractor::default();
    second.split(&first.pending());
    let (_, pieces) = second.split(b"D\x1b\\");
    assert_eq!(pieces, [Piece::Kitty(b"a=T;QUJD".to_vec())]);
}

#[test]
fn sixel_images_are_lifted_out_with_their_parameters() {
    assert_eq!(
        run(&[b"a\x1bP0;1;0q\"1;1;2;6#0~~\x1b\\b\x1bPq-\x1b\\"]),
        ["text:a", "sixel:0;1;0q\"1;1;2;6#0~~", "text:b", "sixel:q-"]
    );
}

#[test]
fn other_device_control_strings_stay_in_the_text() {
    let text = b"\x1bP+q544e\x1b\\\x1bP=1s\x1b\\\x1bP1;2|x\x1b\\\x1bP$x\x1b\\";
    assert_eq!(
        run(&[text]),
        [format!("text:{}", String::from_utf8_lossy(text))]
    );
}

/// Joins neighbouring text, which splitting a read can divide.
fn joined(pieces: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for piece in pieces {
        match (out.last_mut(), piece.strip_prefix("text:")) {
            (Some(last), Some(text)) if last.starts_with("text:") => last.push_str(text),
            _ => out.push(piece),
        }
    }
    out
}

#[test]
fn sequences_split_at_any_byte_come_out_the_same() {
    let input: &[u8] =
        b"a\x1b[31mb\x1bP0;1;0q#1;2;100;0;0!3~-@\x1b\\c\x1b_Gi=1;AA\x1b\\d\x1b[c\x1b[?2;1;0Se";
    let whole = joined(run(&[input]));
    assert_eq!(whole.len(), 8, "{whole:?}");
    for at in 0..=input.len() {
        let (first, second) = input.split_at(at);
        assert_eq!(joined(run(&[first, second])), whole, "split at {at}");
    }
    let bytes: Vec<&[u8]> = input.chunks(1).collect();
    assert_eq!(joined(run(&bytes)), whole, "a byte at a time");
}

#[test]
fn device_attribute_queries_are_lifted_out() {
    assert_eq!(
        run(&[b"a\x1b[cb\x1b[0c\x1bZ"]),
        [
            "text:a",
            "attributes?",
            "text:b",
            "attributes?",
            "attributes?"
        ]
    );
    let others = b"\x1b[>c\x1b[1c\x1b[?c\x1b[>0c";
    assert_eq!(
        run(&[others]),
        [format!("text:{}", String::from_utf8_lossy(others))]
    );
}

#[test]
fn version_queries_are_lifted_out() {
    assert_eq!(
        run(&[b"a\x1b[>qb\x1b[>0q"]),
        ["text:a", "version?", "text:b", "version?"]
    );
    let others = b"\x1b[q\x1b[>1q\x1b[>4;1m\x1b[2 q\x1b[?q";
    assert_eq!(
        run(&[others]),
        [format!("text:{}", String::from_utf8_lossy(others))]
    );
}

#[test]
fn status_requests_are_lifted_out_whole() {
    assert_eq!(
        run(&[b"a\x1bP$qm\x1b\\b\x1bP$q q\x9cc"]),
        ["text:a", "status:m", "text:b", "status: q", "text:c"]
    );
    assert_eq!(
        run(&[b"\x1bP", b"$", b"q\"p", b"\x1b", b"\\"]),
        ["status:\"p"]
    );
    let long = [&b"\x1bP$q"[..], &[b'x'; 100], b"\x1b\\after"].concat();
    assert_eq!(
        run(&[&long]),
        ["status:", "text:after"],
        "too long to be real, so it is refused unread"
    );
    assert_eq!(run(&[b"\x1bPq#1~\x1b\\"]), ["sixel:q#1~"]);
}

#[test]
fn extended_cursor_queries_are_lifted_out() {
    assert_eq!(run(&[b"a\x1b[?6nb"]), ["text:a", "cursor-page?", "text:b"]);
    let others = b"\x1b[6n\x1b[?5n\x1b[?6;1n";
    assert_eq!(
        run(&[others]),
        [format!("text:{}", String::from_utf8_lossy(others))]
    );
}

#[test]
fn device_attributes_are_lifted_however_the_parser_would_read_them() {
    assert_eq!(
        run(&[b"\x1b[00c\x1b[;c\x1b[0;1c\x1b[0:1c"]),
        ["attributes?"; 4]
    );
}

#[test]
fn cancel_and_substitute_abandon_a_sequence_as_the_parser_does() {
    assert_eq!(
        run(&[b"a\x1bPq#1~\x18hello\x1b[0m"]),
        ["text:a", "text:\x18hello\x1b[0m"]
    );
    assert_eq!(run(&[b"\x1b_Gi=1;AA", b"\x1aZ"]), ["text:\x1aZ"]);
    assert_eq!(run(&[b"\x1b]1337;File=inline=1:QUJD\x18x"]), ["text:\x18x"]);
    assert_eq!(
        run(&[b"\x1bPq#1~\x9cafter\x1b_Ga;\x9c\x1b\\"]),
        ["sixel:q#1~", "text:after", "kitty:a;\u{fffd}"]
    );
}

#[test]
fn graphics_attribute_queries_need_an_item_and_an_action() {
    assert_eq!(
        run(&[b"\x1b[?1;1S\x1b[?2;1;0S\x1b[?2;4S"]),
        ["graphics:1:1", "graphics:2:1", "graphics:2:4"]
    );
    let others = b"\x1b[?1S\x1b[1;1S\x1b[?1;1h";
    assert_eq!(
        run(&[others]),
        [format!("text:{}", String::from_utf8_lossy(others))]
    );
}

#[test]
fn other_escapes_stay_in_the_text() {
    let text = b"\x1b[31mred\x1b]0;title\x07\x1b_Xother\x1b\\";
    assert_eq!(
        run(&[text]),
        [format!("text:{}", String::from_utf8_lossy(text))]
    );
}

#[test]
fn sequences_split_across_reads_are_joined() {
    assert_eq!(
        run(&[b"x\x1b", b"_Gi=1;AA", b"AA\x1b", b"\\y"]),
        ["text:x", "kitty:i=1;AAAA", "text:y"]
    );
    assert_eq!(
        run(&[b"x\x1b]13", b"37;File=inline=1:Zg==\x1b\\"]),
        ["text:x", "iterm:inline=1:Zg=="]
    );
    assert_eq!(
        run(&[b"x\x1b]13", b"1;y\x07"]),
        ["text:x", "text:\x1b]131;y\x07"]
    );
}
