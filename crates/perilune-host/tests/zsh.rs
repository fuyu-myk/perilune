//! Drives zsh with the Perilune plugin through a real session. Skipped when peri is missing.

mod support;

use std::path::PathBuf;

use support::{VirtualTerminal, sandbox, start_shell};

#[test]
fn zsh_gets_the_prompt_and_markers_without_editing_user_files() {
    let (root, paths) = sandbox();
    let Some(id) = start_shell(&paths, root.path(), PathBuf::from("/bin/zsh")) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("false");
    let screen = terminal.wait_for("✘ 1");
    assert!(
        screen.lines().any(|line| line == "❯ false"),
        "the finished prompt collapsed:\n{screen}"
    );
    terminal.type_line("echo zdotdir=${ZDOTDIR:-unset}");
    terminal.wait_for("zdotdir=");
    let screen = terminal.text();
    let injected = paths.shell_integration_dir().join("zsh");
    assert!(
        !screen.contains(&injected.display().to_string()),
        "ZDOTDIR was restored:\n{screen}"
    );
    terminal.type_line("exit");
}
