# Vendored alacritty_terminal

This is alacritty_terminal 0.26.0 as published on crates.io (alacritty commit
94e7c8874e526b1e67b349d9ba30ddf81669119e, folder `alacritty_terminal/`), under the
Apache-2.0 licence in `LICENSE-APACHE`. Perilune keeps it here to fix and extend the terminal
model where it lives, rather than around it. Each file changed here says so at its top.

## Local changes

- `tests/` (46 MB of alacritty's reference recordings) and its `[[test]]` target are left out.
- `rustfmt.toml` holds alacritty's formatting settings that stable rustfmt knows. Nine asserts
  in the tests of `src/selection.rs` are laid out differently, as stable rustfmt has no
  `overflow_delimited_expr`.

## Updating

Diff the crates.io source of the version this was taken from against the new one, apply that
diff here, and keep the list above current. While vendored, alacritty_terminal is not checked
by `cargo deny`: watch its releases and the RustSEC advisory database instead.
