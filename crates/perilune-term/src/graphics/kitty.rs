//! The Kitty graphics protocol, for images sent directly in the escape sequence.
//! Reading files or shared memory named by a program is refused.

use super::{After, Graphics, Outcome, Placement, Room, Size, decode};

/// Base64 one chunked transfer may add up to before it is dropped.
const MAX_TRANSFER: usize = 96 * 1024 * 1024;
/// Perilune's own format number, for Sixel data as it was sent, which a snapshot uses to
/// pass a Sixel image on without unpacking it. The data goes through the same checks as
/// a Sixel sequence, so a program gains nothing by sending it this way. Kitty has no
/// such format.
pub(super) const SIXEL_FORMAT: u32 = 6000;

#[derive(Debug, Clone, Default)]
struct Control {
    action: u8,
    format: u32,
    medium: u8,
    compression: u8,
    width: u32,
    height: u32,
    id: u32,
    number: u32,
    placement: u32,
    more: bool,
    quiet: u8,
    columns: u32,
    rows: u32,
    keep_cursor: bool,
    unicode: bool,
    delete: u8,
}

impl Control {
    fn parse(text: &[u8]) -> Self {
        let mut control = Control {
            action: b't',
            format: 32,
            medium: b'd',
            ..Control::default()
        };
        for pair in text.split(|byte| *byte == b',') {
            let Some((&key, value)) = pair.split_first() else {
                continue;
            };
            let Some(value) = value.strip_prefix(b"=") else {
                continue;
            };
            let letter = value.first().copied().unwrap_or(0);
            let number = std::str::from_utf8(value)
                .ok()
                .and_then(|text| text.parse::<u32>().ok())
                .unwrap_or(0);
            match key {
                b'a' => control.action = letter,
                b'f' => control.format = number,
                b't' => control.medium = letter,
                b'o' => control.compression = letter,
                b's' => control.width = number,
                b'v' => control.height = number,
                b'i' => control.id = number,
                b'I' => control.number = number,
                b'p' => control.placement = number,
                b'm' => control.more = number == 1,
                b'q' => control.quiet = number.min(2) as u8,
                b'c' => control.columns = number,
                b'r' => control.rows = number,
                b'C' => control.keep_cursor = number == 1,
                b'U' => control.unicode = number == 1,
                b'd' => control.delete = letter,
                _ => {}
            }
        }
        control
    }

    fn after(&self) -> After {
        if self.keep_cursor {
            After::Stay
        } else {
            After::Image
        }
    }

    fn size(&self) -> Size {
        Size {
            columns: (self.columns > 0).then_some(self.columns),
            rows: (self.rows > 0).then_some(self.rows),
        }
    }
}

#[derive(Debug)]
pub(super) struct Transfer {
    control: Control,
    data: Vec<u8>,
}

impl Graphics {
    pub fn kitty(&mut self, body: &[u8], room: Room) -> Outcome {
        let (control_text, payload) = match body.iter().position(|byte| *byte == b';') {
            Some(split) => (&body[..split], &body[split + 1..]),
            None => (body, &[][..]),
        };
        let chunk = Control::parse(control_text);
        if let Some(mut transfer) = self.transfer.take() {
            if transfer.data.len() + payload.len() > MAX_TRANSFER {
                return reply(
                    &transfer.control,
                    Err("EFBIG:the image data is too large".into()),
                );
            }
            transfer.data.extend_from_slice(payload);
            if chunk.more {
                self.transfer = Some(transfer);
                return Outcome::default();
            }
            return self.complete(transfer.control, &transfer.data, room);
        }
        if chunk.more && matches!(chunk.action, b't' | b'T' | b'q') {
            self.transfer = Some(Transfer {
                control: chunk,
                data: payload.to_vec(),
            });
            return Outcome::default();
        }
        self.complete(chunk, payload, room)
    }

    fn complete(&mut self, control: Control, payload: &[u8], room: Room) -> Outcome {
        match control.action {
            b'q' => {
                let checked = received(&control, payload).map(drop);
                reply(&control, checked)
            }
            b't' | b'T' => match received(&control, payload) {
                Ok(image) => self.transmit(control, image, room),
                Err(err) => reply(&control, Err(err)),
            },
            b'p' => self.put(control, room),
            b'd' => {
                self.delete(&control);
                Outcome::default()
            }
            _ => reply(&control, Err("EINVAL:unsupported action".into())),
        }
    }

    fn resolve_id(&mut self, control: &Control) -> u32 {
        if control.id > 0 {
            return control.id;
        }
        let id = self.own_id();
        if control.number > 0 {
            self.numbers.insert(control.number, id);
        }
        id
    }

