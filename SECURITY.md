# Threat model

Perilune's rule is that nothing you did not type and did not approve runs code: not a repository, a paste, a directory, a plugin or a program's escape sequences. Every interactive check stays out of scripts, so automation is never blocked by a prompt.

## Assets

- Running sessions and everything they can reach as your user.
- Your clipboard, keychain secrets and command history.
- The integrity of what the terminal shows you.

## Trust boundaries and defenses

| Boundary | Threat | Defense |
| --- | --- | --- |
| Session sockets | Another local user, or a stale socket, attaches to a session | Sockets live in a directory that must be yours with mode 0700 (Perilune refuses to start otherwise, like ssh with loose keys); each socket is 0600; every accepted connection's peer uid is checked; frames are size-limited and versioned; no message grants more than typing at the keyboard |
| Viewers | A client watching a session types into, resizes or ends it | Viewers are your own clients on the same 0600 socket, so this is no new boundary: it keeps your clients to their roles, and a viewer, like anything running as you, can become the owner by attaching as one, which the owner is told. The host, not the client, enforces the roles: a viewer connection's input counts only while the owner hands it control, which the owner can take back, and its resizes, renames, kills and answers to queries never do; once it leaves or is sent away nothing more on that connection is read, and one sent away cannot come back as the same viewer; while a viewer types, no other client does; a session takes at most 32 viewers; viewer labels are stripped of control characters and cut short. In Perilune the owner is notified when someone starts watching and its tab shows how many watch; `peri attach` shows nothing, so as not to draw over the program, and `peri list` counts viewers for every session |
| Remote tab requests | Output in a pane makes Perilune connect to a host, which might receive a forwarded agent, or a remote pane takes the keyboard | Only `peri ssh`, or `peri layout` for a layout with remote panes, in a pane on this machine can ask, writing only to its terminal, with the key its session's host hands to local processes alone, for a host named as `ssh` takes one or a layout of yours by name, while that pane has the keyboard and a few times a minute at most; a pane on another machine cannot ask at all. The sessions a remote pane's programs open are on its own host, only while it has the keyboard, never taking focus from another window, and a few a minute at most |
| Remote hosts | A host you open a tab on, or a program running there, reaches this machine | Frames from the link are size-limited and the text shown from it is stripped of control characters and capped. A host's requests act only on that host and count only with its session's key, which vouches only for its own pane; it cannot make Perilune ssh anywhere else, open a layout, reveal a file here or attach a session here. Paths dropped on a remote pane are not typed. Run Again types only while the shell reports the host's own name, and the host types it only while that shell holds the terminal. Coming back after a drop, a pane takes its session only from its own lost link, never from a client that attached since, and typed text is sent only while it is fresh and the same program runs |
| ssh invocation | A host name or what a remote tab asks for is read by ssh or a shell as an option or a command | Remote tabs run the system ssh with one fixed command line, `ssh -T -e none -o BatchMode=yes -o ConnectTimeout=15 -o ServerAliveInterval=15 -o ServerAliveCountMax=3 -o ClearAllForwardings=yes -o PermitLocalCommand=no -o ControlMaster=no [-o ControlPath=none] -- HOST 'sh -c ...'`: batch mode, so only keys and the agent sign in, no forwarded ports or local command, a master connection shared but never started, your own `known_hosts`, and `--` before the host; host names are letters, digits, `.`, `_` and `-` after an optional `user@`, never starting with `-`; the only other text that varies is the path to peri you set for a host, from `/` or `~/` without shell characters; the folder, name and command for a session travel inside the link, never on the command line; peri is looked for in your own folders and PATH before folders other users may write to; ssh and anything it starts run in a process group of their own, ended together |
| Programs in the terminal | Escape sequences read the clipboard, inject input or spoof titles | Clipboard reads are never allowed; OSC 52 writes need approval per session; titles are stripped of control and bidirectional characters and length-limited; links open only as http, https or file, only with Cmd-click, and a file link only reveals the file, never in a remote tab |
| Pastes | Hidden characters or extra lines run commands you did not see | Bracketed paste whose payload cannot end the bracket early; multi-line pastes and pastes with control, zero-width or bidirectional characters need confirmation and are shown with those characters made visible; a download piped into a shell is flagged |
| Commands you type | `rm -rf` of the wrong thing, force pushes, `curl \| sh` | Rules match the parsed and expanded command, not a regex over text; previews show targets, file counts, sizes and flags in plain words; `/`, your home and mount roots require typing the target; each rule is off, warn or confirm |
| Repositories | A cloned repo runs code through git config (fsmonitor, hooks, filters) when the prompt reads status | Untrusted repositories only have HEAD read directly from disk; full status runs `git` by absolute path with fsmonitor, hooks and external diff disabled, only after `peri trust allow` or under a configured trusted root, never for repositories owned by another user, with a timeout |
| Project files | A directory's `.perilune.toml` sets environment variables such as `PATH` | Project config loads only after `peri trust allow`, is pinned to a content hash so any edit needs re-approval with a diff, and may not set loader or search-path variables |
| History | Secrets typed on a command line are saved | Commands that look like keys, tokens, passwords or private keys are kept out of both fish's history and Perilune's store, with a one-line notice; `with-secret` passes keychain values without typing them |
| Plugins | A plugin reads files, runs programs or hangs the shell | WASM components with no ambient access: only approved preopened directories (read-only), allowlisted environment variables and programs (run without a shell), no network; per-call fuel, time and memory limits; approvals are pinned to the component's hash and an upgrade asking for more is shown as a diff |
| Command blocks | Output imitates the shell's report of a command, so a block's toolbar copies or runs something else | Each session's host makes a random key that only Perilune's fish, zsh and bash plugins hold, taken out of the environment as the shell starts, and they add it to each command they report; a report without the key keeps its block but offers no Copy Command or Run Again; Run Again types only while the session's shell process holds the terminal, so never into a program the shell started, such as ssh, and in a remote tab only while the shell reports the host's own name; a shell that replaced itself with another program, as `exec ssh` does, is not told apart. It never types a command with control characters, nor a tab outside a bracketed paste |
| Prompt text | Branch, directory or host names carry escape sequences | Every segment is stripped of control characters and escapes before it is printed |
| Local files | Another user plants or edits Perilune state | Data, cache and trust files must be owned by you and not writable by others; history and trust are 0600 |

## Known risks

- **Agent forwarding.** If your ssh config sets `ForwardAgent` for a host, a remote tab forwards your agent there as `ssh` would, and anyone who is root on that host can use your keys while the tab is open. Perilune never asks for forwarding; set it only for hosts you trust.
- **Linux linger.** Without `loginctl enable-linger`, systemd ends a host's sessions, and their programs, when you log out of it everywhere. Perilune warns once per host.

## Out of scope

- An attacker running as your user, or as root. They can already read your sessions' memory.
- Keeping sessions across reboots; sessions end with the machine and scrollback is never written to disk.
- Malicious fonts and GPU drivers.

## Reporting

Please report vulnerabilities privately through GitHub security advisories on the repository rather than in public issues.
