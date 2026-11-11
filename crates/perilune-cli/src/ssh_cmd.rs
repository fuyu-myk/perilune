//! `peri ssh HOST`: asks the Perilune showing this pane for a tab whose session runs on
//! HOST. The request carries the session's mark key, so Perilune can tell it from output
//! that only copies its form.

use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use perilune_client::Connection;
use perilune_config::Paths;
use perilune_proto::{HostAlias, MarkKey};

use crate::sessions::current_session;

pub fn run(paths: &Paths, host: &str) -> Result<ExitCode> {
    let host: HostAlias = host
        .parse()
        .with_context(|| format!("{host:?} is not a host to open a tab on"))?;
    let key = request_key(paths, "peri ssh")?;
    let mut out = io::stdout();
    out.write_all(marker(&key, &host).as_bytes())
        .and_then(|()| out.flush())
        .context("could not ask Perilune for the tab")?;
    Ok(ExitCode::SUCCESS)
}

/// The key of this pane's session, for `command` to vouch for what it asks the Perilune
/// showing the pane, refused where that Perilune could not be this machine's.
pub(crate) fn request_key(paths: &Paths, command: &str) -> Result<MarkKey> {
    let has = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if let Some(why) = refusal(command, crate::announce::in_perilune(), has) {
        bail!(why);
    }
    // The request carries the session's key, which a file or pipe would keep where other
    // output could later copy it.
    if !io::stdout().is_terminal() {
        bail!("{command} writes its request to the terminal, so its output cannot be redirected");
    }
    let id = current_session().context("this shell is not in a Perilune session")?;
    Connection::open(paths, id)
        .and_then(|mut connection| connection.mark_key())
        .context("could not ask this session for its key")?
        .context("this session has no mark key, so Perilune would not trust the request")
}

/// Why `command` cannot ask from here, given which variables are set. A shell reached
/// over ssh shows in another machine's Perilune, if any, which is not to connect anywhere
/// for it.
fn refusal(command: &str, in_perilune: bool, has: impl Fn(&str) -> bool) -> Option<String> {
    if has("SSH_CONNECTION") || has("SSH_CLIENT") || has("SSH_TTY") {
        return Some(format!(
            "this shell was reached over ssh, and {command} asks Perilune only from a pane \
             on the machine Perilune runs on; if it was not, run `unset SSH_CONNECTION \
             SSH_CLIENT SSH_TTY` and try again"
        ));
    }
    if !in_perilune || !has("PERILUNE_SESSION") {
        return Some(format!(
            "{command} asks Perilune for tabs, so run it in a Perilune pane"
        ));
    }
    None
}

fn marker(key: &MarkKey, host: &HostAlias) -> String {
    format!("\x1b]5379;ssh;{};{host}\x1b\\", key.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_is_a_keyed_marker_naming_the_host() {
        let key: MarkKey = "0123456789abcdef0123456789abcdef".parse().unwrap();
        let host: HostAlias = "me@devbox".parse().unwrap();
        assert_eq!(
            marker(&key, &host),
            "\x1b]5379;ssh;0123456789abcdef0123456789abcdef;me@devbox\x1b\\"
        );
    }

    #[test]
    fn a_shell_reached_over_ssh_or_outside_perilune_is_refused() {
        let set = |names: &'static [&'static str]| move |name: &str| names.contains(&name);
        assert_eq!(refusal("peri ssh", true, set(&["PERILUNE_SESSION"])), None);
        for over_ssh in ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"] {
            let names: &'static [&'static str] = match over_ssh {
                "SSH_CONNECTION" => &["PERILUNE_SESSION", "SSH_CONNECTION"],
                "SSH_CLIENT" => &["PERILUNE_SESSION", "SSH_CLIENT"],
                _ => &["PERILUNE_SESSION", "SSH_TTY"],
            };
            let why = refusal("peri ssh", true, set(names)).unwrap();
            assert!(why.contains("reached over ssh"), "{over_ssh}: {why}");
        }
        let outside = "peri layout asks Perilune for tabs, so run it in a Perilune pane";
        let refused = |in_perilune, names| refusal("peri layout", in_perilune, set(names));
        assert_eq!(
            refused(false, &["PERILUNE_SESSION"]).as_deref(),
            Some(outside)
        );
        assert_eq!(refused(true, &[]).as_deref(), Some(outside));
    }

    #[test]
    fn a_hostile_host_is_refused_before_anything_is_asked() {
        let paths =
            Paths::from_lookup(|key| (key == "HOME").then(|| "/nonexistent".into())).unwrap();
        for host in ["-oProxyCommand=sh", "a;b", "dev\x1bbox", ""] {
            let err = run(&paths, host).unwrap_err().to_string();
            assert!(err.contains("is not a host"), "{host:?}: {err}");
        }
    }
}
