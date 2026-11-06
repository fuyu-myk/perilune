//! Drives fish with the Perilune plugin through a real session and asserts on the
//! screen as the app's terminal core renders it. Skipped when fish or peri is missing.

mod support;

use std::time::Duration;

use support::{VirtualTerminal, sandbox, start_fish};

#[test]
fn the_plugin_draws_the_two_line_prompt_and_collapses_old_ones() {
    let (root, paths) = sandbox();
    let work = root.path().join("project");
    std::fs::create_dir_all(&work).unwrap();
    let Some(id) = start_fish(&paths, &work) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);

    let screen = terminal.wait_for("❯");
    assert!(
        screen.contains("project"),
        "the info line shows the directory:\n{screen}"
    );

    terminal.type_line("false");
    let screen = terminal.wait_for("✘ 1");
    let prompts = screen.lines().filter(|line| line.starts_with('❯')).count();
    assert_eq!(
        prompts, 2,
        "the old prompt collapsed to one line:\n{screen}"
    );
    assert!(screen.lines().any(|line| line == "❯ false"), "{screen}");

    terminal.type_line("exit");
}

#[test]
fn z_jumps_to_a_recently_visited_directory() {
    let (root, paths) = sandbox();
    let target = root.path().join("deep/nested/target-dir");
    std::fs::create_dir_all(&target).unwrap();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");

    terminal.type_line(&format!("cd {}; cd /", target.display()));
    terminal.wait_for("❯ cd");
    std::thread::sleep(Duration::from_millis(500));
    terminal.type_line("z target; pwd");
    terminal.wait_for("target-dir\n");
    terminal.type_line("exit");
}
