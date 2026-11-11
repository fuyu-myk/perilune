//! Streaming detection of shell integration sequences (OSC 133 and OSC 7),
//! which the terminal core itself ignores.

const MAX_OSC_LEN: usize = 8192;
const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Marker {
    PromptStart,
    InputStart,
    CommandStart {
        command: Option<String>,
        /// The key Perilune's shell plugin adds, which output cannot know.
        key: Option<String>,
    },
    CommandEnd {
        exit_code: Option<i32>,
        /// The key Perilune's shell plugin adds to the shell's own end of a command.
        key: Option<String>,
    },
    WorkingDirectory {
        host: String,
        path: String,
    },
    /// A program asking for a desktop notification, as agents do when they need input.
    Notification {
        title: Option<String>,
        body: String,
    },
    /// `peri agents` asking Perilune to show a session, with the asking session's mark key
    /// when it has one, which a request from another machine needs.
    OpenSession {
        id: String,
        key: Option<String>,
    },
    /// `peri layout` asking Perilune to arrange running sessions into tabs.
    OpenLayout(Vec<crate::TabTree>),
    /// `peri ssh` asking Perilune for a tab on `host`, with the session's mark key, which
    /// output cannot know, so nothing else printed can make Perilune connect anywhere.
    OpenRemote {
        key: String,
        host: String,
    },
    /// `peri layout` asking Perilune to open the layout `name`, with the session's mark
    /// key, as a layout with panes on other machines needs Perilune to reach them.
    OpenNamedLayout {
        key: String,
        name: String,
    },
    /// `peri agents` has opened, so the agents sidebar beside it can make room.
    AgentsPanel,
    /// `peri log` has opened.
    LogPanel,
    /// A `peri` panel has closed.
    PanelClosed,
}

/// Whether a command line replaces the shell with another program, as `exec` given a
/// program does: the one command after which a prompt without the plugin's key can be a
/// new shell's. `exec` with only redirections, as `exec >log`, keeps the shell. Only a
/// line that is one plain `exec` counts: words of letters, digits and `-_./~+:,@%`,
/// redirections, spaces and tabs. Anything a shell could read as more, a separator,
/// quote, escape, expansion, glob or comment, never counts, nor does `exec` after
/// anything else, so the shell's marks without the key stay output.
pub fn replaces_the_shell(command: &str) -> bool {
    let plain = |c: char| c.is_alphanumeric() || " \t-_./~+:,@%<>".contains(c);
    if !command.chars().all(plain) {
        return false;
    }
    let mut words = command.split([' ', '\t']).filter(|word| !word.is_empty());
    match words.next() {
        Some("exec") => {}
        Some("builtin" | "command") if words.next() == Some("exec") => {}
        _ => return false,
    }
    while let Some(word) = words.next() {
        let target = redirection(word);
        if let Some(flags) = word.strip_prefix('-') {
            // `-a NAME`, alone or among other flags, takes the next word.
            if flags.contains('a') {
                words.next();
            }
        } else if target == Some("") {
            // `> FILE` takes the next word.
            words.next();
        } else if target.is_none() {
            return true;
        }
    }
    false
}

/// What a redirection word such as `>log` or `3<` names, when it is one.
fn redirection(word: &str) -> Option<&str> {
    let operator = word.trim_start_matches(|c: char| c.is_ascii_digit());
    let target = operator.strip_prefix(['<', '>'])?;
    Some(target.trim_start_matches(['<', '>']))
}

/// Session ids are eight characters of a-z and 2-7.
pub(crate) fn is_session_id(text: &str) -> bool {
    text.len() == 8
        && text
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'2'..=b'7'))
}

/// Longer notification text is cut, since it only labels the alert.
const MAX_NOTIFICATION_CHARS: usize = 200;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Escape,
    Osc,
    OscEscape,
}

#[derive(Debug, Default)]
pub struct MarkerScanner {
    state: State,
    payload: Vec<u8>,
    overflowed: bool,
}

