//! Tells Perilune when a full-screen `peri` panel opens and closes in its pane, so the
//! pane can have the whole tab meanwhile.

use std::io::{self, Write};

pub fn in_perilune() -> bool {
    std::env::var("TERM_PROGRAM").is_ok_and(|program| program == "Perilune")
}

/// A panel Perilune was told about. Dropping it tells Perilune the panel closed.
#[must_use = "dropping it says the panel closed"]
pub struct Open {
    told: bool,
}

/// Tells Perilune the panel `name` opened, when running inside it.
pub fn opened(name: &str) -> Open {
    Open {
        told: in_perilune() && send(name),
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        if self.told {
            send("closed");
        }
    }
}

fn send(message: &str) -> bool {
    let mut out = io::stdout();
    match write!(out, "\x1b]5379;{message}\x1b\\").and_then(|()| out.flush()) {
        Ok(()) => true,
        Err(err) => {
            eprintln!("peri: could not tell Perilune the panel {message}: {err}");
            false
        }
    }
}
