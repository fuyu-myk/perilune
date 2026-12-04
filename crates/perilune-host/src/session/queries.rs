//! Terminal queries the owner was sent and has not answered. An owner whose link stalls
//! or drops never answers, and a program waiting on one stalls with it, so once that owner
//! goes the host answers them from its model, as it does with no owner.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use perilune_proto::ClientMessage;
use perilune_term::alacritty_terminal::term::color::Colors;
use perilune_term::alacritty_terminal::vte::ansi::{NamedColor, Rgb};
use perilune_term::color_scheme;

use super::Session;

/// Answers kept at most; a program asks a few at a time.
const MAX_KEPT: usize = 32;
/// How long fish waits for an answer. A program that gave up sooner reads a later one as
/// typing, as it would a reply that came late over a slow link; fish, which draws its
/// prompt after asking and only then waits, cannot be told from one that gave up.
const STILL_WAITED_FOR: Duration = Duration::from_secs(10);
const ESC: u8 = 0x1b;

/// The colours the host answers queries with: the window's when it started the session.
#[derive(Debug, Clone, Copy)]
pub struct QueryColors {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    /// The theme's 16, the first of the 256 a program can ask for with OSC 4.
    pub ansi: [perilune_config::Rgb; 16],
}

/// The host's answer to a colour query: one a program set, else the palette's for OSC 4,
/// the background for OSC 11 and the foreground for the rest.
pub(super) fn queried_color(colors: &QueryColors, set: &Colors, index: usize) -> [u8; 3] {
    if let Some(rgb) = set[index] {
        return [rgb.r, rgb.g, rgb.b];
    }
    if let Ok(index) = u8::try_from(index) {
        let perilune_config::Rgb(r, g, b) = perilune_config::indexed_color(&colors.ansi, index);
        return [r, g, b];
    }
    if index == NamedColor::Background as usize {
        colors.background
    } else {
        colors.foreground
    }
}

/// The host's own answers to what the owner was asked and has not answered, oldest first.
#[derive(Debug, Default)]
pub(super) struct Unanswered {
    kept: VecDeque<(Instant, Vec<u8>)>,
    /// The owner answered by a reply, so its keys answer nothing the host kept.
    by_replies: bool,
}

impl Unanswered {
    /// Keeps the newest, since the query a program waits on is the last it asked.
    fn keep(&mut self, answer: Vec<u8>, now: Instant) {
        if self.kept.len() == MAX_KEPT {
            self.kept.pop_front();
        }
        self.kept.push_back((now, answer));
    }

    fn replied(&mut self) {
        self.by_replies = true;
        self.kept.pop_front();
    }

    /// Escapes from an owner that answers as keys, as `peri attach` passes on its
    /// terminal's, settle everything asked so far.
    fn typed_escapes(&mut self) {
        if !self.by_replies {
            self.kept.clear();
        }
    }

    /// Takes the answers still waited for, oldest first, as the owner goes.
    fn take(&mut self, now: Instant) -> Vec<Vec<u8>> {
        self.by_replies = false;
        std::mem::take(&mut self.kept)
            .into_iter()
            .filter(|(asked, _)| now.duration_since(*asked) < STILL_WAITED_FOR)
            .map(|(_, answer)| answer)
            .collect()
    }
}

impl Session {
    /// Answers a query now with no owner; otherwise the owner answers, and the host keeps
    /// its own answer should the owner go first.
    pub(super) fn answer_query(&mut self, answer: Vec<u8>) {
        if self.attached.is_none() {
            self.write_pty(answer);
        } else {
            self.unanswered.keep(answer, Instant::now());
        }
    }

    /// The app replies once to each query, in order, and once it has, its keys and what it
    /// tells programs unasked settle nothing. A client that answers as keys sends escapes,
    /// which settle everything asked so far, so nothing is answered twice; plain typing, as
    /// typed before a query arrived, settles nothing, nor does light or dark, which the host
    /// keeps no answer for.
    pub(super) fn owner_sent(&mut self, message: &ClientMessage) {
        match message {
            ClientMessage::Reply(_) => self.unanswered.replied(),
            ClientMessage::Input(bytes)
                if bytes.contains(&ESC) && !color_scheme::is_report(bytes) =>
            {
                self.unanswered.typed_escapes()
            }
            _ => {}
        }
    }

    /// Light or dark, which the owner answers as keys rather than a reply, as hosts before
    /// this one do not know the question; so the host answers only with no owner, or while
    /// the owner's keys wait for a viewer that has control.
    pub(super) fn answer_color_scheme(&mut self) {
        if self.attached.is_none() || self.audience.lent() {
            let [r, g, b] = queried_color(
                &self.colors,
                self.screen.term().colors(),
                NamedColor::Background as usize,
            );
            let dark = color_scheme::is_dark(Rgb { r, g, b });
            self.write_pty(color_scheme::report(dark).into_bytes());
        }
    }

