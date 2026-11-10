//! Kitty, iTerm2 and Sixel images fed through a screen, unpacked, then replayed from a
//! snapshot the way a reattaching client receives them.
//!
//! Input: columns, lines, cell width, cell height, then commands of a kind byte, a
//! length byte and that many bytes. The harness base64-encodes image data itself, and
//! gives Sixel data its introducer, so mutations reach the decoders instead of failing
//! before them.

#![no_main]

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use libfuzzer_sys::fuzz_target;
use perilune_term::alacritty_terminal::event::EventListener;
use perilune_term::alacritty_terminal::term::Config;
use perilune_term::{Screen, SnapshotOptions, TermSize};

#[derive(Clone)]
struct Quiet;

impl EventListener for Quiet {}

fuzz_target!(|data: &[u8]| {
    let Some((&[columns, lines, cell_width, cell_height], mut rest)) = data.split_first_chunk()
    else {
        return;
    };
    let size = TermSize::new(2 + usize::from(columns % 126), 1 + usize::from(lines % 47));
    let mut screen = Screen::new(size, Config::default(), Quiet);
    screen.set_cell_size(u32::from(cell_width % 24), u32::from(cell_height % 48));
    while let Some((&[kind, len], body)) = rest.split_first_chunk() {
        let (command, after) = body.split_at(body.len().min(usize::from(len)));
        rest = after;
        screen.feed(&sequence(kind, command), |_, _, _| {});
    }
    unpack(&mut screen);

    let replay = screen.snapshot(SnapshotOptions::default());
    let mut attached = Screen::new(size, Config::default(), Quiet);
    attached.feed(&replay, |_, _, _| {});
    unpack(&mut attached);
});

fn sequence(kind: u8, command: &[u8]) -> Vec<u8> {
    let wrap = |start: &[u8], separator: u8, end: &[u8]| {
        let split = command.iter().position(|byte| *byte == separator);
        let (head, data) = split.map_or((command, &[][..]), |at| {
            (&command[..at], &command[at + 1..])
        });
        let mut out = start.to_vec();
        out.extend_from_slice(head);
        out.push(separator);
        out.extend_from_slice(STANDARD.encode(data).as_bytes());
        out.extend_from_slice(end);
        out
    };
    match kind % 4 {
        0 => wrap(b"\x1b_G", b';', b"\x1b\\"),
        1 => wrap(b"\x1b]1337;File=", b':', b"\x07"),
        2 => command.to_vec(),
        _ => sixel(command),
    }
}

/// A Sixel image whose parameters are the digits and `;` before the command's first `q`,
/// and whose data is the rest.
fn sixel(command: &[u8]) -> Vec<u8> {
    let split = command.iter().position(|byte| *byte == b'q');
    let (parameters, data) = split.map_or((&[][..], command), |at| {
        (&command[..at], &command[at + 1..])
    });
    let mut out = b"\x1bP".to_vec();
    out.extend(
        parameters
            .iter()
            .filter(|byte| byte.is_ascii_digit() || **byte == b';')
            .take(8),
    );
    out.push(b'q');
    out.extend_from_slice(data);
    out.extend_from_slice(b"\x1b\\");
    out
}

fn unpack(screen: &mut Screen<Quiet>) {
    for image in screen.take_unpack_queue() {
        image.unpack();
        if let Some(pixels) = image.pixels() {
            assert_eq!(
                pixels.len(),
                image.width as usize * image.height as usize * 4
            );
        }
    }
}
