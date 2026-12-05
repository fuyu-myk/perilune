<div align="center">
  <img src="assets/icons/png/perilune-512.png" width="200" height="200" alt="Perilune" />
  <h1>Perilune</h1>

  <p><strong>A terminal whose sessions outlive its windows</strong></p>

  <p>
    <img src="https://img.shields.io/badge/license-MIT-yellow" alt="license" />
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux-lightgrey" alt="platform" />
    <img src="https://img.shields.io/badge/rust-1.96%2B-orange" alt="rust" />
  </p>
</div>

---

A native terminal for macOS and Linux whose panes are persistent sessions. Close a pane, a tab or the whole app and the work inside keeps running; open Perilune again and every pane reattaches where you left it. Type `exit` to end a session for good.

![Perilune: vim, the peri log history and cargo test in split panes of one tab, in a named tab group](assets/screenshots/perilune.png)

- **Sessions that outlive windows.** Each session is its own small host process that owns one PTY. Closing detaches; `peri` reaches the same sessions from any other terminal or over SSH.
- **Tabs and splits drawn natively**, on a GPU grid renderer with font fallback, emoji, wide characters, selection, scrollback search, clickable links and images over the Kitty graphics protocol, iTerm2's inline images or Sixel.
- **A fast prompt that never blocks typing.** Directory, git, exit status, duration, clock and user@host over SSH on a two-line layout; slow git status is computed in the background and repaints in place.
- **Safety by default.** Destructive commands are previewed before they run, risky pastes need confirmation, secrets stay out of history, untrusted repositories and project files never run code, and programs ask before they read or write your clipboard.
- **One declarative config** for the app, prompt, theme and keys, with a settings screen that edits the same file, hot reload, eight built-in themes and sandboxed WASM plugins.

## Install