    /// The owner went without answering what it was asked; the host answers instead.
    pub(super) fn answer_for_lost_owner(&mut self) {
        for answer in self.unanswered.take(Instant::now()) {
            self.write_pty(answer);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use perilune_term::alacritty_terminal::event::{Event as TermEvent, EventListener};
    use perilune_term::alacritty_terminal::term::Config;
    use perilune_term::{Screen, TermSize};

    use super::*;
    use perilune_config::Rgb as ThemeRgb;

    #[derive(Clone, Default)]
    struct Asked(Arc<Mutex<Vec<TermEvent>>>);

    impl EventListener for Asked {
        fn send_event(&self, event: TermEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    fn colors() -> QueryColors {
        let mut ansi = [ThemeRgb(0, 0, 0); 16];
        ansi[1] = ThemeRgb(0xcc, 0x22, 0x11);
        QueryColors {
            foreground: [1, 1, 1],
            background: [2, 2, 2],
            ansi,
        }
    }

    #[test]
    fn palette_queries_get_the_theme_s_16_and_xterm_s_cube_and_greys() {
        let asked = Asked::default();
        let mut screen = Screen::new(TermSize::new(20, 4), Config::default(), asked.clone());
        screen.feed(
            b"\x1b]4;1;?\x07\x1b]4;196;?\x07\x1b]4;232;?\x07",
            |_, _, _| {},
        );
        let answers: Vec<[u8; 3]> = std::mem::take(&mut *asked.0.lock().unwrap())
            .into_iter()
            .filter_map(|event| match event {
                TermEvent::ColorRequest(index, _) => {
                    Some(queried_color(&colors(), screen.term().colors(), index))
                }
                _ => None,
            })
            .collect();
        assert_eq!(answers, [[0xcc, 0x22, 0x11], [255, 0, 0], [8, 8, 8]]);
    }

    #[test]
    fn a_set_colour_is_answered_else_the_background_to_osc_11_and_the_foreground_otherwise() {
        let asked = Asked::default();
        let mut screen = Screen::new(TermSize::new(20, 4), Config::default(), asked.clone());
        let colors = colors();
        let answer = |screen: &mut Screen<Asked>, bytes: &[u8]| -> Vec<[u8; 3]> {
            screen.feed(bytes, |_, _, _| {});
            std::mem::take(&mut *asked.0.lock().unwrap())
                .into_iter()
                .filter_map(|event| match event {
                    TermEvent::ColorRequest(index, _) => {
                        Some(queried_color(&colors, screen.term().colors(), index))
                    }
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            answer(&mut screen, b"\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07"),
            [[1, 1, 1], [2, 2, 2], [1, 1, 1]]
        );
        assert_eq!(
            answer(&mut screen, b"\x1b]11;#0a0b0c\x07\x1b]11;?\x07"),
            [[10, 11, 12]]
        );
    }

    #[test]
    fn answers_come_out_oldest_first_and_only_once() {
        let mut unanswered = Unanswered::default();
        let now = Instant::now();
        unanswered.keep(b"first".to_vec(), now);
        unanswered.keep(b"second".to_vec(), now);
        assert_eq!(
            unanswered.take(now),
            [b"first".to_vec(), b"second".to_vec()]
        );
        assert!(unanswered.take(now).is_empty());
    }

    #[test]
    fn a_reply_settles_the_oldest_only() {
        let mut unanswered = Unanswered::default();
        let now = Instant::now();
        unanswered.keep(b"first".to_vec(), now);
        unanswered.keep(b"second".to_vec(), now);
        unanswered.replied();
        assert_eq!(unanswered.take(now), [b"second".to_vec()]);
    }

    #[test]
    fn a_query_nobody_still_waits_for_is_not_answered() {
        let mut unanswered = Unanswered::default();
        let asked = Instant::now();
        unanswered.keep(b"stale".to_vec(), asked);
        unanswered.keep(b"fresh".to_vec(), asked + STILL_WAITED_FOR);
        let later = asked + STILL_WAITED_FOR + Duration::from_millis(1);
        assert_eq!(unanswered.take(later), [b"fresh".to_vec()]);
    }

    #[test]
    fn escapes_typed_settle_everything_until_the_owner_replies() {
        let mut unanswered = Unanswered::default();
        let now = Instant::now();
        unanswered.keep(b"first".to_vec(), now);
        unanswered.typed_escapes();
        assert!(unanswered.take(now).is_empty(), "answered as keys");

        unanswered.keep(b"first".to_vec(), now);
        unanswered.keep(b"second".to_vec(), now);
        unanswered.replied();
        unanswered.keep(b"third".to_vec(), now);
        unanswered.typed_escapes();
        assert_eq!(
            unanswered.take(now),
            [b"second".to_vec(), b"third".to_vec()],
            "an owner that replies answers no other way"
        );

        unanswered.keep(b"fourth".to_vec(), now);
        unanswered.typed_escapes();
        assert!(
            unanswered.take(now).is_empty(),
            "the next owner starts over"
        );
    }

    #[test]
    fn the_newest_are_kept() {
        let mut unanswered = Unanswered::default();
        let now = Instant::now();
        for n in 0..MAX_KEPT + 5 {
            unanswered.keep(n.to_string().into_bytes(), now);
        }
        let kept = unanswered.take(now);
        assert_eq!(kept.len(), MAX_KEPT);
        assert_eq!(kept.last(), Some(&(MAX_KEPT + 4).to_string().into_bytes()));
    }
}