    fn transmit(&mut self, mut control: Control, image: decode::Received, room: Room) -> Outcome {
        let id = self.resolve_id(&control);
        let (columns, rows) = self.fit(
            image.width,
            image.height,
            control.size(),
            (!control.unicode).then_some(room),
        );
        self.store(id, image, columns, rows, false);
        if control.number > 0 {
            control.id = id;
        }
        let mut outcome = reply(&control, Ok(()));
        if control.action == b'T' && !control.unicode {
            outcome.place = Some(Placement {
                image: id,
                columns,
                rows,
                cursor: control.after(),
            });
        }
        outcome
    }

    fn put(&mut self, mut control: Control, room: Room) -> Outcome {
        let id = match (control.id, self.numbers.get(&control.number)) {
            (0, Some(id)) => *id,
            (id, _) => id,
        };
        let Some(stored) = self.store.get(id).cloned() else {
            return reply(&control, Err("ENOENT:no image with that id".into()));
        };
        let (columns, rows) = self.fit(
            stored.data.width,
            stored.data.height,
            control.size(),
            (!control.unicode).then_some(room),
        );
        let resized = super::StoredImage {
            columns,
            rows,
            ..stored
        };
        if control.number > 0 {
            control.id = id;
        }
        let mut outcome = reply(&control, Ok(()));
        if control.unicode {
            self.keep(id, resized);
            return outcome;
        }
        let placement = self.own_id();
        self.keep(placement, resized);
        outcome.place = Some(Placement {
            image: placement,
            columns,
            rows,
            cursor: control.after(),
        });
        outcome
    }

    fn delete(&mut self, control: &Control) {
        match control.delete.to_ascii_lowercase() {
            b'a' | 0 => self.store.clear(),
            b'i' => self.store.remove_source(control.id),
            b'n' => {
                if let Some(id) = self.numbers.remove(&control.number) {
                    self.store.remove_source(id);
                }
            }
            _ => {}
        }
    }
}

fn received(control: &Control, payload: &[u8]) -> Result<decode::Received, String> {
    if control.medium != b'd' {
        return Err("EBADF:only images sent in the escape sequence are accepted".into());
    }
    if control.compression != 0 {
        return Err("EINVAL:compressed image data is not supported".into());
    }
    // Sixel data longer than a Sixel sequence may be is refused before it is decoded.
    let longest_sixel = super::extract::MAX_SEQUENCE.div_ceil(3) * 4;
    if control.format == SIXEL_FORMAT
        && payload
            .iter()
            .filter(|byte| !byte.is_ascii_whitespace())
            .count()
            > longest_sixel
    {
        return Err("EINVAL:the Sixel data is too long".into());
    }
    let data = decode::base64(payload).map_err(|err| format!("EINVAL:{err}"))?;
    let checked = match control.format {
        24 => decode::raw(data, 3, control.width, control.height),
        32 => decode::raw(data, 4, control.width, control.height),
        100 => decode::png(data),
        SIXEL_FORMAT => super::sixel::received(&data),
        other => Err(format!("unknown format {other}")),
    };
    checked.map_err(|err| format!("EINVAL:{err}"))
}

