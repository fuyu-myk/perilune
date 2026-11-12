//! Whether the machine an OSC 7 report names is this one.
//!
//! A Mac without a fixed name takes one from the network it joins, so its name can
//! change while a session runs, and the session's shell keeps the one it started with.

/// This machine's name now.
pub fn nodename() -> String {
    rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned()
}

/// Whether `host`, from an OSC 7 report, names a machine known by `names`: no host and
/// `localhost` always do, and a name matches in full or by the part before its first
/// dot, either way ignoring ASCII case.
pub fn is_host_among<'a>(host: &str, names: impl IntoIterator<Item = &'a str>) -> bool {
    host.is_empty() || host == "localhost" || names.into_iter().any(|name| is_named(host, name))
}

/// Whether `host` is `name` in full or by the part before its first dot, ignoring ASCII
/// case.
pub fn is_named(host: &str, name: &str) -> bool {
    name.eq_ignore_ascii_case(host)
        || name
            .split('.')
            .next()
            .is_some_and(|short| short.eq_ignore_ascii_case(host))
}

/// Whether a host name from an OSC 7 report means this machine, by the name it has now.
pub fn is_local_host(host: &str) -> bool {
    is_host_among(host, [nodename().as_str()])
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "cafe-12.example.net";
    const NOW: &str = "wifi-10-43-60-27.wifi.berkeley.edu";

    #[test]
    fn no_host_and_localhost_are_always_this_machine() {
        assert!(is_host_among("", []));
        assert!(is_host_among("localhost", []));
        assert!(is_local_host(""));
        assert!(is_local_host("localhost"));
    }

    #[test]
    fn a_name_matches_in_full_or_by_its_first_label_in_any_case() {
        for host in [
            START,
            "CAFE-12.Example.NET",
            "cafe-12",
            "Cafe-12",
            NOW,
            "wifi-10-43-60-27",
        ] {
            assert!(is_host_among(host, [START, NOW]), "{host}");
        }
    }

    #[test]
    fn only_a_whole_name_or_first_label_matches() {
        for host in [
            "cafe",
            "cafe-1",
            "cafe-12.example",
            "example.net",
            "12.example.net",
            "devbox",
            "localhost.localdomain",
            " cafe-12",
        ] {
            assert!(!is_host_among(host, [START, NOW]), "{host}");
        }
    }

    #[test]
    fn an_empty_or_dot_led_name_matches_no_host() {
        assert!(!is_host_among("x", ["", ".local"]));
        assert!(is_host_among("x.local", [".local", "x.local"]));
    }

    #[test]
    fn this_machine_is_local_by_its_name_now_and_its_first_label() {
        let name = nodename();
        assert!(!name.is_empty());
        assert!(is_local_host(&name));
        assert!(is_local_host(&name.to_ascii_uppercase()));
        let short = name.split('.').next().unwrap_or_default();
        assert!(is_local_host(short));
        assert!(!is_local_host("surely-not-this-machine.invalid"));
    }
}
