//! Drives Neovim through a real session and checks the screen as the app's terminal core
//! renders it against Neovim's own. Skipped when nvim is missing.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use support::{VirtualTerminal, sandbox, start_shell};

/// How long output must stop for before the screen is taken as drawn.
const QUIET: Duration = Duration::from_millis(400);

fn nvim() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("nvim"))
        .find(|path| path.is_file())
}

/// Each row as Neovim itself has drawn it, trailing blanks left off.
fn drawn_by_nvim(nvim: &Path, socket: &Path) -> String {
    let rows = "join(map(range(1, &lines), {_, row -> join(map(range(1, &columns), \
                {_, column -> screenstring(row, column)}), '')}), \"\\n\")";
    let output = Command::new(nvim)
        .arg("--server")
        .arg(socket)
        .arg("--remote-expr")
        .arg(rows)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_window_beside_another_scrolls_between_margins_as_neovim_draws_it() {
    let Some(nvim) = nvim() else {
        eprintln!("skipping: no nvim on PATH");
        return;
    };
    let (root, paths) = sandbox();
    let file = root.path().join("lines.txt");
    let lines: String = (1..=300).map(|n| format!("line {n}\n")).collect();
    std::fs::write(&file, lines).unwrap();
    let Some(id) = start_shell(&paths, root.path(), "/bin/sh".into()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    let socket = root.path().join("nvim.sock");
    terminal.type_line(&format!(
        "{} --clean -n --listen {} {}",
        nvim.display(),
        socket.display(),
        file.display()
    ));
    terminal.wait_for("line 28");
    terminal.send(b":vsplit\r");
    terminal.settle(QUIET);

    terminal.record_output();
    // A line at a time, which Neovim scrolls, then a jump, which it may redraw.
    for keys in [&b"\x05"[..], b"\x05", b"\x05", b"\x19", b"12\x05"] {
        terminal.send(keys);
        terminal.settle(QUIET);
        assert_eq!(terminal.text(), drawn_by_nvim(&nvim, &socket));
    }
    let output = terminal.recorded();
    let set = |sequence: &[u8]| {
        output
            .windows(sequence.len())
            .any(|bytes| bytes == sequence)
    };
    assert!(
        set(b"\x1b[?69h") && set(b"\x1b[?69l"),
        "Neovim scrolled the window between margins"
    );
    assert_eq!(terminal.term().margins(), None);
    terminal.send(b":qa!\r");
}
