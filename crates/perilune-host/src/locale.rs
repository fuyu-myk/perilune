//! A UTF-8 locale for shells started without one. Opened from the Finder or the Dock, the
//! app inherits no `LANG`, and with no locale tmux draws other scripts as underscores and
//! `ls` and `less` show them as escapes. Terminal.app and iTerm2 set it for the same reason.

use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Where macOS keeps the locales `setlocale` takes.
pub const LOCALES: &str = "/usr/share/locale";
const FALLBACK: &str = "en_US.UTF-8";
const NAMING: [&str; 3] = ["LC_ALL", "LC_CTYPE", "LANG"];
/// Far longer than `defaults` takes, and short enough that a stuck preferences daemon
/// does not hold up the shell.
const ASK_TIMEOUT: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(5);

/// The `LANG` a shell is given when nothing in `env` names a locale: the system's, such
/// as `en_US@rg=sgzzzz`, as `en_US.UTF-8` when macOS has it, else US English.
pub fn lang_for_shell(
    env: impl Fn(&str) -> Option<OsString>,
    locales: &Path,
    system: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if NAMING
        .iter()
        .any(|key| env(key).is_some_and(|value| !value.is_empty()))
    {
        return None;
    }
    let lang = system()
        .as_deref()
        .and_then(|locale| locale.split('@').next())
        .filter(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
        .map(|name| format!("{}.UTF-8", without_script(name)))
        .filter(|lang| locales.join(lang).is_dir());
    Some(lang.unwrap_or_else(|| FALLBACK.to_owned()))
}

/// `zh-Hans_CN` as `zh_CN`, since macOS names its locales without a script.
fn without_script(name: &str) -> String {
    match name.split_once('_') {
        Some((language, region)) => {
            let language = language.split_once('-').map_or(language, |(base, _)| base);
            format!("{language}_{region}")
        }
        None => name.to_owned(),
    }
}

/// The locale chosen in System Settings, from the global `AppleLocale` preference.
pub fn system_locale() -> Option<String> {
    let mut command = Command::new("/usr/bin/defaults");
    command.args(["read", "-g", "AppleLocale"]);
    answer_within(command, ASK_TIMEOUT)
}

/// What `command` prints, if it succeeds within `timeout`; past that it is stopped.
fn answer_within(mut command: Command, timeout: Duration) -> Option<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .inspect_err(|err| eprintln!("perilune-host: could not read the system locale: {err}"))
        .ok()?;
    let asked = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if asked.elapsed() < timeout => thread::sleep(POLL),
            Ok(None) => {
                eprintln!("perilune-host: the system locale took too long to read");
                stop(&mut child);
                return None;
            }
            Err(err) => {
                eprintln!("perilune-host: could not read the system locale: {err}");
                stop(&mut child);
                return None;
            }
        }
    };
    let mut answer = String::new();
    child.stdout.take()?.read_to_string(&mut answer).ok()?;
    status.success().then(|| answer.trim().to_owned())
}

fn stop(child: &mut Child) {
    if let Err(err) = child.kill().and_then(|()| child.wait().map(drop)) {
        eprintln!("perilune-host: could not stop reading the system locale: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locales(names: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for name in names {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        dir
    }

    fn unset(_: &str) -> Option<OsString> {
        None
    }

    #[test]
    fn a_locale_already_named_is_left_alone() {
        let dir = locales(&["en_US.UTF-8"]);
        for key in NAMING {
            let env = |asked: &str| (asked == key).then(|| OsString::from("fr_FR.UTF-8"));
            assert_eq!(
                lang_for_shell(env, dir.path(), || Some("en_US".into())),
                None
            );
        }
        let empty = |asked: &str| (asked == "LANG").then(OsString::new);
        assert_eq!(
            lang_for_shell(empty, dir.path(), || Some("en_US".into())),
            Some("en_US.UTF-8".into())
        );
    }

    #[test]
    fn the_systems_locale_is_given_when_macos_has_it() {
        let dir = locales(&["en_US.UTF-8", "ja_JP.UTF-8", "zh_CN.UTF-8"]);
        assert_eq!(
            lang_for_shell(unset, dir.path(), || Some("zh-Hans_CN".into())),
            Some("zh_CN.UTF-8".into())
        );
        assert_eq!(
            lang_for_shell(unset, dir.path(), || Some("en_US@rg=sgzzzz".into())),
            Some("en_US.UTF-8".into())
        );
        assert_eq!(
            lang_for_shell(unset, dir.path(), || Some("ja_JP".into())),
            Some("ja_JP.UTF-8".into())
        );
    }

    #[test]
    fn a_locale_macos_lacks_or_none_at_all_falls_back_to_us_english() {
        let dir = locales(&["en_US.UTF-8", "x"]);
        for system in [Some("zh-Hans_CN"), Some("../x"), Some(""), None] {
            assert_eq!(
                lang_for_shell(unset, dir.path(), || system.map(String::from)),
                Some(FALLBACK.into()),
                "{system:?}"
            );
        }
    }

    #[test]
    fn an_answer_is_read_and_a_stuck_one_given_up() {
        let mut echo = Command::new("/bin/echo");
        echo.arg("en_GB@rg=sgzzzz");
        assert_eq!(
            answer_within(echo, Duration::from_secs(5)).as_deref(),
            Some("en_GB@rg=sgzzzz")
        );
        let mut sleep = Command::new("/bin/sleep");
        sleep.arg("5");
        let asked = Instant::now();
        assert_eq!(answer_within(sleep, Duration::from_millis(100)), None);
        assert!(asked.elapsed() < Duration::from_secs(2));
        assert_eq!(
            answer_within(Command::new("/usr/bin/false"), Duration::from_secs(5)),
            None
        );
    }
}