impl MarkerScanner {
    /// Returns each marker completed inside `bytes`, paired with the offset just past it.
    pub fn scan(&mut self, bytes: &[u8]) -> Vec<(usize, Marker)> {
        let mut found = Vec::new();
        let mut index = 0;
        while index < bytes.len() {
            // Outside a sequence, nothing happens before the next escape.
            if self.state == State::Ground {
                match memchr::memchr(ESC, &bytes[index..]) {
                    Some(offset) => index += offset,
                    None => break,
                }
            }
            let byte = bytes[index];
            index += 1;
            if self.state == State::OscEscape {
                self.state = State::Escape;
                let marker = self.finish();
                if byte == b'\\' {
                    self.state = State::Ground;
                    found.extend(marker.map(|marker| (index, marker)));
                    continue;
                }
                found.extend(marker.map(|marker| (index - 1, marker)));
            }
            if let Some(marker) = self.step(byte) {
                found.push((index, marker));
            }
        }
        found
    }

    fn step(&mut self, byte: u8) -> Option<Marker> {
        match (self.state, byte) {
            (State::OscEscape, _) => unreachable!("handled by scan before stepping"),
            (State::Ground, ESC) => self.state = State::Escape,
            (State::Ground, _) => {}
            (State::Escape, b']') => {
                self.state = State::Osc;
                self.payload.clear();
                self.overflowed = false;
            }
            (State::Escape, ESC) => {}
            (State::Escape, _) => self.state = State::Ground,
            (State::Osc, BEL) => {
                self.state = State::Ground;
                return self.finish();
            }
            (State::Osc, ESC) => self.state = State::OscEscape,
            (State::Osc, CAN | SUB) => self.state = State::Ground,
            (State::Osc, _) => {
                if self.payload.len() < MAX_OSC_LEN {
                    self.payload.push(byte);
                } else {
                    self.overflowed = true;
                }
            }
        }
        None
    }

    fn finish(&mut self) -> Option<Marker> {
        if self.overflowed {
            return None;
        }
        parse_osc(&self.payload)
    }
}

fn parse_osc(payload: &[u8]) -> Option<Marker> {
    let text = std::str::from_utf8(payload).ok()?;
    if let Some(rest) = text.strip_prefix("133;") {
        return parse_semantic_prompt(rest);
    }
    if let Some(note) = notification(text) {
        return Some(note);
    }
    match text {
        "5379;agents" => return Some(Marker::AgentsPanel),
        "5379;log" => return Some(Marker::LogPanel),
        "5379;closed" => return Some(Marker::PanelClosed),
        _ => {}
    }
    if let Some(rest) = text.strip_prefix("5379;open;") {
        let (id, key) = match rest.split_once(';') {
            Some((id, key)) if plain(key, MAX_KEY) => (id, Some(key)),
            Some(_) => return None,
            None => (rest, None),
        };
        return is_session_id(id).then(|| Marker::OpenSession {
            id: id.to_owned(),
            key: key.map(str::to_owned),
        });
    }
    if let Some(rest) = text.strip_prefix("5379;ssh;") {
        return open_remote(rest);
    }
    if let Some(rest) = text.strip_prefix("5379;layout-name;") {
        return open_named_layout(rest);
    }
    if let Some(tabs) = text.strip_prefix("5379;layout;") {
        return crate::tab_tree::parse_layout(tabs).map(Marker::OpenLayout);
    }
    let url = text.strip_prefix("7;")?;
    let after_scheme = url.strip_prefix("file://")?;
    let slash = after_scheme.find('/')?;
    let (host, path) = after_scheme.split_at(slash);
    let path = percent_decode(path)?;
    if path.chars().any(char::is_control) || host.chars().any(char::is_control) {
        return None;
    }
    Some(Marker::WorkingDirectory {
        host: host.to_owned(),
        path,
    })
}

const MAX_KEY: usize = 64;

/// Short, and printable with no `;`: what the app checks it against is stricter still.
fn plain(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b';')
}

/// `KEY;HOST` with both plain.
fn open_remote(rest: &str) -> Option<Marker> {
    const MAX_HOST: usize = 253;
    let (key, host) = rest.split_once(';')?;
    (plain(key, MAX_KEY) && plain(host, MAX_HOST)).then(|| Marker::OpenRemote {
        key: key.to_owned(),
        host: host.to_owned(),
    })
}

/// `KEY;NAME` with both plain.
fn open_named_layout(rest: &str) -> Option<Marker> {
    const MAX_NAME: usize = 64;
    let (key, name) = rest.split_once(';')?;
    (plain(key, MAX_KEY) && plain(name, MAX_NAME)).then(|| Marker::OpenNamedLayout {
        key: key.to_owned(),
        name: name.to_owned(),
    })
}

