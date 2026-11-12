//! The far side of a fake ssh, set as `remote.ssh`, which runs on this machine with a home
//! and runtime directory of its own.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use perilune_client::{Connection, SshSettings, live_sessions};
use perilune_config::{Config, Paths};
use perilune_proto::{
    AttachRequest, HostAlias, OwnerToken, PROXY_MAGIC, ProxyHello, ProxyRequest, RemoteSpawn,
    SessionId, WinSize, encode,
};

use crate::support::{CELL_HEIGHT, CELL_WIDTH, COLUMNS, ROWS, VirtualTerminal, peri_built};

/// Skips options up to `--`, notes the command line and its own pid, then runs the
/// remote command as a login shell would, in the far side's environment alone. `auth`
/// refuses the keys, `noperi` has no peri, `old` has a peri from before this protocol and
/// `junk` prints a lot before the proxy starts.
const FAKE_SSH: &str = r#"#!/bin/sh
for a in "$@"; do printf '[%s]' "$a"; done >> "$R/argv"
echo >> "$R/argv"
echo $$ > "$R/ssh.pid"
while [ $# -gt 0 ] && [ "$1" != "--" ]; do shift; done
shift
host=$1
cmd=$2
path="$BIN:/usr/bin:/bin"
case $host in
auth)
    echo "me@auth: Permission denied (publickey,password)." >&2
    exit 255
    ;;
noperi) path=/usr/bin:/bin ;;
old) path="$R/old:/usr/bin:/bin" ;;
esac
if [ "$host" = junk ]; then
    i=0
    while [ $i -lt 300 ]; do
        echo "Last login: a motd line that goes on for a while, number $i"
        i=$((i + 1))
    done
    printf 'not quite \000PERIPX the greeting\n'
fi
exec env -i HOME="$R/home" PERILUNE_RUNTIME_DIR="$R/run" PATH="$path" \
    sh -c "exec $cmd"
"#;

/// The far side of a fake ssh, whose sessions are ended when it goes.
pub struct Remote {
    pub root: tempfile::TempDir,
    config: Config,
}

impl Remote {
    pub fn new() -> Option<Self> {
        if !peri_built("remote") {
            return None;
        }
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("home")).unwrap();
        let bin = Path::new(env!("CARGO_BIN_EXE_perilune-host"))
            .parent()
            .unwrap();
        let script = format!(
            "{}\n",
            FAKE_SSH
                .replacen(
                    "#!/bin/sh\n",
                    &format!(
                        "#!/bin/sh\nR='{}'\nBIN='{}'\n",
                        root.path().display(),
                        bin.display()
                    ),
                    1
                )
                .trim_end()
        );
        let ssh = root.path().join("ssh");
        std::fs::write(&ssh, script).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = Config::parse(
            &format!("[remote]\nssh = {:?}\n", ssh.display().to_string()),
            Path::new("config.toml"),
        )
        .unwrap();
        Some(Self { root, config })
    }

    /// Where the far side keeps its files, as `peri proxy` there finds them.
    pub fn paths(&self) -> Paths {
        let base = self.root.path().to_path_buf();
        Paths::from_lookup(|key| match key {
            "HOME" => Some(base.join("home")),
            "PERILUNE_RUNTIME_DIR" => Some(base.join("run")),
            _ => None,
        })
        .unwrap()
    }

    pub fn connect(
        &self,
        host: &str,
        request: ProxyRequest,
    ) -> perilune_client::Result<(Connection, ProxyHello)> {
        let host: HostAlias = host.parse().unwrap();
        let settings = SshSettings::new(&self.config.remote, &host);
        Connection::remote(&settings, &host, request)
    }

    pub fn attach(&self, host: &str, request: ProxyRequest) -> (VirtualTerminal, SessionId) {
        let (connection, hello) = self.connect(host, request).unwrap();
        let id = connection.info().id;
        let (sender, receiver) = connection
            .attach(AttachRequest {
                size: size(),
                env: hello.env,
                replay_scrollback: false,
                role: Some(perilune_proto::AttachRole::Owner),
            })
            .unwrap();
        (
            VirtualTerminal::over(&self.paths(), id, sender, receiver),
            id,
        )
    }

    /// Attaches session `id` over ssh as `owner`, taking it from whoever has it if `take`.
    pub fn attach_as(
        &self,
        id: SessionId,
        owner: OwnerToken,
        take: bool,
    ) -> perilune_client::Result<VirtualTerminal> {
        let request = ProxyRequest::Attach { id, or_spawn: None };
        let (connection, hello) = self.connect("devbox", request)?;
        let request = AttachRequest {
            size: size(),
            env: hello.env,
            replay_scrollback: false,
            role: Some(perilune_proto::AttachRole::Owner),
        };
        let (sender, receiver) = connection.attach_as(request, owner, take)?;
        Ok(VirtualTerminal::over(&self.paths(), id, sender, receiver))
    }

    /// Each command line the fake ssh was run with, one per run.
    pub fn command_lines(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join("argv"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Gives `old` a peri that greets with protocol 0, as one from before this would.
    pub fn install_old_peri(&self) {
        let old = self.root.path().join("old");
        std::fs::create_dir_all(&old).unwrap();
        let hello = self.root.path().join("old-hello");
        let mut greeting = PROXY_MAGIC.to_vec();
        greeting.extend(encode(&("0.0.9", 0u16, 1u16)).unwrap());
        std::fs::write(&hello, greeting).unwrap();
        let peri = old.join("peri");
        std::fs::write(&peri, format!("#!/bin/sh\ncat '{}'\n", hello.display())).unwrap();
        std::fs::set_permissions(&peri, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn ssh_pid(&self) -> i32 {
        std::fs::read_to_string(self.root.path().join("ssh.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }
}

/// Sessions outlive their clients by design, so a test must end its own.
impl Drop for Remote {
    fn drop(&mut self) {
        let paths = self.paths();
        for info in live_sessions(&paths).unwrap_or_default() {
            if let Ok(connection) = Connection::open(&paths, info.id) {
                connection.kill().ok();
            }
        }
    }
}

pub fn size() -> WinSize {
    WinSize {
        cols: COLUMNS,
        rows: ROWS,
        pixel_width: COLUMNS * CELL_WIDTH,
        pixel_height: ROWS * CELL_HEIGHT,
    }
}

pub fn spawn() -> RemoteSpawn {
    RemoteSpawn {
        cwd: None,
        name: None,
        typed_command: None,
        size: size(),
        scrollback: 1000,
        colors: None,
    }
}

pub fn wait_for_prompt(terminal: &mut VirtualTerminal) {
    terminal.wait_until("the shell to start", |screen| !screen.trim().is_empty());
}
