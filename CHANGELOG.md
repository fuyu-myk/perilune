# Changelog

What changed in each release. A release's section here is also its notes on GitHub.

## 0.1.13 (2026-12-27)

- On macOS, programs running in Perilune can ask to use the microphone, where the system refused them without a prompt. Tabs started before this version stay refused until you open a new one.
- Plugins run on Wasmtime 48.0.12, which fixes RUSTSEC-2026-0691 to 0693, and JSON is read with serde_json 1.0.157, which fixes RUSTSEC-2026-0649, 0650 and 0659.

## 0.1.12 (2026-12-04)

- After `exec zsh`, as oh-my-zsh's `omz reload` runs, or `exec bash`, the line's block ends and later commands get blocks again, where they got none until a new tab. The same line after `exec fish` now ends too. Tabs started before this version keep the old behaviour until you open a new one.
- In macOS's /bin/bash, the command after an `exec` that fails, such as `exec vim` without vim, gets its block, where it got none and left one open.
- Plugins run on Wasmtime 48.0.11, its long-term support release, which fixes 14 advisories (RUSTSEC-2026-0633 to 0648) that Wasmtime 49 will not get, among them memory corruption when a component instantiates a module it does not export.

## 0.1.11 (2026-12-04)

- Overlined text (SGR 53) is drawn with its line, and keeps it when you reattach.
- Programs that ask to hear the size in band (mode 2048), as Neovim 0.11 does, are told it at once and on every resize, rather than counting on SIGWINCH. Sessions started by an earlier Perilune keep SIGWINCH.
- Programs that ask for grapheme clusters (mode 2027), as Neovim 0.11 does, get each emoji sequence, flag or combined character in one cell, two wide for an emoji or a flag, so their cursor and Perilune's agree.
- Characters that ask to be drawn as emoji, such as ❤️ and 1️⃣, are drawn in colour from the emoji font rather than as text.
- Programs can read the clipboard with OSC 52 once you allow it, as with writes: a pane asks the first time, and `osc52_read` under `[clipboard]`, or Settings, allows or denies reads outright. Perilune now tells programs it has OSC 52, so Neovim over ssh copies to and pastes from your Mac's clipboard. A refused read is answered at once as an empty clipboard, in `peri attach` too, so nothing waits on it.
- Programs can set left and right margins (mode 69), as Neovim does to scroll a window that has another beside it, so only that window's columns move. They come back when you reattach.
- Inserting or deleting characters beside a wide character, such as 中, clears it rather than moving half of it, which left the character drawn over its neighbour. A back tab with no tab stop before the cursor goes to the start of the line, as in xterm.
- A setting this version can't read, such as one a newer Perilune added, is left out and the rest of config.toml kept, where the whole file used to fall back to the defaults. Tabs that outlived an update read settings with the version that started them, so a key the newer Settings saved turned Tab back on in them, along with your other settings. The app, `peri config check` and `peri doctor` name what was left out, and Settings still saves beside it. Tabs started before this version keep the old behaviour until you open a new one.
- Leaving `peri attach` or `peri view` turns off the theme notices, size reports and margins a program had turned on in your terminal, so your shell no longer receives them or writes inside the margins.
- Reattaching keeps the cursor a program saved (DECSC), with its colours, character sets and origin mode, so a progress bar that saves and restores the cursor, as apt's does, carries on in its place rather than at the top left. Line drawing a program left on stays on, and the screen under a full-screen program keeps its own saved cursor.
- Reopening Perilune reattaches each session at the size its pane shows it, split panes included, where it used to attach it a row short, or at the whole tab's size, and resize it after, so programs see no resize and keep the scroll region and margins they set.
- The copy of perilune-host and peri an older version's sessions ran from (64 MB in Application Support) is removed within an hour of the last of those sessions ending, where it used to stay until Perilune next opened.
- Leaving a full-screen program's screen (mode 1049) puts origin mode back as it was when the program started, as xterm does, so a program that set it and quit no longer leaves the shell's cursor addressed from inside an old scrolling region.
- A program that asks for one of the 256 colours (OSC 4) while no window shows its session is told the theme's colour, where it used to be told the text colour. Sessions started by an older version keep the old answer.
- Output that asks for the kitty keyboard protocol more than 4096 times without letting go, as a file of nothing but those requests would, no longer crashes the session and the pane showing it; the oldest request is dropped instead.
- Programs that ask for xterm's modifyOtherKeys, as tmux and Vim do, get keys such as Ctrl+Enter, Shift+Enter, Ctrl+Tab and Ctrl+Shift+A apart from Enter, Tab and Ctrl+A. tmux asks only when told Perilune can; the README's tmux section has the two lines. It comes back when you reattach, `peri attach` turns it off as you leave, and its detach key still works while it is on.

## 0.1.10 (2026-12-03)

- Programs that ask to be told when the colours turn light or dark (mode 2031), as Neovim does, hear when the theme changes and again when Perilune reopens on them, so Neovim follows your Mac between light and dark without a restart. They can also ask which it is now.
- The palette lists `install-update` only once a check finds a newer version to install.

## 0.1.9 (2026-12-02)

