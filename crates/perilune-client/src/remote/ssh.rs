//! The ssh command line a remote tab runs. Only the host and the user's own path to peri
//! vary; everything a session is asked for travels inside the link instead.

use std::path::{Path, PathBuf};

use perilune_config::{PeriPath, RemoteConfig};
use perilune_proto::HostAlias;

/// Keys and the agent only, so a host wanting a password fails instead of prompting; no
/// terminal, escape character, forwarded ports or local command, which would get in the
/// way of the bytes. An existing master connection is shared, but this ssh never becomes
/// one, since stopping it would cut the user's other sessions.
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
    "-o",
    "ControlMaster=no",
];

/// Where the user's own peri is, then PATH's, tried before asking a login shell.
const OWN: &str = "\"$HOME/.local/bin/peri\" \"$HOME/.cargo/bin/peri\" \"$(command -v peri)\"";
/// Folders other users may write to on some machines, so tried only after everything the
/// user set up has failed.
const SHARED: &str =
    "/opt/homebrew/bin/peri /usr/local/bin/peri /home/linuxbrew/.linuxbrew/bin/peri";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshSettings {
    program: PathBuf,
    peri: Option<PeriPath>,
    /// Not even an existing master connection is used, as after one refused a session.
    alone: bool,
}

impl SshSettings {
    pub fn new(config: &RemoteConfig, host: &HostAlias) -> Self {
        Self {
            program: config.ssh.clone(),
            peri: config.host(host).and_then(|host| host.peri.clone()),
            alone: false,
        }
    }

    /// These settings without the user's master connection, for a pane it refused.
    pub fn alone(&self) -> Self {
        Self {
            alone: true,
            ..self.clone()
        }
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Everything after the program: fixed options, `--`, the host and the remote command.
    pub fn arguments(&self, host: &HostAlias) -> Vec<String> {
        let mut arguments: Vec<String> =
            OPTIONS.iter().map(|option| (*option).to_owned()).collect();
        if self.alone {
            arguments.extend(["-o".to_owned(), "ControlPath=none".to_owned()]);
        }
        arguments.push("--".to_owned());
        arguments.push(host.as_str().to_owned());
        arguments.push(remote_command(self.peri.as_ref()));
        arguments
    }
}

/// Runs the first peri found as the proxy: the user's own path for the host, their home's,
/// PATH's, then the one their login shell's profile puts on PATH, and only then the shared
/// folders. The login shell writes to a file, so a job its profile leaves running cannot
/// hold the script, and its answer is tagged, so nothing else the profile prints is taken
/// for it; `timeout` bounds it where the host has one that works. csh and tcsh have no
/// `command -v`, so that lookup finds nothing there. The remote's login shell reads all
/// this, so it is one line with no `'`, `\` or `!`, which bash, zsh, fish and tcsh all
/// leave alone inside single quotes.
fn remote_command(peri: Option<&PeriPath>) -> String {
    let first = peri.map_or_else(String::new, |path| match path.as_str().strip_prefix("~/") {
        Some(rest) => format!("\"$HOME/{rest}\" "),
        None => format!("{path} "),
    });
    let run = "if [ -f \"$p\" ] && [ -x \"$p\" ]; then exec \"$p\" proxy; fi";
    format!(
        "sh -c 'for p in {first}{OWN}; do {run}; done; \
         p=; if t=\"$(mktemp)\"; then w=; if timeout 1 true >/dev/null 2>&1; then w=\"timeout 10\"; fi; \
         $w \"${{SHELL:-sh}}\" -lc \"printf perilune-path:; command -v peri\" </dev/null >\"$t\" 2>/dev/null; \
         p=\"$(sed -n \"s/.*perilune-path://p\" \"$t\" | tail -n1)\"; rm -f \"$t\"; fi; \
         {run}; for p in {SHARED}; do {run}; done; \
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
            alone: false,
        }
    }

    #[test]
    fn the_command_line_is_fixed_options_then_the_host_then_the_script() {
        let host: HostAlias = "me@devbox".parse().unwrap();
        let arguments = settings(None).arguments(&host);
        assert_eq!(
            arguments[..19],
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
                "-o",
                "ControlMaster=no",
                "--",
                "me@devbox",
            ]
        );
        assert_eq!(arguments.len(), 20);
        assert!(arguments[19].starts_with("sh -c 'for p in \"$HOME/.local/bin/peri\" "));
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

