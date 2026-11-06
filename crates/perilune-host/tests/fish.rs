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

#[test]
fn secrets_stay_out_of_history_and_ordinary_commands_are_kept() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");

    let token = format!("ghp_{}", "a1B2".repeat(9));
    terminal.type_line(&format!("echo {token} > /dev/null"));
    terminal.wait_for("kept out of history");
    terminal.type_line("echo ordinary-command");
    terminal.wait_for("ordinary-command\n");
    std::thread::sleep(Duration::from_millis(300));
    terminal.type_line("session history list --limit 5; echo end-of-(echo history)");
    let screen = terminal.wait_for("end-of-history\n");
    assert!(
        screen.lines().any(|line| line == "echo ordinary-command"),
        "{screen}"
    );
    assert_eq!(
        screen.matches(&token).count(),
        1,
        "only the typed line shows the token:\n{screen}"
    );
    terminal.type_line("exit");
}

#[test]
fn project_settings_apply_only_after_trust_and_undo_on_leave() {
    let (root, paths) = sandbox();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join(".perilune.toml"),
        "[env]\nDEMO_GREETING = \"hello there\"\n",
    )
    .unwrap();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");

    terminal.type_line(&format!("cd {}", project.display()));
    terminal.wait_for("untrusted");
    terminal.type_line("echo \"greeting=[$DEMO_GREETING]\"");
    terminal.wait_for("greeting=[]");
    terminal.type_line("trust allow --yes");
    terminal.wait_for("Trusted");
    terminal.type_line("echo \"greeting=[$DEMO_GREETING]\"");
    terminal.wait_for("greeting=[hello there]");
    terminal.type_line("cd ..; echo \"after=[$DEMO_GREETING]\"");
    terminal.wait_for("after=[]");
    terminal.type_line("exit");
}