- Settings has a Check Now button beside the daily update check, under Shell, Updates. It shows the version you have, then what the check found.
- Installed with Homebrew, the notice of a newer release has an Update button in place of View Release. It opens a new tab that runs `brew update` and then `brew upgrade --cask perilune`, so brew's progress and any question it asks show there; the next launch is the new version. Settings shows the same button once a check finds a newer version, and `install-update` in the palette does the same.
- Programs that ask for the background colour, as Neovim does to choose between its light and dark colours, are told the background rather than the text colour, so Neovim on a light theme is light. Asking for the cursor colour, or for palette colours 11 and 12, gets the right answer too.
- Opened from the Finder or the Dock on a Mac, Perilune gives its shells a UTF-8 `LANG` when none is set, from the language and region in System Settings, as Terminal.app does. Without one, tmux drew other scripts and emoji as underscores, and `ls` and `less` showed them as escapes. A `LANG` set in your shell's startup files still wins.
- Curly underlines, which Neovim uses for spelling and diagnostics, are drawn as waves rather than straight lines.

## 0.1.8 (2026-12-02)

- The visual bell flashes the padding around a pane's text too, not just the text.
- Saving and restoring the cursor (DECSC and DECRC) keeps origin mode with it, as xterm does.
- Tabs in a session's output stay tabs when you reattach, so text copied afterwards keeps them rather than spaces.
- Installed with Homebrew, Perilune's notice of a newer release says to run `brew upgrade --cask perilune`.
- Shells that run their first commands together on a fresh install, as a layout's panes can, no longer print "database is locked": setting up the new history database waits its turn.

## 0.1.7 (2026-12-02)

- Perilune answers DECRQSS for the current colours and attributes, scroll margins and cursor style, and the extended cursor report (`CSI ? 6 n`), which vim and some input libraries ask instead of falling back.
- The visual bell works: reverse-video mode (DECSCNM), which `flash` in xterm-256color's terminfo turns on for a moment, draws the screen inverted, so vim's `visualbell`, readline's visible bell and `tput flash` show.
- The older alternate screen modes 47 and 1047, and 1048, which saves the cursor, work as in xterm, for programs and scripts that use them rather than 1049.
- Inserting or deleting lines puts the cursor at the start of its line, as xterm does, so text a program writes next lands where it meant.
- Inside a scrolling region, moving the cursor up or down stops at the region's edge as in xterm, and in origin mode cursor moves and position reports count from the region's top instead of landing on the wrong line.
- Perilune answers XTVERSION (`CSI > q`) with its name and version, as xterm, kitty and Ghostty do, so programs that ask which terminal they are in get an answer.
- On macOS, `peri view` for a viewer the owner sent away says why it may not come back, rather than sometimes failing with "Invalid argument".

## 0.1.6 (2026-12-01)

- Perilune checks GitHub once a day for a newer release and says when one is out, once per version, with a View Release button. Check for Updates… in the Perilune menu checks at once, and `check_for_updates = false` under `[app]`, or the switch in Settings > Shell, turns the daily check off. Nothing is downloaded or installed.
- Perilune can be installed with Homebrew: `brew install --cask fuyu-myk/tap/perilune` installs the app and links `peri` onto your PATH.
- `peri plugin list` no longer warns about the folder that holds shell hook markers, and no plugin can be installed or removed under its name, `hooks`.

## 0.1.5 (2026-12-01)

- The macOS app is signed with a Developer ID and notarized by Apple, so it opens like any other app.
- On Linux, right-click menus for tabs and files are drawn in the window, and Orca and other AT-SPI screen readers can read Perilune's windows.
- When a window goes, or loses its session to another, while its shell waits for an answer to a terminal query, the session host answers instead. Fish no longer ignores typing for 10 seconds after a stalled pane comes back.
- Wasmtime, which runs plugins, is updated to 49.0.7 and url to 2.5.9 for security advisories.

## 0.1.4 (2026-11-12)

- On Linux, output that triggers watch is faster: a line is read only as far as it was written.
- A remote session that no pane attached to is ended even when its host is slow to answer.

## 0.1.3 (2026-11-11)

- Panes no longer turn into remote panes when the Mac's network name changes: session hosts remember the machine names they started under. Sessions started by 0.1.2 or earlier keep the old behaviour until they are restarted.

## 0.1.2 (2026-11-11)

- Remote tabs: New Remote Tab, or `peri ssh HOST`, opens a tab whose session runs on another machine over ssh. It keeps running there when the tab closes, reconnects on its own when the link drops, and comes back after a relaunch.
- Watching: Watch Session, or `peri view`, watches a session without taking it over, and its owner sees and manages its viewers.
- VoiceOver reads tabs, panes, the palette, prompts, sidebars and notices, and says when a command finishes.
- Triggers: `[[triggers]]` in config.toml colour, notify or mark the tab when output matches a regex.
- Sixel images show at the cursor like the other image kinds.
- Command blocks: each command's output folds to one row, Cmd-Shift-Up and Down select blocks, and hovering one offers copy, run again and fold.
- Copy mode (Cmd-Shift-X) selects and copies from the scrollback with vi keys, and `/` and `?` search.
- Broadcast input (Cmd-Shift-I) sends typing, pastes and dropped paths to every pane of the tab.
- Layouts: TOML files of tabs and splits, opened with `peri layout` or the palette, whose panes may run on other machines.
- Tabs keep names and join groups, as in Chrome, and both come back with the window.
- bash sessions load Perilune's shell integration, and Secure Keyboard Entry keeps other apps from reading what you type.
- New tabs and splits start in the home folder, and sessions opened from the Dock find tools set up in the login shell.

## 0.1.1 (2026-11-09)

- Startup, typing, reattach, prompt and throughput speed are checked against their targets on every push.

## 0.1.0 (2026-11-09)

- The first release. See the README for what Perilune does.
