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

/// Most names a session's machine is remembered by.
pub const MAX_NAMES: usize = 8;

/// Adds `name` to the names a machine went by unless it is among them. Past
/// [`MAX_NAMES`], the oldest after the first goes, so the name a session started under
/// stays.
pub fn remember(names: &mut Vec<String>, name: String) {
    if name.is_empty() || names.iter().any(|known| known.eq_ignore_ascii_case(&name)) {
        return;
    }
    names.push(name);
    if names.len() > MAX_NAMES {
        names.remove(1);
    }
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
    fn names_are_remembered_once_keeping_the_first_and_the_latest() {
        let mut names = Vec::new();
        remember(&mut names, START.into());
        remember(&mut names, NOW.into());
        remember(&mut names, NOW.to_ascii_uppercase());
        remember(&mut names, String::new());
        assert_eq!(names, [START, NOW]);
        for n in 0..MAX_NAMES {
            remember(&mut names, format!("net-{n}"));
        }
        assert_eq!(names.len(), MAX_NAMES);
        assert_eq!(names[0], START, "the name the session started under");
        assert_eq!(names[MAX_NAMES - 1], format!("net-{}", MAX_NAMES - 1));
        assert!(!names.iter().any(|name| name == NOW), "the oldest after it");
    }

    #[test]
    fn this_machine_is_known_by_its_name_now_and_its_first_label() {
        let name = nodename();
        assert!(!name.is_empty());
        let is_local_host = |host: &str| is_host_among(host, [name.as_str()]);
        assert!(is_local_host(&name));
        assert!(is_local_host(&name.to_ascii_uppercase()));
        let short = name.split('.').next().unwrap_or_default();
        assert!(is_local_host(short));
        assert!(!is_local_host("surely-not-this-machine.invalid"));
    }
}