Download the latest build from the [releases page](https://github.com/fuyu-myk/perilune/releases); `SHA256SUMS` there lists each file's checksum, and [CHANGELOG.md](CHANGELOG.md) says what changed in each release. Fish 4.1 or newer is the default shell, and zsh and bash are supported too; any other shell works without the prompt and safety features. Opened from the Dock or an app launcher, Perilune takes PATH from your login shell, so tools set up in zsh's files are found in fish too.

- **Homebrew** on macOS: `brew install --cask fuyu-myk/tap/perilune` installs the app and links `peri` onto your PATH, and `brew upgrade --cask perilune` takes a newer release.
- **macOS 13 or newer**, Apple silicon or Intel: unzip `Perilune-<version>-macos-universal.zip` and move `Perilune.app` to Applications. Releases after 0.1.4 are signed with a Developer ID and notarized by Apple, so they open like any other app. 0.1.4 and earlier were signed ad hoc, so macOS refuses their first launch: click Open Anyway under System Settings, Privacy & Security, or run `xattr -dr com.apple.quarantine /Applications/Perilune.app`. Inside Perilune, `peri` is already a command. To run it from other terminals too, link it onto your PATH: `ln -s /Applications/Perilune.app/Contents/MacOS/peri ~/.local/bin/peri`.
- **Linux on x86_64** with glibc 2.39 or newer (Ubuntu 24.04, Fedora 40, Debian 13 and later): unpack `perilune-<version>-linux-x86_64.tar.gz` and keep `perilune`, `peri` and `perilune-host` together in a directory on your PATH. Copy the archive's `share` folder into `~/.local/share` to start Perilune from your desktop's app list.

Once a day, at launch or while it runs, Perilune checks GitHub for a newer release and says when one is out, once per version, with a View Release button that opens its page. Run from the copy Homebrew installed, the button is Update instead: it opens a new tab that runs `brew update` and then `brew upgrade --cask perilune`, where brew's progress and any question it asks show, and the next launch is the new version. The check itself downloads and installs nothing. It runs `/usr/bin/curl`, so on Linux it needs curl there, and sends only a `Perilune/<version>` user agent to api.github.com. Check for Updates… in the Perilune menu, `check-for-updates` in the palette, or Check Now in Settings > Shell checks at once; `install-update` in the palette updates. `check_for_updates = false` under `[app]`, or the switch in Settings > Shell, turns the daily check off.

## Build

Perilune needs Rust 1.96 or newer.

```bash
cargo build --release
```

This builds three binaries in `target/release`: `perilune` (the app), `peri` (the CLI) and `perilune-host` (started by the other two, never by hand). Keep them in the same directory. On macOS, `scripts/bundle-macos.sh` assembles `Perilune.app`, `scripts/sign-macos.sh` signs it with the hardened runtime (`-` signs ad hoc, to try it), and `scripts/notarize-macos.sh` has Apple notarize it and staples the ticket. Pushing a `v*` tag builds a universal macOS app and Linux binaries and publishes them, with checksums, as a GitHub release, the app signed and notarized with the Developer ID certificate and App Store Connect API key in the repository's secrets.

CI checks startup, typing, reattach, prompt and throughput speed against their targets on every push. To run the same with fish installed: `cargo build --release -p perilune-cli && cargo bench --bench '*'`.

To run `peri` from any shell, symlink it into a directory on your PATH that you own; `/usr/local/bin` belongs to root on macOS.

```bash
ln -sf "$PWD/target/release/peri" ~/.local/bin/peri
```

## Sessions

| Command | What it does |
| --- | --- |
| `peri` | Attach, offering a picker when sessions are running, or start a new one |
| `peri new [--name NAME] [-d]` | Start a session, attached or in the background |
| `peri attach TARGET` | Attach by id, name or id prefix; the previous client is told |
| `peri view TARGET` | Watch a session without taking it over (see [Watching sessions](#watching-sessions)) |
| `peri list` | Running sessions, their state, viewers, directory and current job |
| `peri layout NAME` | Open a named layout's tabs and splits (see [Layouts](#layouts)) |
| `peri ssh HOST` | Open a tab in Perilune whose session runs on HOST (see [Remote tabs](#remote-tabs)) |
| `peri rename TARGET NAME`, `peri kill TARGET`, `peri prune` | Manage sessions and clean up after crashes |

Inside Perilune, `peri` is on PATH in every session, the copy that matches the app, and its tab completion loads automatically; elsewhere, add `peri completions zsh` (or `fish`, `bash`) to your shell's completions. Inside `peri attach`, Ctrl-\ detaches. Reattaching from a new SSH connection refreshes `SSH_AUTH_SOCK`, `DISPLAY` and similar variables in the running shell.

Sessions run from a copy of `perilune-host` and `peri` in Perilune's data folder, so rebuilding, updating or deleting the app leaves running shells and new tabs working. Copies nothing runs from any more are removed when the app starts.

## In the app

| Shortcut | Action |
| --- | --- |
| Cmd-T, Cmd-N | New tab, new window, starting in your home folder; `start_in = "current"` under `[session]` follows the pane you are in |
| Cmd-D, Cmd-Shift-D | Split right, split down |
| Cmd-W, Cmd-Shift-W | Close pane, close tab (both detach) |
| Cmd-Option-Arrows | Move between panes |
| Cmd-Shift-Enter | Zoom the focused pane |
| Cmd-Shift-I | Broadcast input to every pane of the tab |
| Cmd-Shift-X | Copy mode: select and copy from the scrollback with the keyboard |
| Cmd-Ctrl-Arrows | Resize the focused split |
| Cmd-Shift-T, Cmd-Shift-N | Move the pane to its own tab or window |
| Cmd-Shift-P | Command palette: actions, tabs, sessions, directories and layouts |
| Cmd-Shift-S | Attach a detached session |
| Cmd-F, Cmd-Up, Cmd-Down | Search scrollback, jump between prompts |
| Cmd-Shift-Up, Cmd-Shift-Down | Select the previous or next command block |
| Cmd-Shift-A, Cmd-B | Agents panel, agents sidebar |
| Cmd-Shift-F | Files sidebar |
| Cmd-Shift-H | The repository's history |
| Cmd-Shift-E | Hints: label every link, path and hash on screen |
| Cmd-Shift-C | Copy the last command's output |
| Cmd-, | Settings |

While a full-screen program such as vim, htop or `peri log`, or an AI agent such as Claude Code, shows in the active tab, the files and agents sidebars step aside so it gets the whole width, and they come back when it quits. Opened in a split, `peri agents` and `peri log` also take the whole tab, and the split comes back when they quit.

Broadcast Input sends keys, pastes and dropped paths from one pane to every pane of its tab, each marked with an orange border and a Broadcasting badge, until it is turned off again.

Copy Mode puts a block cursor in the focused pane, marked with a COPY badge, and nothing typed reaches its program until you leave. h j k l and the arrows move it, w b e and W B E move by words, 0 $ ^ to the start, end and first character of a line, gg and G to the top of the scrollback and the bottom, H M L to the top, middle and bottom of the screen, Ctrl-u Ctrl-d by half a screen, Ctrl-b Ctrl-f by a screen, % to the matching bracket and { } by paragraphs. / and ? search down and up, and n and N repeat the search. v, V and Ctrl-v select characters, lines or a block, and the same key again clears the selection. y copies the selection, or the line under the cursor when there is none, and leaves; Esc clears a selection or closes the search first, and Esc or q leaves without copying. Each pane keeps its own copy mode.

Each prompt, the command typed at it and its output make a block, found from the markers shell integration prints. Hovering a block lightly highlights it and shows a toolbar at its top right: Copy Command, Copy Output, Run Again and Fold. Run Again types the command at the prompt and runs it, and works only while the shell waits at an empty prompt, never while a command or a full-screen program runs or when the shell is on another machine; the host types it only while the shell holds the terminal, so a program that takes over first never receives it. Copy Command and Run Again appear only for commands Perilune's shell plugin reported in that session, so output, even from a program or a host reached over ssh, cannot make them copy or run anything else. After `exec zsh`, as `omz reload` runs, `exec fish` or `exec bash`, that line's block ends and blocks pick up again. After an exec of zsh or bash inside a function of your own, or an `exec bash` whose `.bashrc` sets `PROMPT_COMMAND` outright, that line's block stays open and later commands get no blocks until a new tab. Click a block's prompt to select the whole block, so Cmd-C copies it, or press Cmd-Shift-Up and Cmd-Shift-Down to select the block before or after, scrolled into view. Fold collapses a finished block's output into one dim row such as "… 240 lines"; click that row or Unfold to open it again. From the palette, `fold-block` folds or unfolds the selected block, or else the last finished one, and `unfold-all-blocks` opens every fold in the pane. A fold opens by itself when a search, a prompt jump or a selection reaches it. Folds belong to their pane until the app quits, are not saved, and are cleared when the pane's width changes, since the lines rewrap; while copy mode is on, every line shows.

![Command blocks, with a cargo test block selected and folded to one row](assets/screenshots/command-blocks.png)

Every shortcut can be changed under `[keys.app]`; `peri config keys` lists them all and where each came from. On macOS the menu bar offers every action with its current shortcut. Drag a tab along the tab bar to move it, or onto a pane of the tab in front to split that pane and move the tab there.

Double-click a tab, or choose Rename Tab… from its right-click menu or the palette, to name it; Return saves, Esc cancels, and an empty name brings back the pane's own title. Tabs can be grouped as in Chrome: Add Tab to New Group in a tab's menu (or `add-tab-to-new-group` in the palette) starts a group in the next unused colour, shown as a chip before its tabs with a line of its colour beneath them, which rises around the group's tab in front. Click the chip to fold the group away behind it, leaving the tab in front where it is, and again to bring it back; right-click it to name it, pick one of nine colours, open a new tab in it, ungroup it, close its tabs or move it to a new window. A group's tabs always sit together: dropping a tab on a group, past the middle of its chip, adds it there, and dropping it elsewhere takes it out. Names, groups and folded groups are saved with the window and come back on the next launch. On Linux, this menu and the files sidebar's are drawn in the window, where the arrow keys, Return and Esc work too.

Settings opens in its own window, with a page each for appearance, the window, the prompt, the system summary, the shell and safety. The prompt page previews the prompt as you write its format, start from a preset, rearrange its segments, change its symbols and recolour each part; the system summary page takes pasted art, checks its characters and colours it row by row.

Images shown with the Kitty graphics protocol (including its Unicode placeholders), iTerm2's inline images or Sixel scroll with the text and come back when a session is reattached. Images are only ever read from the escape sequence itself, never from files a program names.

![An image drawn inline with iTerm2's protocol, above the next command](assets/screenshots/images.png)

## Quick terminal

A global shortcut brings a terminal down from the top of the screen over whichever app is in front, and the same shortcut, or clicking anywhere else, puts it away again and hands the keyboard back. Turn it on under Settings, Window, or in `config.toml`:

```toml
[quick_terminal]
enabled = true
hotkey = "ctrl-`"           # works while any app is in front
height = 0.4                # share of the screen's height, from 0.1 to 1
```

It holds tabs and splits like any window, and its sessions are ordinary ones: `peri list` shows them, they keep running when Perilune quits, and the shortcut reattaches them next time. While it is on, closing the last window on macOS leaves Perilune running so the shortcut keeps working; New Window in the menu bar opens another, and Cmd-Q quits. Turning it off closes it, and its sessions wait detached until it is back on.

The shortcut names keys rather than the characters they type, so write `ctrl-shift-1` rather than `ctrl-!`, and it needs ctrl, alt or cmd unless it is F1 to F12. While set, it is taken from every other app. On Linux it needs X11, and drops down on the first screen.

## Remote tabs

A remote tab's session runs on another machine, reached over ssh, and keeps running there when the tab closes or the link drops. Open one with New Remote Tab, in the palette or the menu bar, which lists the hosts your `~/.ssh/config` names or takes one as you would type it after `ssh`; with `peri ssh HOST` in a pane on this machine; or from a layout pane with `host = "..."` (see [Layouts](#layouts)).

**On the host.** Install Perilune there too, with `peri` and `perilune-host` side by side in `~/.local/bin` or on its PATH, at the same version as here. Perilune starts `peri proxy` there and checks the version; when it is missing or another version, the tab names the release to download for that host's system.

**Keys only.** Perilune runs your system ssh in batch mode, so the host must accept your keys or agent without a password, and its host key must already be in your `known_hosts` unless your config has ssh accept new ones. Your `~/.ssh/config` applies as it does to `ssh`, including a master connection you already have open. A host that wants a password, or has an unknown host key, says so on the tab.

**In the tab.** Its title starts with the host. Splitting a remote pane opens another on the same host in its folder, while New Tab stays here. Copy Last Output and End Session go over the link. Run Again works while the shell reports the host's own name, and types only while that shell holds the terminal. Links to files there are not opened here, files dropped on the pane are not typed, notifications say "Finished on HOST", and the agents sidebar lists this machine's agents only. Closing the tab detaches; `peri` on the host reaches the session, and the next launch reattaches it, or starts one in the same folder there if it has ended.

**When the link drops**, the pane stays dimmed on its last screen while it reconnects, trying again after 1, 2, 4, 8 and 16 seconds and then every 30, soon after the computer wakes, or at once on Retry Now. A silent link is noticed within 45 seconds, or 10 after waking. What you type meanwhile, up to 64 KiB, is sent once the pane is back, unless it is over a minute old, the session runs something else by then, or Perilune cannot tell what it ran. Typing in the moments before a drop is noticed may be lost, and then what follows it is not sent either. Reconnecting stops when the host refuses your keys or host key, Perilune there is missing or another version, the session ended, or the host's name has not resolved for ten minutes; Reconnect on the pane starts it again.

**Attached elsewhere.** Coming back, a pane takes its session only from its own lost link. If another window or terminal attached the session meanwhile, the pane says so and waits; Reattach takes the session back on purpose, and what was typed in between is not sent.

**Linux hosts.** With systemd, sessions end when you log out of the host everywhere, unless you run `loginctl enable-linger` there. Perilune says so once per host, and `peri doctor` on the host checks it.

```toml
[remote]
ssh = "/opt/homebrew/bin/ssh"     # the ssh to run; /usr/bin/ssh by default

[remote.hosts.devbox]
peri = "~/apps/perilune/peri"     # where peri is on devbox, when Perilune does not find it
```

## Layouts

A layout opens a set of tabs and splits, each pane starting in a folder and running a command. Layouts are files in `~/.config/perilune/layouts/`, named after the file:

```toml
# ~/.config/perilune/layouts/dev.toml
cwd = "~/code/shop"           # where panes start; without it, where the layout is opened

[[tab]]
split = "right"               # children left to right; "down" stacks them
panes = [
  { name = "editor", command = "nvim", size = "60%" },
  { split = "down", panes = [
    { name = "server", command = "npm run dev", cwd = "web" },
    { command = "mkf rust/check core", focus = true },
  ] },
]

[[tab]]
command = "lazygit"
```

`peri layout dev` in a Perilune pane opens its tabs after the current one, and the palette offers Open layout: dev for every file. Each pane starts your shell and types its `command` at the first prompt, so stopping the command leaves a prompt with it in history. A pane's `cwd` is relative to the layout's, and panes without a `size` share what the sized ones leave.

A pane with a `name` reattaches the running session of that name instead of starting again, so reopening a layout does not start a second server or type its command twice. Unnamed panes always start anew. A tab with a named session that is already attached, here or in another terminal, is not opened again, and when nothing new opens that session is brought forward.

A pane with `host = "devbox"` runs on that machine, as a [remote tab](#remote-tabs) does: its `cwd` there is absolute or starts with `~`, and is the home folder there without one, and its `name` reattaches the session of that name there or starts it; one attached elsewhere waits for Reattach. A layout with such panes is opened by Perilune itself, so `peri layout` asks for it with this pane's key, as `peri ssh` does.

`peri layout` lists layouts and `peri layout --check [NAME]` validates them; errors name the pane at fault, such as `tab 1, pane 2.1`. `peri layout --save NAME` writes the current window as a layout, with each pane's folder and session name, and each remote pane's host and folder there, ready for commands to be added. `peri config layout-schema` prints a JSON Schema for editor completion.

A pane can run a [mykflow](https://github.com/fuyu-myk/mykflow) workflow, as `mkf rust/check core` does above, and a workflow run in a Perilune pane can open a layout with `run peri layout dev` (not under `mkf -q`, which captures the output that carries the request).

## Watching sessions

A session has one owner, the window or terminal attached to it, and any number of viewers that watch without taking over. Watch Session, in the palette or the menu bar, opens a viewer pane for any running session on this machine, one shown in another window included; `peri view TARGET` does the same in a terminal, here or over ssh, and Ctrl-\ leaves. Sessions on other machines are not listed yet, so run `peri view` there over ssh; a remote tab is an owner like any other, and shows who watches it when its host runs the same version.

Viewers are read-only and see the owner's size: a smaller pane draws the screen with a smaller font, a larger one leaves margins, and `peri view` cuts it off or pads it. The owner's tab shows an eye with the number watching, a notification says when someone starts, and the tab's right-click menu or the palette hands control to one viewer, takes it back, or disconnects viewers. While a viewer has control its keys reach the session and the owner's do not; there is always one typist, and control returns to the owner when that viewer leaves. Viewer panes colour trigger matches but leave notifications and tab marks to the owner, and come back as viewers when Perilune restarts.

## tmux

tmux knows some terminals by name and treats the rest, Perilune included, as a plain `xterm-256color`, so it drops curly and coloured underlines on their way through. To keep them, add this to `~/.tmux.conf`:

```
set -as terminal-features ',xterm-256color:usstyle'
```

It also sends keys such as Ctrl+Enter, Shift+Enter and Ctrl+Shift+A on as plain Enter and Ctrl+A unless it knows Perilune can tell them apart. To pass them on to programs that ask for them:

```
set -g extended-keys on
set -as terminal-features ',xterm-256color:extkeys'
```

## Shell integration

Fish, zsh and bash sessions load Perilune's plugin automatically, without touching your shell config. It adds the prompt, Ctrl-R history, Ctrl-T files and Alt-C directories pickers, `z` for frecent directories, destructive-command previews on Enter, history with secret filtering, typo suggestions and Tab to accept the grey suggestion (both fish; → or Ctrl-F accept it too, Alt-→ takes one word of it, left Option-→ on a Mac, and `tab_accepts_suggestion = false` under `[keys]` turns Tab off) and these commands:

| Command | What it does |
| --- | --- |
| `trust allow`, `trust deny`, `trust status` | Review and approve a directory's `.perilune.toml`, or a repository for full git status |
| `with-secret NAME command` | Run one command with a keychain secret exported; store it first with `peri secret set NAME` |
| `forget-last` | Remove the previous command from history |
| `last-output` | Print the previous command's output |
| `session ...` | Any `peri` command, for example `session list` |

If Perilune.app is moved or deleted while sessions run, fish, zsh and bash say so once and go on as plain shells, keeping nothing in history, until `peri` is back where it was.

In bash 4.4 or newer the preview comes up when you press Enter, as in fish and zsh, and each finished prompt collapses to its last line. Older bash, such as macOS's `/bin/bash`, previews a command just after Enter, so cancelling drops the line (Up brings it back), and goes without the pickers, the collapsing prompt and `cd` from the files sidebar. In any bash, slow prompt segments such as git status catch up at the next prompt, as bash cannot redraw one. A login session reads `/etc/profile` and `~/.bash_profile` (or `~/.bash_login`, `~/.profile`) itself rather than running as a login shell, so leave it with `exit`, not `logout`; `~/.bash_logout` does not run.

A trusted `.perilune.toml` can set environment variables for its directory; they are restored when you leave:

```toml
[env]
RUST_LOG = "debug"
```

## Plugins

Plugins are WASM components that add prompt segments and commands, and can hear what the shell does: a command about to run, one that finished, a change of directory, a new prompt. Each one declares the capabilities it needs and runs with nothing else: no network, no ambient environment, read-only access to approved directories, and strict time and memory limits.

```bash
peri plugin install plugins/project-info    # shows the capabilities and asks first
peri plugin list
```

Use a plugin segment in the prompt as `$plugin.segment`:

```toml
[prompt]
format = "$host$directory$git$project-info.project$trust$status"
```

`plugins/project-info` is a small reference plugin that shows the project name and version from `Cargo.toml` or `package.json`.

The shells report events to plugins in the background, and only the events an installed plugin asked for, so a shell without such plugins starts no extra process. Only plugins allowed to read history see the command line.

## Configuration

Settings live in `~/.config/perilune/config.toml` (or `$XDG_CONFIG_HOME`, or `$PERILUNE_CONFIG`). Every key is optional, and `peri config schema` prints a JSON Schema for editor completion. A key or value this version can't read, such as a typo or a setting a newer Perilune added, is left out and the rest kept: the app, `peri config check` and `peri doctor` name it and its line. Saving it reloads the app at once. Running fish shells pick up the safety, history and Tab settings at their next prompt, or for Tab at the next press; key bindings, and zsh's and bash's settings, reach shells started afterwards. `peri config init` writes every setting at its default as a starting point, and `peri history import zsh` (or `fish`, `bash`) brings your old history along, minus anything that looks like a secret.

```toml
[app]
font_family = "JetBrains Mono"
font_size = 14
ligatures = false           # true joins ->, != and => when the font has ligatures
close = "detach"            # or "end"
glass = false               # a blurred glass backdrop behind the window on macOS
opacity = 1.0               # lower it to let the glass show through
glass_transparency = 0.0    # raise it to make the glass itself clearer
check_for_updates = true    # false stops the daily look for a newer release

[theme]
mode = "system"             # system, dark or light
dark = "tokyo-night"
light = "catppuccin-latte"

[prompt]
layout = "two-line"
format = "$host$directory$git$trust$status"
right_format = "$duration$time"

[prompt.colors]             # replaces the theme's style for each part named
path = "bold #89b4fa"
git_branch = "magenta"

[safety.rules]
rm = "confirm"              # off, warn or confirm
git_force_push = "warn"

[keys.app]
"cmd-e" = "split-right"
```

`ligatures` (also under Settings, Appearance) shapes runs of same-style text together, so a font such as Fira Code, JetBrains Mono or Cascadia Code draws `->` as an arrow across both cells. It is off by default. A ligature splits where the cursor sits and where colours or styles change, as when only part of it is selected.

Prompt formats name segments with `$`: `$user`, `$hostname`, `$host` (user@host, over SSH by default), `$directory`, `$git`, `$trust`, `$status`, `$jobs`, `$duration`, `$time`, `$character`, and the toolchain versions `$dotnet`, `$node`, `$rust`, `$python`, `$go`, `$java`, `$ruby`, `$php`, `$deno` and `$bun`. Text in between is shown as written; `[text](style)` colours it, and `$$` is a dollar sign. Each line of `format` is a line of the prompt. Without `$character` the prompt character gets a line of its own; place it to end a line with it:

```toml
[prompt]
format = '''
[╭ ](bright-black)$user[ @ ](bright-black)$directory $git
[╰─ ](bright-black)$character'''
character_prefix = "ᓚ₍⑅^•⩊•^₎ "   # the design, shown first either way
character_status = true            # then the exit status
character = "❯"                    # after a success, in the prompt_success style
error_character = "❯"              # after a failure, in the prompt_error style

[prompt.status]
success_symbol = "✓"
symbol = "✗"

[prompt.colors]
prompt_prefix = "magenta"
```

That prints `╰─ ᓚ₍⑅^•⩊•^₎ ✓ ❯` after a success and `╰─ ᓚ₍⑅^•⩊•^₎ ✗ 1 ❯` after a failure. A pipeline that fails part way shows every stage, then the result: `[ ✓ | ✗ 1 ] => ✗ 1`. The same status can go anywhere else as `$status`.

`blocks` draws segments that sit side by side as coloured blocks, joined by `powerline` arrows, `round` ends or `slant` edges:

```toml
[prompt]
blocks = "powerline"                 # off, powerline, round or slant
format = "$directory$git$status"

[prompt.directory]
symbol = "\uf07c "                   # a folder icon
truncate = 1

[prompt.git]
symbol = "\ue0a0 "

[prompt.colors]
directory_block = "white on #e91e63"
git_block = "black on #ffeb3b"
```

A block takes its segment's colour unless its `_block` style names one after `on`; text on it is the theme's background unless the style or `block_text` sets one. Text written between segments ends a run of blocks. Any style takes `on` a colour for a background, `[text](style)` included.

A toolchain segment shows the version a project uses when the nearest folder up to the repository's root holds its files: a `global.json`, `.csproj` or `.sln` for .NET, `package.json` for Node, `Cargo.toml` for Rust, `pyproject.toml` or `requirements.txt` for Python, `go.mod` for Go, `pom.xml` or `build.gradle` for Java, a `Gemfile` for Ruby, `composer.json` for PHP, `deno.json` for Deno and `bun.lock` for Bun. Java versions show from Java 9 on, whose `java --version` answers on standard output. Asking for a version runs a program the project can steer, through a toolchain file or a version manager, so it only happens in repositories you trust, as with git counts, and in the background; versions are kept for two minutes. Each has a symbol, by default its name:

```toml
[prompt]
format = "$directory$git$dotnet$node$status"

[prompt.dotnet]
symbol = "\U000F0AAE "               # .NET's icon from a Nerd Font

[prompt.colors]
dotnet_block = "white on #00897b"
```

Box-drawing and block characters, and the edges of prompt blocks, are drawn to fill their cells, so frames join up whatever the font and line height, and characters from fallback fonts that are wider than a cell shrink to fit it. Icons your font lacks, such as those above, come from an installed Nerd Font.

Built-in themes are `perilune-dark`, `perilune-light`, `catppuccin-mocha`, `catppuccin-latte`, `tokyo-night`, `gruvbox-dark`, `solarized-dark` and `solarized-light`. A file in `~/.config/perilune/themes/NAME.toml` adds or overrides one; `peri config theme-schema` describes the format. `peri theme import FILE` turns an iTerm2 `.itermcolors` file or a kitty theme into one, light or dark by its background, and Settings then offers it.

`peri fetch` prints a summary of the machine (OS, model, kernel, uptime, packages, terminal, CPU, GPU, memory and battery) beside a moon or your own art, in the theme's colors. Set `on_new_session` to show it whenever a session's shell starts, ahead of any other output; fish's built-in welcome is then left out unless you set a greeting of your own:

```toml
[fetch]
on_new_session = true
art = '''
 /\_/\
( o.o )
 > ^ <
'''                         # empty draws the built-in moon; at most 40 lines by 80 columns
art_colors = ["#cdbedd", "bright-cyan"]   # one per row, the last one repeats
key_color = "#f4ffa3"       # empty uses the theme accent
fields = ["title", "separator", "os", "host", "kernel", "uptime", "packages",
          "terminal", "cpu", "gpu", "memory", "battery", "blank", "colors"]
gap = 4

[fetch.colors]              # each overrides key_color; @ and the dashes are plain by default
user = "#f38ba8"
at = "#585b70"
hostname = "#cba6f7"
separator = "#585b70"
os = "#89b4fa"              # also host, kernel, uptime, packages, terminal, cpu, gpu, memory, battery
```

Write art in `'''` quotes so backslashes stay as they are. Tabs, control characters, escape sequences and invisible or direction-changing characters are rejected, and `peri config check` points at the line and column of the first one. Slow hardware probes are cached for 30 days, so the summary adds only a few milliseconds to a shell start.

## AI agents

Each session notices when its foreground program is a coding agent (Claude Code, Codex, Gemini CLI, Aider, OpenCode and others, matched by name or by the script node or python runs) and keeps track of what it is doing: working while output comes, needing input once it rings the bell or asks for a desktop notification, and waiting once it goes quiet without asking. Agents that can be set to notify by bell or OSC 9/777/99 report needing input most precisely. The task shown is the title the agent sets.

Finished agents are kept for a day with their task, directory, branch, exit status and last lines on screen. A detached session notifies when its agent needs you or ends.

`peri agents` is a panel to manage them: the ones that need you first, then those working (a green dot) and waiting (orange), those that finished lately, and agents running elsewhere on the machine, such as in another terminal, an editor or the Claude app. Each shows how long it has been idle. Choosing one shows its conversation beside the list: prompts, replies, thinking, and each command or edit with its output, cut short until expanded; or its screen. Conversations are read for Claude Code, Codex (0.32 and later) and Gemini CLI (0.39 and later); Codex and Gemini say nothing about which process writes a session, so theirs is the one in the agent's folder written last since it started. From there, `i` interrupts it, `m` sends it a message, `x` stops it, `r` resumes a finished conversation in a new session and `o` opens its tab. Everything works with the mouse too. `peri agents --list` prints the list instead.

Subagents hang under their agent on the lanes of a graph, and fold away with space or a click; running ones stay in sight. Only those active within `subagent_minutes` are listed. Claude Code gives no handle on a subagent, so stopping, messaging or resuming one asks its parent to, with the exact words shown first.

In the app, Cmd-Shift-A floats `peri agents` over the window and closes the agents sidebar, which Cmd-B toggles and where clicking an agent shows its session. Agents in tabs you are not looking at notify when they need you or finish.

```toml
[agents]
programs = ["claude", "codex", "gemini", "aider", "opencode", "my-agent"]
notify_needs_input = true
notify_finished = true
history_hours = 24         # at most a week
subagent_minutes = 30      # 0 lists none
```

## History

`peri log` shows the repository's history as a graph: every branch, remote and tag, local branches blue with a target and pushed ones purple with a cloud. Enter expands a commit to its files, and a file opens its change side by side. `c` checks out, `b` makes a branch, `p` cherry-picks and `v` reverts, each asked first; `y` copies the hash and `e` opens a file in your editor. In the app, Cmd-Shift-H floats it over the window in the focused pane's folder. `peri log --print` prints the graph.

## Files

Cmd-Shift-F opens a sidebar down the left of the window with the focused pane's folder as a tree, in [Catppuccin's file icons](https://github.com/catppuccin/vscode-icons) recoloured to your theme. It follows whichever pane you focus and stays open across restarts. Typing searches every file and folder under it, leaving out what `.gitignore` excludes, which is also dimmed in the tree. In repositories you have trusted with `peri trust allow`, changed files carry git's letters and folders a dot.

![The files sidebar beside vim, peri log and cargo test](assets/screenshots/files-sidebar.png)

Click selects a row and opens or closes a folder; Shift-click extends the selection, Command-click adds to it, and dragging selects the rows passed over. Double-click a folder, or press Enter on it, to `cd` there, and `..` at the top to go up: fish, zsh and bash 4.4 or newer change directory without touching what you have typed, and nothing happens while a command runs. Right-click to open, reveal in Finder (show in the folder on Linux), copy paths (Cmd-C copies them too), type them at the prompt, open a tab there or move them to the trash. Open asks first when something would run as a program: an app, an installer, a script or an executable. The trash never takes `/`, the folders right under it, your home folder, the folders above it or other people's, and outside your home folder it wants a click rather than Return. Dragging rows onto a pane, or files from Finder onto the window, types their quoted paths.

## Hints

Cmd-Shift-E labels every link, path and commit hash on the focused pane's screen. Typing a label opens the link, types the path at the prompt or copies the hash; Shift with the last letter copies whichever it is. Escape puts the labels away.

![Hints labelling commit hashes, paths and links](assets/screenshots/hints.png)

## Triggers

A trigger looks for a regular expression in what programs print, and colours what it matches, sends a notification or puts a dot on the tab, in any combination. Triggers are set in `config.toml` and take effect as soon as it is saved:

```toml
[[triggers]]
regex = '(?i)\berror\b'      # (?i) ignores case
foreground = "bright-red"    # a palette name or #rrggbb, as in themes

[[triggers]]
name = "Build"               # titles its notifications; the tab's title does otherwise
regex = 'build (failed|succeeded)'
background = "#3b2f00"
notify = true                # only while the pane is out of sight
mark_tab = true              # a dot on the tab until you look at it

[[triggers]]
regex = 'TODO'
foreground = "yellow"
enabled = false
```

A regex is matched within one line, with the rows the terminal wrapped joined back up. A line longer than about 4096 characters is matched in pieces, so a match cannot run from one piece into the next, and `^` and `$` match at each piece's start and end. Triggers that are slow on some text are cut short rather than slowing the terminal, leaving the rest of that output or screen unchecked. Only what programs print counts: nothing while a full-screen program such as vim has the screen, and once the shell integration marks prompts, nothing on the prompt or the command line. Colours follow the text into history, under the selection, search matches and hint labels.

A line notifies and marks the tab once, when it ends, so a question left waiting on its line, such as `[y/N]`, is coloured but does not notify. Each trigger notifies about a pane at most every ten seconds, and `enabled = false` under `[app.notifications]` turns these off with the others. Triggers run in the app, for panes open in a window: what a session prints while detached, and what a reattach replays, are not checked.

There can be up to 64. A regex that does not parse, can match empty text or is longer than 1024 bytes is an error that `peri config check` reports, as is a trigger that does nothing.

## Accessibility

On macOS, VoiceOver reads each window: its tabs and tab groups, each pane in the front
tab as a text area you can read by line, word and character, the palette, confirmations
and prompts, the files and agents sidebars, notices, and the cards over panes whose
session has stopped. Tabs, groups, panes, buttons and rows work with VoiceOver's
actions, and selecting text in a pane selects it in the terminal. When a pane gets focus,
VoiceOver names it; VO-Shift-Down, or typing in it, moves into its text, where VO-A reads
the screen and VO-L the current line.

With Perilune's shell integration, VoiceOver says when a command ends and whether it
failed, as in "make failed, exit 2". In other shells, and in programs you type into such
as ssh or a REPL, it reads new lines as they come, a few at a time; past that it says
that output continues. Full-screen programs stay quiet. With VoiceOver and Switch Control
off, what another assistive app such as Voice Control or Zoom reads is kept up once a
second while you type, point or an assistive app acts, resting after ten minutes without
any of those, and nothing is said.

On Linux, Orca and other AT-SPI screen readers read the same tree, including the
right-click menus, and are treated as VoiceOver is while one listens. Windows give
them no position on screen, which Wayland keeps from apps anyway. Scrollback is not
exposed yet.

## Security

See [SECURITY.md](SECURITY.md) for the threat model. `peri doctor` checks directory permissions, config validity, PATH hygiene and the terminal in one report.

On macOS, `secure_keyboard_entry = true` under `[app]`, or the switch in Settings > Shell, turns on Secure Keyboard Entry while a Perilune window is in front, so no other app can read what you type. It goes off when you switch away, so other apps keep their own keys.

## Development

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p perilune-render --example render_png -- grid.png
```

The fish integration tests drive a real fish through a session and need `cargo build -p perilune-cli` first so `peri` sits next to the host binary.

The remote tab tests in `crates/perilune-host/tests/real_ssh.rs` run the system ssh against a real sshd, which ssh starts for each connection, so no port is opened. On Linux they use `/usr/sbin/sshd`. Apple's sshd starts sessions only for root, so on macOS they are skipped unless `PERILUNE_TEST_SSHD` names another sshd, such as the one a build of [OpenSSH's source](https://www.openssh.com/portable.html) leaves after `./configure && make`.

The code that reads untrusted bytes (program output, pastes and socket frames) has fuzz targets in `fuzz/`: `markers`, `graphics`, `frame` and `safety`. They need nightly Rust and [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz). CI runs each for a minute on every push, and for half an hour every week, keeping the weekly corpus from run to run and opening an issue when an input fails a target. A crash leaves its input in `fuzz/artifacts/<target>/`, and `cargo +nightly fuzz run <target> <file>` replays it.

```bash
cargo install cargo-fuzz
mkdir -p fuzz/corpus/graphics
cargo +nightly fuzz run graphics fuzz/corpus/graphics fuzz/seeds/graphics
```

`cargo test -p perilune-host --test vttest -- --ignored` runs [vttest](https://invisible-island.net/vttest/) (installed separately, or named by `PERILUNE_VTTEST`) through a session, answering its menus, and fails if any screen comes back different when a client reattaches. Every screen it saw is written to `target/tmp/vttest.txt` to read against what vttest says it should show, and vttest's own log to `target/tmp/vttest.log`. It takes about ten minutes.

`scripts/screenshots-macos.sh` retakes the screenshots above from a debug app in a sandbox whose home folder holds only a sample project, so nothing of your own machine shows.

`scripts/smoke-programs-macos.sh` does the same with real programs: vim scrolling a split window, the app's answers to terminal queries, an alternate screen and reverse video, and tmux and Neovim when they are installed, writing beside the screenshots what each found out about the terminal.

On macOS, `scripts/smoke-macos.sh` runs a debug app in a throwaway sandbox and drives it through splits, tabs, both sidebars, a full-screen program and the settings window, failing if the app quits or sessions don't come and go with their panes. It saves a screenshot of each step in `target/smoke`, and the terminal running it needs Screen Recording permission. Debug builds take these steps from the FIFO named by `PERILUNE_DRIVE`, one per line: an action id from the key bindings such as `split-right`, `page prompt`, or `scroll 0.5`. They also take `PERILUNE_BREW` as the `brew` that Update runs, so a stand-in script can try it without Homebrew.

## License

MIT. See [LICENSE](LICENSE).
