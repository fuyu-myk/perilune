//! The ssh command line a remote tab runs. Only the host and the user's own path to peri
//! vary; everything a session is asked for travels inside the link instead.

use std::path::{Path, PathBuf};

use perilune_config::{PeriPath, RemoteConfig};
use perilune_proto::HostAlias;

/// Keys and the agent only, so a host wanting a password fails instead of prompting; no
/// terminal, escape character, forwarded ports or local command, which would get in the
/// way of the bytes.
const OPTIONS: &[&str] = &[
    "-T",
    "-e",
    "none",
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=15",
    "-o",
    "ServerAliveInterval=15",
    "-o",
    "ServerAliveCountMax=3",
    "-o",
    "ClearAllForwardings=yes",
    "-o",
    "PermitLocalCommand=no",
];

/// Where peri usually is, when the remote's PATH for commands run over ssh lacks it.
const SEARCH: &str = concat!(
    "\"$HOME/.local/bin/peri\" \"$HOME/.cargo/bin/peri\" /opt/homebrew/bin/peri ",
    "/usr/local/bin/peri /home/linuxbrew/.linuxbrew/bin/peri \"$(command -v peri)\"",
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshSettings {
    program: PathBuf,
    peri: Option<PeriPath>,
}

impl SshSettings {
    pub fn new(config: &RemoteConfig, host: &HostAlias) -> Self {
        Self {
            program: config.ssh.clone(),
            peri: config.host(host).and_then(|host| host.peri.clone()),
        }
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Everything after the program: fixed options, `--`, the host and the remote command.
    pub fn arguments(&self, host: &HostAlias) -> Vec<String> {
        let mut arguments: Vec<String> =
            OPTIONS.iter().map(|option| (*option).to_owned()).collect();
        arguments.push("--".to_owned());
        arguments.push(host.as_str().to_owned());
        arguments.push(remote_command(self.peri.as_ref()));
        arguments
    }
}

/// Runs the first peri found as the proxy. The remote's login shell reads this, so it is
/// one line with no `'`, `\` or `!`, which bash, zsh, fish and tcsh all leave alone inside
/// single quotes.
fn remote_command(peri: Option<&PeriPath>) -> String {
    let first = peri.map_or_else(String::new, |path| match path.as_str().strip_prefix("~/") {
        Some(rest) => format!("\"$HOME/{rest}\" "),
        None => format!("{path} "),
    });
    format!(
        "sh -c 'for p in {first}{SEARCH}; do if [ -f \"$p\" ] && [ -x \"$p\" ]; then \
         exec \"$p\" proxy; fi; done; \
         echo \"perilune-missing $(uname -s) $(uname -m)\" >&2; exit 127'"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(peri: Option<&str>) -> SshSettings {
        SshSettings {
            program: PathBuf::from("/usr/bin/ssh"),
            peri: peri.map(|path| path.parse().unwrap()),
        }
    }

    #[test]
    fn the_command_line_is_fixed_options_then_the_host_then_the_script() {
        let host: HostAlias = "me@devbox".parse().unwrap();
        let arguments = settings(None).arguments(&host);
        assert_eq!(
            arguments[..17],
            [
                "-T",
                "-e",
                "none",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=15",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "ClearAllForwardings=yes",
                "-o",
                "PermitLocalCommand=no",
                "--",
                "me@devbox",
            ]
        );
        assert_eq!(arguments.len(), 18);
        assert!(arguments[17].starts_with("sh -c 'for p in \"$HOME/.local/bin/peri\" "));
        assert!(
            !arguments
                .iter()
                .any(|argument| argument.contains("StrictHostKeyChecking"))
        );
    }

    #[test]
    fn the_script_survives_any_login_shell_inside_single_quotes() {
        for peri in [None, Some("~/apps/peri"), Some("/opt/p+q/peri")] {
            let command = remote_command(settings(peri).peri.as_ref());
            let script = command
                .strip_prefix("sh -c '")
                .and_then(|rest| rest.strip_suffix('\''))
                .unwrap();
            for forbidden in ['\'', '\\', '!', '\n', '\r', '`'] {
                assert!(!script.contains(forbidden), "{forbidden:?} in {script}");
            }
            assert!(script.ends_with("exit 127"), "{script}");
        }
    }

    #[test]
    fn the_user_s_own_peri_is_tried_first() {
        let home = remote_command(settings(Some("~/apps/peri")).peri.as_ref());
        assert!(home.starts_with("sh -c 'for p in \"$HOME/apps/peri\" \"$HOME/.local/bin/peri\""));
        let absolute = remote_command(settings(Some("/opt/peri/peri")).peri.as_ref());
        assert!(absolute.starts_with("sh -c 'for p in /opt/peri/peri \"$HOME/.local/bin/peri\""));
    }

    #[test]
    fn settings_come_from_the_config_by_host() {
        let config: perilune_config::Config = perilune_config::Config::parse(
            "[remote]\nssh = \"/opt/homebrew/bin/ssh\"\n[remote.hosts.devbox]\nperi = \"/x/peri\"\n",
            Path::new("config.toml"),
        )
        .unwrap();
        let devbox = SshSettings::new(&config.remote, &"me@devbox".parse().unwrap());
        assert_eq!(devbox.program(), Path::new("/opt/homebrew/bin/ssh"));
        assert_eq!(devbox.peri.as_ref().map(PeriPath::as_str), Some("/x/peri"));
        let other = SshSettings::new(&config.remote, &"other".parse().unwrap());
        assert_eq!(other.peri, None);
    }
}