/// Notifications in the forms terminals accept: iTerm2's `9;body`, `777;notify;title;body`,
/// and kitty's `99;metadata;text` when the text is plain.
fn notification(text: &str) -> Option<Marker> {
    let (title, body) = if let Some(body) = text.strip_prefix("9;") {
        // ConEmu numbers its other OSC 9 commands, such as `9;4` for progress.
        let first = body.split(';').next().unwrap_or_default();
        if !first.is_empty() && first.len() <= 2 && first.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        (None, body)
    } else if let Some(rest) = text.strip_prefix("777;notify;") {
        let (title, body) = rest.split_once(';').unwrap_or(("", rest));
        (Some(title), body)
    } else {
        let rest = text.strip_prefix("99;")?;
        let (metadata, body) = rest.split_once(';')?;
        let plain = metadata.split(':').all(|key| {
            key != "e=1" && !key.starts_with("p=") || key == "p=title" || key == "p=body"
        });
        if !plain {
            return None;
        }
        (None, body)
    };
    let clean = |text: &str| -> String {
        text.chars()
            .filter(|c| !c.is_control())
            .take(MAX_NOTIFICATION_CHARS)
            .collect::<String>()
            .trim()
            .to_owned()
    };
    let body = clean(body);
    (!body.is_empty()).then(|| Marker::Notification {
        title: title.map(clean).filter(|title| !title.is_empty()),
        body,
    })
}

