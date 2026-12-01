//! Whether a newer Perilune is out, from GitHub's latest release.

use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// GitHub's newest release that is neither a draft nor a prerelease.
pub const LATEST_API: &str = "https://api.github.com/repos/fuyu-myk/perilune/releases/latest";
/// The page a notice's button opens.
pub const RELEASE_PAGE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest");
/// How long an automatic check waits after the last one.
pub const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// The system's curl, so neither PATH nor a new dependency decides what fetches.
pub const CURL: &str = "/usr/bin/curl";

const STATE_FILE: &str = "update-check.json";
const MAX_BODY: u64 = 1_048_576;
const MAX_BODY_BYTES: &str = "1048576";
const MAX_SECONDS: &str = "15";
const MAX_ERROR_CHARS: usize = 160;
const MAX_TAG_CHARS: usize = 40;

/// A release version, major.minor.patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u64; 3]);

impl Version {
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("the crate's version is major.minor.patch")
    }

    /// Reads `1.2.3` or `v1.2.3`; anything else, such as a prerelease, is not one.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
        let mut numbers = [0; 3];
        for number in &mut numbers {
            let part = parts.next()?;
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            *number = part.parse().ok()?;
        }
        parts.next().is_none().then_some(Self(numbers))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// The version GitHub names as the latest release.
pub fn parse_latest(body: &[u8]) -> Result<Version, String> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
    }
    let release: Release = serde_json::from_slice(body)
        .map_err(|err| format!("GitHub's answer could not be read: {err}"))?;
    Version::parse(&release.tag_name).ok_or_else(|| {
        format!(
            "the latest release's tag {} is not a version",
            one_line(&release.tag_name, MAX_TAG_CHARS)
        )
    })
}

/// When the last check ran and which version a notice last told of.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckState {
    /// Seconds since the epoch.
    pub last_checked: Option<u64>,
    pub announced: Option<String>,
}

impl CheckState {
    /// A missing or unreadable file means no check has run yet.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(STATE_FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Self::default(),
            Err(err) => {
                eprintln!("perilune: reading {} failed: {err}", path.display());
                return Self::default();
            }
        };
        serde_json::from_slice(&bytes)
            .inspect_err(|err| eprintln!("perilune: {} is unreadable: {err}", path.display()))
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let temp = dir.join(format!(".{STATE_FILE}.{}", std::process::id()));
        fs::write(&temp, serde_json::to_vec(self).map_err(io::Error::other)?)?;
        fs::rename(&temp, dir.join(STATE_FILE))
    }

    /// A day after the last check, or at once if the clock has gone back past it.
    pub fn is_due(&self, now: u64) -> bool {
        self.last_checked
            .is_none_or(|last| last > now || now - last >= CHECK_EVERY.as_secs())
    }

    /// Each newer version is told of once.
    pub fn worth_announcing(&self, latest: Version, current: Version) -> bool {
        latest > current
            && self
                .announced
                .as_deref()
                .and_then(Version::parse)
                .is_none_or(|told| latest > told)
    }
}

/// Asks GitHub through `curl` for the latest release.
pub fn check(curl: &Path) -> Result<Version, String> {
    parse_latest(&fetch(curl)?)
}

