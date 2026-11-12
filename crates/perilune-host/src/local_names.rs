//! The names this machine went by for a session. A Mac without a fixed name takes one
//! from the network it joins, and the session's shell keeps the one it started with.

use perilune_pty::is_host_among;

/// The machine's name when the session started, and how to read the one it has now.
pub struct LocalNames {
    start: String,
    now: fn() -> String,
}

impl LocalNames {
    /// Taken before the shell starts, so it is the name the shell reads too.
    pub fn record() -> Self {
        Self::record_with(perilune_pty::nodename)
    }

    /// As [`LocalNames::record`], reading the machine's name with `now`.
    pub fn record_with(now: fn() -> String) -> Self {
        Self { start: now(), now }
    }

    /// Whether `host`, from an OSC 7 report, is this machine by either name.
    pub fn is_local(&self, host: &str) -> bool {
        let now = (self.now)();
        is_host_among(host, [self.start.as_str(), now.as_str()])
    }

    /// The name the session started under, then the one the machine has now if another.
    pub fn list(&self) -> Vec<String> {
        let now = (self.now)();
        if now.eq_ignore_ascii_case(&self.start) {
            vec![self.start.clone()]
        } else {
            vec![self.start.clone(), now]
        }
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
            start: cafe(),
            now: library,
        }
    }

    #[test]
    fn a_renamed_machine_is_local_by_its_old_and_new_names() {
        let names = renamed();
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
        let names = LocalNames::record();
        assert!(names.is_local(&perilune_pty::nodename()));
        assert_eq!(names.list(), [perilune_pty::nodename()]);
    }
}