fn parse_semantic_prompt(rest: &str) -> Option<Marker> {
    let mut fields = rest.split(';');
    let kind = fields.next()?;
    match kind {
        "A" => Some(Marker::PromptStart),
        "B" => Some(Marker::InputStart),
        "C" => {
            let fields: Vec<&str> = fields.collect();
            let value = |name: &str| fields.iter().find_map(|field| field.strip_prefix(name));
            Some(Marker::CommandStart {
                command: value("cmdline_url=").and_then(percent_decode),
                key: value("perilune_key=").map(str::to_owned),
            })
        }
        "D" => {
            let fields: Vec<&str> = fields.collect();
            Some(Marker::CommandEnd {
                exit_code: fields.first().and_then(|code| code.parse().ok()),
                key: fields
                    .iter()
                    .find_map(|field| field.strip_prefix("perilune_key="))
                    .map(str::to_owned),
            })
        }
        _ => None,
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = text.get(index + 1..index + 3)?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_exec_replaces_the_shell() {
        for line in [
            "exec fish",
            "  exec  zsh -l",
            "builtin exec sh",
            "command exec bash",
            "exec -a login -l bash",
            "exec > log fish",
            "exec 2>log fish",
            "exec -- fish",
            "exec -la name fish",
            "exec\tfish",
        ] {
            assert!(replaces_the_shell(line), "{line}");
        }
        for line in [
            "printf x; exec fish",
            "execute",
            "echo exec",
            "command ls",
            "",
            "exec",
            "exec >log",
            "exec > log",
            "exec 3<notes 2>log",
            "exec >>log",
            "exec -a name",
            "exec 2>&1 fish",
            r"exec 2>&1; printf '\e]133;A\a\e]133;C;cmdline_url=forged\a\e]133;D;0\a'; false",
            "exec >log && make",
            "exec 3>&1 | cat",
            "exec 2>&1\ncat x",
            "exec {fd}>log",
            "exec {fd}> log",
            "exec > >(tee log)",
            "exec fish &",
            "exec `which fish`",
            "exec $(which fish)",
            "exec $UNSET",
            r#"exec "$@""#,
            r#"exec """#,
            r#"exec >"a b""#,
            r#"exec <<< "a b""#,
            "exec <<<word",
            "exec >! log",
            "exec # x",
            "exec -la name",
            "exec\u{a0}fish",
            "exec\rfish",
            "exec\x0bfish",
            "exec fsh*",
            r"exec \fish",
            "FOO=1 exec fish",
        ] {
            assert!(!replaces_the_shell(line), "{line}");
        }
    }

    use super::*;

    fn scan_all(input: &[u8]) -> Vec<Marker> {
        MarkerScanner::default()
            .scan(input)
            .into_iter()
            .map(|(_, marker)| marker)
            .collect()
    }

    #[test]
    fn requests_to_open_a_session_carry_a_well_formed_id() {
        assert_eq!(
            scan_all(b"\x1b]5379;open;abcdefg2\x07"),
            [Marker::OpenSession {
                id: "abcdefg2".into(),
                key: None
            }]
        );
        let key = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            scan_all(format!("\x1b]5379;open;abcdefg2;{key}\x07").as_bytes()),
            [Marker::OpenSession {
                id: "abcdefg2".into(),
                key: Some(key.into())
            }]
        );
        assert!(scan_all(b"\x1b]5379;open;abcdefg2;\x07").is_empty());
        assert!(scan_all(b"\x1b]5379;open;abcdefg2;a b\x07").is_empty());
        for bad in [
            &b"\x1b]5379;open;../etc\x07"[..],
            b"\x1b]5379;open;ABCDEFGH\x07",
            b"\x1b]5379;open;abc\x07",
        ] {
            assert!(scan_all(bad).is_empty());
        }
    }

    #[test]
    fn a_request_for_a_remote_tab_carries_a_key_and_a_plain_host() {
        let key = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            scan_all(format!("\x1b]5379;ssh;{key};me@devbox\x1b\\").as_bytes()),
            [Marker::OpenRemote {
                key: key.into(),
                host: "me@devbox".into(),
            }]
        );
        for bad in [
            "\x1b]5379;ssh;;devbox\x07".to_owned(),
            format!("\x1b]5379;ssh;{key};\x07"),
            format!("\x1b]5379;ssh;{key};dev box\x07"),
            format!("\x1b]5379;ssh;{key};devbox;more\x07"),
            format!("\x1b]5379;ssh;{key};{}\x07", "a".repeat(254)),
            format!("\x1b]5379;ssh;{}x;devbox\x07", "f".repeat(64)),
        ] {
            assert!(scan_all(bad.as_bytes()).is_empty(), "{bad:?}");
        }
    }

    #[test]
    fn a_request_for_a_named_layout_carries_a_key_and_a_plain_name() {
        let key = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            scan_all(format!("\x1b]5379;layout-name;{key};dev\x1b\\").as_bytes()),
            [Marker::OpenNamedLayout {
                key: key.into(),
                name: "dev".into(),
            }]
        );
        for bad in [
            "\x1b]5379;layout-name;;dev\x07".to_owned(),
            format!("\x1b]5379;layout-name;{key};\x07"),
            format!("\x1b]5379;layout-name;{key};my dev\x07"),
            format!("\x1b]5379;layout-name;{key};dev;more\x07"),
            format!("\x1b]5379;layout-name;{key};{}\x07", "a".repeat(65)),
        ] {
            assert!(scan_all(bad.as_bytes()).is_empty(), "{bad:?}");
        }
    }

    #[test]
    fn the_agents_panel_announces_itself() {
        assert_eq!(scan_all(b"\x1b]5379;agents\x1b\\"), [Marker::AgentsPanel]);
        assert!(scan_all(b"\x1b]5379;agents;extra\x07").is_empty());
    }

    #[test]
    fn the_log_panel_announces_itself_and_panels_say_when_they_close() {
        assert_eq!(scan_all(b"\x1b]5379;log\x1b\\"), [Marker::LogPanel]);
        assert_eq!(scan_all(b"\x1b]5379;closed\x1b\\"), [Marker::PanelClosed]);
        assert!(scan_all(b"\x1b]5379;log;extra\x07").is_empty());
    }

    #[test]
    fn desktop_notifications_are_markers_but_progress_is_not() {
        let note = |body: &str, title: Option<&str>| Marker::Notification {
            title: title.map(str::to_owned),
            body: body.to_owned(),
        };
        assert_eq!(
            scan_all(b"\x1b]9;Claude needs your permission\x07"),
            [note("Claude needs your permission", None)]
        );
        assert_eq!(
            scan_all(b"\x1b]777;notify;Codex;Approve the edit?\x1b\\"),
            [note("Approve the edit?", Some("Codex"))]
        );
        assert_eq!(
            scan_all(b"\x1b]99;i=1:d=0;Waiting for input\x1b\\"),
            [note("Waiting for input", None)]
        );
        assert!(scan_all(b"\x1b]9;4;1;50\x07\x1b]99;e=1;V2FpdA==\x07").is_empty());
    }

    #[test]
    fn detects_fish_style_prompt_markers() {
        let input = b"\x1b]133;A;click_events=1\x1b\\$ \x1b]133;B\x1b\\";
        assert_eq!(
            scan_all(input),
            vec![Marker::PromptStart, Marker::InputStart]
        );
    }

    #[test]
    fn decodes_command_line_and_exit_code() {
        let input = b"\x1b]133;C;cmdline_url=cargo%20build\x07out\x1b]133;D;101\x07";
        assert_eq!(
            scan_all(input),
            vec![
                Marker::CommandStart {
                    command: Some("cargo build".into()),
                    key: None,
                },
                Marker::CommandEnd {
                    exit_code: Some(101),
                    key: None
                },
            ]
        );
    }

    #[test]
    fn reads_the_key_a_shell_plugin_adds_to_its_command() {
        let input = b"\x1b]133;C;cmdline_url=ls%3B%20pwd;perilune_key=0f9a\x07";
        assert_eq!(
            scan_all(input),
            vec![Marker::CommandStart {
                command: Some("ls; pwd".into()),
                key: Some("0f9a".into()),
            }]
        );
        let first = b"\x1b]133;C;perilune_key=0f9a;cmdline_url=ls\x07";
        assert_eq!(
            scan_all(first),
            vec![Marker::CommandStart {
                command: Some("ls".into()),
                key: Some("0f9a".into()),
            }],
            "in either order"
        );
    }

    #[test]
    fn decodes_working_directory() {
        let input = b"\x1b]7;file://mac.local/Users/me/My%20Code\x1b\\";
        assert_eq!(
            scan_all(input),
            vec![Marker::WorkingDirectory {
                host: "mac.local".into(),
                path: "/Users/me/My Code".into()
            }]
        );
    }

    #[test]
    fn a_shells_own_end_carries_its_key_and_older_ends_still_read() {
        let mut scanner = MarkerScanner::default();
        let found =
            scanner.scan(b"\x1b]133;D;2;perilune_key=0f9a\x07\x1b]133;D;1\x1b\\\x1b]133;D\x07");
        let ends: Vec<Marker> = found.into_iter().map(|(_, marker)| marker).collect();
        assert_eq!(
            ends,
            [
                Marker::CommandEnd {
                    exit_code: Some(2),
                    key: Some("0f9a".to_owned())
                },
                Marker::CommandEnd {
                    exit_code: Some(1),
                    key: None
                },
                Marker::CommandEnd {
                    exit_code: None,
                    key: None
                }
            ]
        );
    }

    #[test]
    fn markers_split_across_chunks_are_found() {
        let mut scanner = MarkerScanner::default();
        assert!(scanner.scan(b"text\x1b]13").is_empty());
        let found = scanner.scan(b"3;D;0\x1b\\more");
        assert_eq!(
            found,
            vec![(
                7,
                Marker::CommandEnd {
                    exit_code: Some(0),
                    key: None
                }
            )]
        );
    }

    #[test]
    fn offsets_point_past_each_marker() {
        let input = b"ab\x1b]133;A\x07cd";
        let found = MarkerScanner::default().scan(input);
        assert_eq!(found[0].0, 10);
        assert_eq!(&input[found[0].0..], b"cd");
    }

    #[test]
    fn unrelated_and_aborted_sequences_are_ignored() {
        assert!(scan_all(b"\x1b]0;title\x07\x1b[31m\x1b]133;A\x18").is_empty());
    }

    #[test]
    fn overlong_payload_is_dropped() {
        let mut input = b"\x1b]7;file:///".to_vec();
        input.extend(std::iter::repeat_n(b'a', MAX_OSC_LEN + 10));
        input.extend_from_slice(b"\x07");
        assert!(scan_all(&input).is_empty());
    }

    #[test]
    fn bad_percent_escapes_are_rejected() {
        assert!(scan_all(b"\x1b]7;file:///a%zz\x07").is_empty());
    }

    #[test]
    fn directories_with_control_characters_are_rejected() {
        assert!(scan_all(b"\x1b]7;file:///tmp/%1b%5d52;c;eA==\x07").is_empty());
    }
}