/// Kitty answers only commands that carry an id or number, and `q` quiets it.
fn reply(control: &Control, result: Result<(), String>) -> Outcome {
    let addressed = control.id > 0 || control.number > 0;
    let quiet = match &result {
        Ok(()) => control.quiet >= 1,
        Err(_) => control.quiet >= 2,
    };
    if !addressed || quiet {
        return Outcome::default();
    }
    let mut keys = Vec::new();
    if control.id > 0 {
        keys.push(format!("i={}", control.id));
    }
    if control.number > 0 {
        keys.push(format!("I={}", control.number));
    }
    if control.placement > 0 {
        keys.push(format!("p={}", control.placement));
    }
    let message = result.err().unwrap_or_else(|| "OK".to_owned());
    Outcome {
        reply: Some(format!("\x1b_G{};{message}\x1b\\", keys.join(","))),
        place: None,
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    use super::*;

    const ROOM: Room = Room {
        column: 0,
        columns: 80,
        lines: 24,
    };

    fn graphics() -> Graphics {
        let mut graphics = Graphics::default();
        graphics.set_cell_size(10, 20);
        graphics
    }

    #[test]
    fn sixel_data_in_perilunes_own_format_does_no_more_than_a_sixel_sequence() {
        let sixel = b"q\"1;1;30;40#1~";
        let body = format!("a=T,f={SIXEL_FORMAT},s=1,v=1;{}", STANDARD.encode(sixel));
        let mut graphics = graphics();
        let place = graphics.kitty(body.as_bytes(), ROOM).place.unwrap();
        let stored = graphics.store.get(place.image).unwrap();
        assert_eq!(
            (stored.data.width, stored.data.height),
            (30, 40),
            "the size comes from the data"
        );
        assert!(!stored.data.is_unpacked());
        let mut plain = super::Graphics::default();
        let placed = plain.sixel(sixel, ROOM).place.unwrap();
        assert_eq!(
            plain.store.get(placed.image).unwrap().charge(),
            stored.charge()
        );
        let empty = format!("a=T,f={SIXEL_FORMAT};{}", STANDARD.encode(b"q\"1;1;30;40"));
        assert!(graphics.kitty(empty.as_bytes(), ROOM).place.is_none());
    }

    #[test]
    fn sixel_data_too_long_for_a_sixel_sequence_is_refused_before_decoding() {
        let longest = super::super::extract::MAX_SEQUENCE.div_ceil(3) * 4;
        let mut body = format!("a=T,i=7,f={SIXEL_FORMAT};").into_bytes();
        body.resize(body.len() + longest + 4, b'*');
        let outcome = graphics().kitty(&body, ROOM);
        assert_eq!(
            outcome.reply.as_deref(),
            Some("\x1b_Gi=7;EINVAL:the Sixel data is too long\x1b\\"),
            "refused for its length, not for the bytes that are not base64"
        );
    }

    #[test]
    fn support_queries_are_answered() {
        let outcome = graphics().kitty(b"i=31,s=1,v=1,a=q,t=d,f=24;AAAA", ROOM);
        assert_eq!(outcome.reply.as_deref(), Some("\x1b_Gi=31;OK\x1b\\"));
        assert!(graphics().store.get(31).is_none());
    }

    #[test]
    fn transmit_and_display_places_an_image_at_the_cursor() {
        let png = decode::encode_png(30, 40, &[200; 30 * 40 * 4]);
        let body = format!("a=T,f=100;{}", STANDARD.encode(png));
        let mut graphics = graphics();
        let outcome = graphics.kitty(body.as_bytes(), ROOM);
        assert_eq!(outcome.reply, None, "no id, so no answer");
        let place = outcome.place.unwrap();
        assert_eq!((place.columns, place.rows), (3, 2));
        assert_eq!(graphics.store.get(place.image).unwrap().data.width, 30);
    }

    #[test]
    fn chunked_virtual_placements_store_without_drawing() {
        let rgba = STANDARD.encode([9u8; 2 * 2 * 4]);
        let (first, rest) = rgba.split_at(8);
        let mut graphics = graphics();
        let start = format!("q=2,i=5,a=T,U=1,f=32,t=d,s=2,v=2,m=1;{first}");
        assert_eq!(graphics.kitty(start.as_bytes(), ROOM), Outcome::default());
        let end = format!("q=2,m=0;{rest}");
        assert_eq!(graphics.kitty(end.as_bytes(), ROOM), Outcome::default());
        let stored = &graphics.store.get(5).unwrap().data;
        assert_eq!(stored.pixels().map(|pixels| pixels.len()), Some(16));
    }

    #[test]
    fn placing_again_keeps_earlier_placements_at_their_size() {
        let rgba = STANDARD.encode([9u8; 20 * 20 * 4]);
        let mut graphics = graphics();
        let sent = format!("q=2,i=7,a=t,f=32,s=20,v=20;{rgba}");
        graphics.kitty(sent.as_bytes(), ROOM);
        let small = graphics.kitty(b"q=2,a=p,i=7,c=2,r=2", ROOM).place.unwrap();
        let large = graphics.kitty(b"q=2,a=p,i=7,c=6,r=6", ROOM).place.unwrap();
        assert_ne!(small.image, large.image);
        assert_eq!(graphics.store.get(small.image).unwrap().columns, 2);
        assert_eq!(graphics.store.get(large.image).unwrap().columns, 6);
        graphics.kitty(b"a=d,d=I,i=7", ROOM);
        assert!(
            graphics.store.is_empty(),
            "deleting the image removes its placements"
        );
    }

    #[test]
    fn own_ids_skip_ones_a_snapshot_brought_along() {
        let rgba = STANDARD.encode([9u8; 4]);
        let mut graphics = graphics();
        let from_snapshot = format!(
            "q=2,i={},a=t,f=32,s=1,v=1;{rgba}",
            super::super::FIRST_OWN_ID
        );
        graphics.kitty(from_snapshot.as_bytes(), ROOM);
        let png = decode::encode_png(1, 1, &[1, 2, 3, 255]);
        let next = format!("a=T,f=100;{}", STANDARD.encode(png));
        let placed = graphics.kitty(next.as_bytes(), ROOM).place.unwrap();
        assert_ne!(placed.image, super::super::FIRST_OWN_ID);
        assert_eq!(graphics.store.len(), 2);
    }

    #[test]
    fn files_and_shared_memory_are_refused() {
        let outcome = graphics().kitty(b"i=2,a=t,t=f,f=100;L2V0Yy9wYXNzd2Q=", ROOM);
        assert!(outcome.reply.unwrap().contains("EBADF"));
    }
}
