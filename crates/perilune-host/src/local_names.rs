//! The names this machine went by for a session. A Mac without a fixed name takes one
//! from the network it joins, and a shell keeps the one it started with: the session's
//! own, or one started in it later.

use perilune_pty::{is_host_among, remember};

/// The names the machine went by since the session started, and how to read the one it
/// has now.
pub struct LocalNames {
    /// The name the session started under, then each other one seen since.
    seen: Vec<String>,
    now: fn() -> String,
}

impl LocalNames {
    /// Taken before the shell starts, so it is the name the shell reads too.
    pub fn record() -> Self {
        Self::record_with(perilune_pty::nodename)
    }

    /// As [`LocalNames::record`], reading the machine's name with `now`.
    pub fn record_with(now: fn() -> String) -> Self {
        Self {
            seen: vec![now()],
            now,
        }
    }

    /// Whether `host`, from an OSC 7 report, is this machine by any name it went by. The
    /// name it has now is kept, for shells started under it.
    pub fn is_local(&mut self, host: &str) -> bool {
        self.look();
        is_host_among(host, self.seen.iter().map(String::as_str))
    }

    /// The name the session started under, then the others since, the one now among them.
    pub fn list(&mut self) -> Vec<String> {
        self.look();
        self.seen.clone()
    }

    fn look(&mut self) {
        remember(&mut self.seen, (self.now)());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cafe() -> String {
        "cafe-12.example.net".into()
    }

    fn library() -> String {
        "library-7.example.org".into()
    }

    fn renamed() -> LocalNames {
        LocalNames {
            seen: vec![cafe()],
            now: library,
        }
    }

    #[test]
    fn a_renamed_machine_is_local_by_its_old_and_new_names() {
        let mut names = renamed();
        for host in [
            "cafe-12.example.net",
            "cafe-12",
            "library-7",
            "",
            "localhost",
        ] {
            assert!(names.is_local(host), "{host}");
        }
        assert!(!names.is_local("devbox"));
    }

    #[test]
    fn the_start_name_comes_first_and_only_once() {
        assert_eq!(
            renamed().list(),
            ["cafe-12.example.net", "library-7.example.org"]
        );
        assert_eq!(
            LocalNames::record_with(cafe).list(),
            ["cafe-12.example.net"]
        );
    }

    #[test]
    fn a_recorded_session_knows_this_machine() {
        let mut names = LocalNames::record();
        assert!(names.is_local(&perilune_pty::nodename()));
        assert_eq!(names.list()[0], perilune_pty::nodename());
    }
}
