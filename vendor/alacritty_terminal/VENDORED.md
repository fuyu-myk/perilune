# Vendored alacritty_terminal

This is alacritty_terminal 0.26.0 as published on crates.io (alacritty commit
94e7c8874e526b1e67b349d9ba30ddf81669119e, folder `alacritty_terminal/`), under the
Apache-2.0 licence in `LICENSE-APACHE`. Perilune keeps it here to fix and extend the terminal
model where it lives, rather than around it. Each file changed here says so at its top.

## Local changes

- `tests/` (46 MB of alacritty's reference recordings) and its `[[test]]` target are left out.
- The pty, event loop, `sync` and `thread` modules are removed, with the dependencies only
  they used, since Perilune runs its own ptys: `src/tty/`, `src/event_loop.rs`, `src/sync.rs`,
  `src/thread.rs`, and home, libc, parking_lot, polling, rustix, rustix-openpty, signal-hook,
  miow, piper and windows-sys.
- `rustfmt.toml` holds alacritty's formatting settings that stable rustfmt knows. Nine asserts
  in the tests of `src/selection.rs` are laid out differently, as stable rustfmt has no
  `overflow_delimited_expr`.
- `src/term/mod.rs`: moving the cursor up or down (CUU, CUD, CPL, CNL) stops at the scrolling
  region's margins from inside it, as xterm does; moving along the line (CHA, HPA) keeps the
  cursor on its line in origin mode, where the region's top was counted twice; and the cursor
  report (CPR) counts lines from the region's top in origin mode.
- `src/term/mod.rs`: inserting or deleting lines (IL, DL) inside the scrolling region puts the
  cursor at the start of its line, as a VT510 and xterm do.
- `src/term/mod.rs`: xterm's alternate screen modes 47 and 1047 (cleared on leaving) and the
  cursor save mode 1048 work, and DECRQM reports 47 and 1047; only 1049 did before.
- `src/term/mod.rs`: reverse video for the whole screen (DECSCNM, mode 5) is kept as
  `TermMode::REVERSE_VIDEO`, reported by DECRQM and cleared by a reset; Perilune draws it.
- `src/term/mod.rs`: mode 2031, which asks to be told when the colours turn from dark to light
  or back, is kept as `TermMode::COLOR_SCHEME_UPDATES` and reported by DECRQM; Perilune
  sends the notices.
- `src/term/cell.rs`, `src/term/mod.rs`: overline is kept as `Flags::OVERLINE`, set and reset by
  Perilune's own private mode `OVERLINE` (53053), which Perilune's screen feeds in place of
  SGR 53 and 55, since vte drops them.
- `src/event.rs`: `Event::ColorSchemeRequest`, which Perilune's screen sends for `CSI ? 996 n`.
- `src/term/mod.rs`, `src/event.rs`: mode 2048, which asks for the size in band, is kept as
  `TermMode::IN_BAND_RESIZE` and reported by DECRQM; setting it sends
  `Event::SizeReportRequest`, and Perilune's session host sends the reports.
- `src/term/mod.rs`, `Cargo.toml`: mode 2027 is kept as `TermMode::GRAPHEME_CLUSTERS` and
  reported by DECRQM. While set, a character that continues the grapheme cluster before the
  cursor, by unicode-segmentation's reading of UAX 29, joins its cell, up to 32 joined to its
  first, and an emoji presentation selector or a flag's second regional indicator widens a
  narrow cluster to two cells, moving it to the next line when it ends this one.
- `src/term/mod.rs`: `inactive_grid()` and `scroll_region()` read the screen not in use and the
  scrolling region without changing anything; a region set past the bottom of the screen is
  ignored, as xterm ignores it, rather than left empty; and a cursor restored above the region
  in origin mode is reported on its first row rather than row 0 or less.
- `src/grid/mod.rs`, `src/term/mod.rs`: saving the cursor (DECSC, mode 1048 and entering mode
  1049) keeps origin mode with it in `Cursor::origin`, and restoring it, leaving mode 1049
  included, brings origin mode back, as a VT510 and xterm do; the cursor in use keeps no mode
  of its own.
- `src/term/margins.rs`, `src/term/mod.rs`: mode 69 (DECLRMM) is kept as
  `TermMode::LEFT_RIGHT_MARGINS` and reported by DECRQM; leaving it, a resize or a reset clears
  the margins. vte drops DECSLRM's values, so Perilune's screen feeds `CSI left ; right s` as
  its own private mode `MARGINS_FOLLOW` (53069), then the values as `CSI left ; right r`, which
  sets the margins while mode 69 is on and saves the cursor while it is off. As xterm does:
  from between the margins, text wraps from the right one to the left one, the cursor stops at
  them, a line feed, reverse index, SU or SD at the region's edge scrolls only the columns
  between them, and IL, DL, ICH and DCH work only between them; CR goes to the left margin
  from it or right of it, and origin mode addresses columns from it, CUP, CHA, HPA, VPA and
  cursor reports alike. In insert mode a character written outside them pushes nothing, and
  DECALN and DECCOLM clear them. A row wraps on only where it reaches the edge and the text
  goes on from the first column.
- `src/term/mod.rs`: DCH deleting more characters than there are from the cursor on blanks
  only from the cursor, rather than also cells before it.
- `src/term/mod.rs`, `src/term/margins.rs`: ICH, DCH and insert mode clear a wide character
  they would cut in two, at the cursor, the cells moved out or the right margin, rather than
  move one half; insert mode shifts cells as ICH does.
- `src/term/mod.rs`: CBT with no tab stop before the cursor goes to the edge, or to the left
  margin in origin mode, rather than staying.
- `src/term/mod.rs`: pushing a kitty keyboard mode onto a full stack drops the stack's oldest
  mode, where it took one from the title stack and panicked when that was empty.
- `src/term/mod.rs`: modifyOtherKeys (`CSI > 4 ; level m`) is kept as two modes and
  reported to `CSI ? 4 m`.
- `Cargo.toml`: `resolver` is left out, as the workspace's applies to a member.

## Updating

Diff the crates.io source of the version this was taken from against the new one, apply that
diff here, and keep the list above current. While vendored, alacritty_terminal is not checked
by `cargo deny`: watch its releases and the RustSEC advisory database instead.
