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

#[test]
fn zsh_prints_the_fetch_summary_once_when_enabled() {
    let (root, paths) = sandbox();
    std::fs::write(
        &paths.config_file,
        "[fetch]\non_new_session = true\nart = \"fetch-art\"\nfields = [\"kernel\"]\n",
    )
    .unwrap();
    let Some(id) = start_shell(&paths, root.path(), PathBuf::from("/bin/zsh")) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    let screen = terminal.wait_for("❯");
    assert_eq!(screen.matches("fetch-art").count(), 1, "{screen}");
    assert!(
        screen
            .lines()
            .any(|line| line.starts_with("fetch-art    Kernel ")),
        "{screen}"
    );
    assert!(
        !screen.contains("✘"),
        "loading the plugin succeeded:\n{screen}"
    );
    terminal.type_line("exit");
}

#[test]
fn zsh_previews_destructive_commands_before_running_them() {
    let (root, paths) = sandbox();
    let doomed = root.path().join("doomed");
    std::fs::create_dir_all(doomed.join("inner")).unwrap();
    std::fs::write(doomed.join("inner/file.txt"), "keep me").unwrap();
    let Some(id) = start_shell(&paths, root.path(), PathBuf::from("/bin/zsh")) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");

    terminal.type_line("\\rm -r doomed");
    terminal.wait_for("Enter runs it");
    terminal.send(b"\x03");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(doomed.exists(), "cancelling kept the files");
    assert!(!terminal.text().contains("peri:"), "{}", terminal.text());

    terminal.send(b"\r");
    terminal.wait_for("Enter runs it");
    terminal.send(b"\r");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while doomed.exists() && std::time::Instant::now() < deadline {
        terminal.pump(std::time::Duration::from_millis(50));
    }
    assert!(
        !doomed.exists(),
        "confirming ran the command:\n{}",
        terminal.text()
    );
    terminal.type_line("exit");
}
