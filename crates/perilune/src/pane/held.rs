//! What is typed while a remote pane reconnects, sent once it is back, if it still makes
//! sense there. Typing with a gap in it could run something else, so it all goes or none
//! does.

use std::time::{Duration, SystemTime};

use perilune_client::wake::since_boot;

/// Typing held while a pane reconnects, at most.
const MAX_HELD: usize = 64 * 1024;
/// Typing held longer than this, sleep included, is no longer meant.
const MAX_AGE: Duration = Duration::from_secs(60);

/// Why typing while reconnecting was not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// More was typed than is held.
    TooMuch,
    /// Typing just before the link was noticed gone may not have reached the host, so
    /// what followed would arrive without its start.
    Unheard,
    /// It was typed too long ago to still be meant.
    Stale,
    /// The pane came back to a new session.
    NewSession,
    /// The session runs something other than it did when the link went.
    Changed,
    /// Another window or terminal took up the session meanwhile.
    Taken,
    /// What the session ran when the link went is not known.
    Unknown,
}

impl Dropped {
    /// Why, as the end of a sentence says it.
    pub fn why(self) -> String {
        match self {
            Self::TooMuch => format!("more than {} KiB was typed", MAX_HELD / 1024),
            Self::Unheard => {
                "typing just before the link was noticed gone may not have arrived".to_owned()
            }
            Self::Stale => "it was typed over a minute ago".to_owned(),
            Self::NewSession => "the pane came back to a new session".to_owned(),
            Self::Changed => "the session runs something else now".to_owned(),
            Self::Taken => "another window or terminal took up the session".to_owned(),
            Self::Unknown => "what the session ran when the link went is not known".to_owned(),
        }
    }
}

/// When something was typed, by the wall clock and by one that counts sleep but never
/// jumps, so neither a clock set back nor a long sleep makes old typing look fresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub wall: SystemTime,
    pub since_boot: Duration,
}

impl Moment {
    pub fn now() -> Self {
        Self {
            wall: SystemTime::now(),
            since_boot: since_boot(),
        }
    }

    /// Whether `self` is over a minute after `then` by either clock; a clock that went
    /// back tells nothing, so it counts as too long.
    fn long_after(self, then: Moment) -> bool {
        let wall = self
            .wall
            .duration_since(then.wall)
            .map_or(true, |age| age > MAX_AGE);
        let slept = self
            .since_boot
            .checked_sub(then.since_boot)
            .is_none_or(|age| age > MAX_AGE);
        wall || slept
    }
}

#[derive(Debug, Default)]
pub struct Held {
    bytes: Vec<u8>,
    /// When the first of it was typed, by the wall clock, which runs on through sleep.
    since: Option<Moment>,
    /// Why none of it is to be sent, once that is known.
    dropped: Option<Dropped>,
    /// Whether anything was typed at all.
    typed: bool,
}

impl Held {
    pub fn hold(&mut self, input: &[u8], now: Moment) {
        self.typed = true;
        if self.dropped.is_some() {
            return;
        }
        if self.bytes.len() + input.len() > MAX_HELD {
            self.drop_all(Dropped::TooMuch);
        } else {
            self.bytes.extend_from_slice(input);
            self.since.get_or_insert(now);
        }
    }

    /// Nothing typed from now until the pane is back is to be sent.
    pub fn drop_all(&mut self, why: Dropped) {
        self.bytes = Vec::new();
        self.since = None;
        self.dropped.get_or_insert(why);
    }

    /// What to send now the pane is back, or why nothing is. `mismatch` says why the
    /// session it came back to is not the one typed at, if it is not.
    pub fn take(&mut self, now: Moment, mismatch: Option<Dropped>) -> Result<Vec<u8>, Dropped> {
        let held = std::mem::take(self);
        if !held.typed {
            return Ok(Vec::new());
        }
        if let Some(why) = held.dropped {
            return Err(why);
        }
        let stale = held.since.is_some_and(|since| now.long_after(since));
        if stale {
            return Err(Dropped::Stale);
        }
        mismatch.map_or(Ok(held.bytes), Err)
    }

    /// Why typing will not be sent, if that is known already.
    pub fn dropped(&self) -> Option<Dropped> {
        self.dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(wall: u64, since_boot: u64) -> Moment {
        Moment {
            wall: SystemTime::UNIX_EPOCH + Duration::from_secs(wall),
            since_boot: Duration::from_secs(since_boot),
        }
    }

    #[test]
    fn typing_is_held_whole_or_not_at_all() {
        let now = Moment::now();
        let mut held = Held::default();
        held.hold(&vec![b'a'; MAX_HELD - 1], now);
        held.hold(b"b", now);
        assert_eq!(held.dropped(), None);
        let typed = held.take(now, None).unwrap();
        assert_eq!(typed.len(), MAX_HELD);
        assert!(typed.ends_with(b"ab"));

        held.hold(b"cat > notes.md <<EOF\r", now);
        held.hold(&vec![b'x'; MAX_HELD], now);
        held.hold(b"EOF\r", now);
        assert_eq!(held.dropped(), Some(Dropped::TooMuch));
        assert_eq!(
            held.take(now, None),
            Err(Dropped::TooMuch),
            "nothing with a gap"
        );
        assert_eq!(held.take(now, None), Ok(Vec::new()));
    }

    #[test]
    fn held_typing_goes_only_while_fresh_and_to_what_it_was_typed_at() {
        let typed = at(1_000_000, 500);
        let soon = at(1_000_005, 505);
        let mut held = Held::default();
        held.hold(b"make deploy\r", typed);
        let overnight = at(1_000_000 + 8 * 3600, 500 + 8 * 3600);
        assert_eq!(held.take(overnight, None), Err(Dropped::Stale));

        // Neither a wall clock set back nor one that misses a sleep makes it fresh.
        held.hold(b"make deploy\r", typed);
        assert_eq!(held.take(at(999_000, 505), None), Err(Dropped::Stale));
        held.hold(b"make deploy\r", typed);
        assert_eq!(held.take(at(1_000_005, 4000), None), Err(Dropped::Stale));

        held.hold(b"make deploy\r", typed);
        let changed = Some(Dropped::Changed);
        assert_eq!(held.take(soon, changed), Err(Dropped::Changed));

        held.hold(b"ls\r", typed);
        assert_eq!(held.take(soon, None), Ok(b"ls\r".to_vec()));
    }

    #[test]
    fn typing_after_a_line_that_may_be_lost_is_not_sent() {
        let now = Moment::now();
        let mut held = Held::default();
        held.drop_all(Dropped::Unheard);
        assert_eq!(held.dropped(), Some(Dropped::Unheard), "the card says so");
        assert_eq!(
            held.take(now, None),
            Ok(Vec::new()),
            "nothing typed, nothing to say"
        );

        held.drop_all(Dropped::Unheard);
        held.hold(b"--force\r", now);
        assert_eq!(
            held.take(now, None),
            Err(Dropped::Unheard),
            "the tail of a lost line"
        );
    }
}