fn fetch(curl: &Path) -> Result<Vec<u8>, String> {
    let mut child = Command::new(curl)
        .args([
            // Before anything else, so a ~/.curlrc changes nothing.
            "--disable",
            "--silent",
            "--show-error",
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-time",
            MAX_SECONDS,
            "--max-filesize",
            MAX_BODY_BYTES,
            "--header",
            "Accept: application/vnd.github+json",
            "--user-agent",
            concat!("Perilune/", env!("CARGO_PKG_VERSION")),
            LATEST_API,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("could not run {}: {err}", curl.display()))?;
    // Before curl 8.4, --max-filesize does nothing when no length is sent, so the cap is
    // kept here as well.
    let mut body = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("stdout is piped")
        .take(MAX_BODY + 1)
        .read_to_end(&mut body);
    if body.len() as u64 > MAX_BODY {
        if let Err(err) = child.kill().and_then(|()| child.wait().map(drop)) {
            eprintln!("perilune: stopping curl failed: {err}");
        }
        return Err(format!("GitHub's answer was over {MAX_BODY} bytes"));
    }
    let output = child
        .wait_with_output()
        .map_err(|err| format!("curl did not finish: {err}"))?;
    read.map_err(|err| format!("reading curl's answer failed: {err}"))?;
    if output.status.success() {
        return Ok(body);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map_or_else(
            || format!("curl {}", output.status),
            |line| one_line(line, MAX_ERROR_CHARS),
        ))
}

/// Text from outside, without control characters and cut to `max` characters.
fn one_line(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::process::Stdio;

    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    /// A child process writes it, so no test thread forking meanwhile holds it open for
    /// writing as it runs (ETXTBSY).
    fn write_script(path: &Path, text: &str) {
        let mut writer = Command::new("/bin/sh")
            .arg("-c")
            .arg("cat > \"$0\" && chmod 755 \"$0\"")
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = writer.stdin.take().unwrap();
        stdin.write_all(text.as_bytes()).unwrap();
        drop(stdin);
        assert!(writer.wait().unwrap().success());
    }

    #[test]
    fn versions_read_with_or_without_a_v() {
        assert_eq!(version("v0.1.6"), version("0.1.6"));
        assert_eq!(version("v1.20.3").to_string(), "1.20.3");
        for bad in [
            "",
            "v",
            "0.1",
            "0.1.6.1",
            "0.1.6-beta.1",
            "v0.x.1",
            " 0.1.6",
            "-1.0.0",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(version("0.1.10") > version("0.1.9"));
        assert!(version("1.0.0") > version("0.99.99"));
        assert!(version("0.2.0") > version("0.1.5"));
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn the_latest_release_is_read_from_its_tag() {
        let body = br#"{"tag_name":"v0.1.6","name":"v0.1.6","draft":false,"assets":[]}"#;
        assert_eq!(parse_latest(body), Ok(version("0.1.6")));
        assert!(parse_latest(b"not json").is_err());
        assert!(parse_latest(br#"{"name":"v0.1.6"}"#).is_err());
        let odd = parse_latest(br#"{"tag_name":"nightly\u001b[31m"}"#).unwrap_err();
        assert!(odd.contains("nightly"), "{odd}");
        assert!(!odd.contains('\u{1b}'), "{odd}");
    }

    #[test]
    fn a_check_is_due_a_day_after_the_last() {
        let day = CHECK_EVERY.as_secs();
        let now = 10 * day;
        assert!(CheckState::default().is_due(now));
        let checked = |at| CheckState {
            last_checked: Some(at),
            announced: None,
        };
        assert!(!checked(now - day + 60).is_due(now));
        assert!(checked(now - day).is_due(now));
        assert!(checked(now + 3600).is_due(now));
    }

    #[test]
    fn each_newer_version_is_announced_once() {
        let current = version("0.1.5");
        let mut state = CheckState::default();
        assert!(state.worth_announcing(version("0.1.6"), current));
        assert!(!state.worth_announcing(version("0.1.5"), current));
        assert!(!state.worth_announcing(version("0.1.4"), current));
        state.announced = Some("0.1.6".into());
        assert!(!state.worth_announcing(version("0.1.6"), current));
        assert!(state.worth_announcing(version("0.1.7"), current));
    }

    #[test]
    fn the_state_survives_a_restart_and_junk_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(CheckState::load(dir.path()), CheckState::default());
        let state = CheckState {
            last_checked: Some(42),
            announced: Some("0.1.6".into()),
        };
        state.save(dir.path()).unwrap();
        assert_eq!(CheckState::load(dir.path()), state);
        fs::write(dir.path().join(STATE_FILE), "{ not json").unwrap();
        assert_eq!(CheckState::load(dir.path()), CheckState::default());
    }

    #[test]
    fn curl_is_asked_for_the_latest_release_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let curl = dir.path().join("curl");
        write_script(
            &curl,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args\"\nprintf '{\"tag_name\":\"v9.8.7\"}'\n",
        );
        assert_eq!(check(&curl), Ok(version("9.8.7")));
        let args = fs::read_to_string(dir.path().join("args")).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(args.first(), Some(&"--disable"), "{args:?}");
        assert_eq!(args.last(), Some(&LATEST_API), "{args:?}");
        assert!(args.contains(&"=https"), "{args:?}");
        assert!(args.contains(&MAX_BODY.to_string().as_str()), "{args:?}");
        assert!(
            args.contains(&concat!("Perilune/", env!("CARGO_PKG_VERSION"))),
            "{args:?}"
        );
    }

    #[test]
    fn a_failed_fetch_says_why_in_one_line() {
        let dir = tempfile::tempdir().unwrap();
        let curl = dir.path().join("curl");
        write_script(
            &curl,
            "#!/bin/sh\nprintf '\\ncurl: (22) The requested URL returned error: 404\\nmore\\n' >&2\nexit 22\n",
        );
        assert_eq!(
            check(&curl),
            Err("curl: (22) The requested URL returned error: 404".to_owned())
        );
        let missing = check(&dir.path().join("nowhere")).unwrap_err();
        assert!(missing.contains("nowhere"), "{missing}");
    }

    #[test]
    fn an_answer_too_large_is_refused_whatever_curl_does() {
        let dir = tempfile::tempdir().unwrap();
        let curl = dir.path().join("curl");
        write_script(&curl, "#!/bin/sh\nhead -c 2000000 /dev/zero\n");
        let err = check(&curl).unwrap_err();
        assert!(err.contains("over 1048576 bytes"), "{err}");
    }

    #[test]
    fn the_release_page_is_this_repository_s() {
        let repository = env!("CARGO_PKG_REPOSITORY");
        let name = repository.strip_prefix("https://github.com/").unwrap();
        assert_eq!(
            LATEST_API,
            format!("https://api.github.com/repos/{name}/releases/latest")
        );
        assert_eq!(RELEASE_PAGE, format!("{repository}/releases/latest"));
    }
}