    /// Runs the remote command as each login shell here would, with peri found only by
    /// asking `$SHELL` for a login PATH, then with no peri anywhere.
    #[test]
    fn the_script_finds_peri_through_a_login_shell_and_says_when_it_cannot() {
        let usual = SHARED.split(' ');
        if usual.clone().any(|path| Path::new(path).exists()) {
            eprintln!("skipping: peri is installed where the script looks first");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let script = |path: &Path, body: &str| {
            std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::set_permissions(path, mode).unwrap();
        };
        std::fs::create_dir_all(root.join("hidden")).unwrap();
        script(&root.join("hidden/peri"), "echo \"ran $1\"");
        let peri = root.join("hidden/peri");
        // Each stands in for `$SHELL -lc "printf perilune-path:; command -v peri"`.
        script(
            &root.join("login"),
            &format!(
                "echo motd >&2; echo welcome; printf perilune-path:; echo {}",
                peri.display()
            ),
        );
        script(&root.join("nologin"), "echo welcome; printf perilune-path:");
        // A profile that prints a path of its own, a line with no end before the answer,
        // and more after it.
        script(
            &root.join("chatty"),
            &format!(
                "echo /bin/sh; printf Welcome; printf perilune-path:; echo {}; echo bye",
                peri.display()
            ),
        );
        // A profile that starts a job holding its output, which must not hold the lookup.
        script(
            &root.join("daemon"),
            &format!(
                "(sleep 6 &); printf perilune-path:; echo {}",
                peri.display()
            ),
        );
        let command = remote_command(None);
        let shells = [
            "/bin/sh",
            "/bin/bash",
            "/bin/zsh",
            "/bin/tcsh",
            "/opt/homebrew/bin/fish",
            "/usr/bin/fish",
        ];
        for shell in shells.into_iter().filter(|shell| Path::new(shell).exists()) {
            let run = |login: &str| {
                std::process::Command::new(shell)
                    .arg("-c")
                    .arg(&command)
                    .env_clear()
                    .env("HOME", root)
                    .env("PATH", "/usr/bin:/bin")
                    .env("SHELL", root.join(login))
                    .output()
                    .unwrap()
            };
            let found = run("login");
            assert_eq!(
                String::from_utf8_lossy(&found.stdout),
                "ran proxy\n",
                "{shell}"
            );
            let chatty = run("chatty");
            assert_eq!(
                String::from_utf8_lossy(&chatty.stdout),
                "ran proxy\n",
                "{shell}"
            );
            let started = std::time::Instant::now();
            let daemon = run("daemon");
            assert_eq!(
                String::from_utf8_lossy(&daemon.stdout),
                "ran proxy\n",
                "{shell}"
            );
            assert!(
                started.elapsed() < std::time::Duration::from_secs(4),
                "{shell}: a job the profile left running held the lookup"
            );
            let missing = run("nologin");
            assert_eq!(missing.status.code(), Some(127), "{shell}");
            let said = String::from_utf8_lossy(&missing.stderr);
            assert!(said.starts_with("perilune-missing "), "{shell}: {said}");
        }
    }

    #[test]
    fn shared_folders_are_tried_only_after_the_user_s_own_and_path() {
        let command = remote_command(None);
        let at = |needle: &str| command.find(needle).unwrap();
        assert!(at("$HOME/.local/bin/peri") < at("$(command -v peri)"));
        assert!(at("$(command -v peri)") < at("-lc"));
        assert!(at("-lc") < at("/opt/homebrew/bin/peri"));
        assert!(at("/home/linuxbrew/.linuxbrew/bin/peri") < at("perilune-missing"));
    }

    #[test]
    fn a_pane_a_master_refused_goes_without_one() {
        let host: HostAlias = "devbox".parse().unwrap();
        let shared = settings(None).arguments(&host);
        let alone = settings(None).alone().arguments(&host);
        let dash = alone.iter().position(|argument| argument == "--").unwrap();
        assert_eq!(alone[dash - 2..dash], ["-o", "ControlPath=none"]);
        assert_eq!(alone.len(), shared.len() + 2);
        assert!(
            !shared
                .iter()
                .any(|argument| argument.contains("ControlPath"))
        );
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
