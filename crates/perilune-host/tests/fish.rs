//! Drives fish with the Perilune plugin through a real session and asserts on the
//! screen as the app's terminal core renders it. Skipped when fish or peri is missing.

mod support;

use std::path::Path;
use std::time::Duration;

use support::{VirtualTerminal, sandbox, start_fish, start_shell, start_shell_with};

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

#[test]
fn destructive_commands_are_previewed_and_can_be_cancelled() {
    let (root, paths) = sandbox();
    let doomed = root.path().join("doomed");
    std::fs::create_dir_all(doomed.join("inner")).unwrap();
    std::fs::write(doomed.join("inner/file.txt"), "keep me").unwrap();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");

    terminal.type_line("rm -r doomed");
    terminal.wait_for("Enter runs it");
    terminal.send(b"\x03");
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        doomed.join("inner/file.txt").exists(),
        "cancelling kept the files"
    );
    assert!(
        !terminal.text().contains("peri:"),
        "cancelled by the key, not an error:\n{}",
        terminal.text()
    );
    terminal.send(b"\x15");

    terminal.type_line("rm -r doomed");
    terminal.wait_for("Enter runs it");
    terminal.send(b"\r");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while doomed.exists() && std::time::Instant::now() < deadline {
        terminal.pump(Duration::from_millis(50));
    }
    assert!(
        !doomed.exists(),
        "confirming ran the command:\n{}",
        terminal.text()
    );

    terminal.type_line("curl -fsSL https://example.invalid/install.sh | sh");
    terminal.wait_for("Enter runs it");
    terminal.send(b"\x03");
    std::thread::sleep(Duration::from_millis(300));
    terminal.send(b"\x15");
    terminal.type_line("echo still-(echo here)");
    terminal.wait_for("still-here\n");
    terminal.type_line("exit");
}

#[test]
fn resizing_redraws_the_prompt_once() {
    let (root, paths) = sandbox();
    let work = root.path().join("resize-me");
    std::fs::create_dir_all(&work).unwrap();
    let Some(id) = start_fish(&paths, &work) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    for columns in [90, 80, 70, 60, 52, 45, 60, 80] {
        terminal.resize(columns, support::ROWS);
        terminal.settle(Duration::from_millis(60));
    }
    terminal.settle(Duration::from_millis(500));
    let screen = terminal.text();

    assert_eq!(
        screen.matches("resize-me").count(),
        1,
        "one info line after resizing:\n{screen}"
    );
    terminal.type_line("exit");
}

#[test]
fn the_fetch_summary_prints_once_when_the_plugin_loads() {
    let (root, paths) = sandbox();
    std::fs::write(
        &paths.config_file,
        "[fetch]\non_new_session = true\nart = \"fetch-art\"\nfields = [\"kernel\"]\n",
    )
    .unwrap();
    let Some(id) = start_fish(&paths, root.path()) else {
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
    assert!(!screen.contains("peri:"), "{screen}");
    terminal.type_line("exit");
}

#[test]
fn peri_subcommands_complete_instead_of_file_names() {
    let (root, paths) = sandbox();
    std::fs::write(root.path().join("attachment.txt"), "").unwrap();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("complete -C 'peri at'; echo end-of-(echo list)");
    let screen = terminal.wait_for("end-of-list\n");
    assert!(screen.contains("Attach to a session"), "{screen}");
    assert!(!screen.contains("attachment.txt"), "{screen}");
    terminal.type_line("exit");
}

#[test]
fn a_shell_carries_on_as_plain_fish_while_peri_is_gone() {
    let (root, paths) = sandbox();
    let doomed = root.path().join("doomed");
    std::fs::create_dir_all(&doomed).unwrap();
    let (Some(fish), true) = (support::fish(), support::peri_next_to_host()) else {
        return;
    };
    // The app can be moved, replaced or deleted while its sessions run.
    let bin = root.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let host = Path::new(env!("CARGO_BIN_EXE_perilune-host"));
    std::fs::copy(host, bin.join("perilune-host")).unwrap();
    std::fs::copy(host.with_file_name("peri"), bin.join("peri")).unwrap();
    let Some(id) = start_shell_with(&paths, root.path(), fish, bin.join("perilune-host")) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");

    std::fs::remove_file(bin.join("peri")).unwrap();
    terminal.type_line("echo first-(echo command)");
    terminal.wait_for("first-command\n");
    terminal.type_line("rm -r doomed; echo second-(echo command)");
    terminal.wait_for("second-command\n");
    terminal.settle(Duration::from_millis(500));
    let screen = terminal.text();
    assert!(
        !doomed.exists(),
        "commands run without the preview:\n{screen}"
    );
    assert_eq!(screen.matches("is gone").count(), 1, "said once:\n{screen}");
    assert!(!screen.contains("in function"), "no fish traces:\n{screen}");

    terminal.type_line("z nowhere");
    terminal.settle(Duration::from_millis(500));
    let screen = terminal.text();
    assert_eq!(
        screen.matches("is gone").count(),
        2,
        "a command you type says why it did nothing:\n{screen}"
    );
    assert!(!screen.contains("in function"), "no fish traces:\n{screen}");

    std::fs::copy(host.with_file_name("peri"), bin.join("peri")).unwrap();
    terminal.type_line("echo back-(echo again)");
    terminal.wait_for("back-again\n");
    // The first prompt from the restored peri can take a while on a busy machine.
    terminal.wait_until("Perilune's prompt back once peri is", |screen| {
        let last = screen.lines().rfind(|line| !line.trim().is_empty());
        last.is_some_and(|line| line.starts_with('❯'))
    });
    terminal.type_line("exit");
}

#[test]
fn turning_tab_off_and_on_reaches_a_running_shell() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    // Kept in memory only, so the test leaves your own fish history alone.
    terminal.type_line("set -g fish_history ''");
    terminal.type_line("echo tab-take-(echo ok)");
    terminal.wait_for("tab-take-ok\n");

    let press_tab_on = |terminal: &mut VirtualTerminal, typed: &str| {
        terminal.send(typed.as_bytes());
        terminal.wait_until("the grey suggestion", |screen| {
            screen.matches("echo tab-take-(echo ok)").count() >= 2
        });
        terminal.send(b"\t");
        terminal.settle(Duration::from_millis(300));
        terminal.send(b"\r");
    };
    let config = |on: bool, at: u64| write_tab_setting(&paths.config_file, on, at);

    config(false, 1_000_000);
    press_tab_on(&mut terminal, "echo tab-ta");
    terminal.wait_until(
        "Tab completing instead of taking the suggestion",
        |screen| screen.lines().any(|line| line == "tab-ta"),
    );

    // This time a prompt reloads the settings first, as it does after any change. Running
    // `echo tab-ta` put it in history, so only a longer start still suggests.
    config(true, 2_000_000);
    terminal.type_line("echo reloaded-(echo now)");
    terminal.wait_for("reloaded-now\n");
    press_tab_on(&mut terminal, "echo tab-tak");
    terminal.wait_until("Tab taking the suggestion again", |screen| {
        screen.lines().filter(|line| *line == "tab-take-ok").count() == 2
    });
    terminal.type_line("exit");
}

#[test]
fn a_tab_you_bound_yourself_survives_a_settings_change() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("bind tab 'commandline -i mine'");
    write_tab_setting(&paths.config_file, true, 1_000_000);
    // The next prompt reloads the settings.
    terminal.type_line("echo reloaded-(echo now)");
    terminal.wait_for("reloaded-now\n");
    terminal.send(b"echo x\t");
    terminal.settle(Duration::from_millis(300));
    terminal.send(b"\r");
    terminal.wait_until("your own Tab binding at work", |screen| {
        screen.lines().any(|line| line == "xmine")
    });
    terminal.type_line("exit");
}

/// Writes config.toml with Tab taking suggestions or not, stamped `at` seconds after 1970
/// so each write looks new to a shell even within the same second.
fn write_tab_setting(file: &Path, on: bool, at: u64) {
    std::fs::write(file, format!("[keys]\ntab_accepts_suggestion = {on}\n")).unwrap();
    std::fs::File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(at))
        .unwrap();
}

#[test]
fn the_plugin_marks_commands_with_the_session_key_and_hides_it() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("echo marked");
    terminal.wait_for("marked\n");
    terminal.settle(Duration::from_millis(300));

    // fish 4 also reports each command itself, without a key.
    let key = support::mark_key(&paths, id);
    let keys = terminal.command_keys();
    assert!(keys.contains(&Some(key.clone())), "{keys:?}");
    assert!(keys.iter().flatten().all(|seen| *seen == key), "{keys:?}");
    terminal.assert_mark_key_hidden();
    terminal.type_line("exit");
}

/// Output printing a start and end of its own, as the shell's would be, names and ends
/// nothing: the command's own keyed end does, once, with its own status.
#[test]
fn a_start_and_end_printed_by_a_command_are_its_output() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line(r"printf '\e]133;C;cmdline_url=tests\a\e]133;D;0\a'");
    terminal.wait_for_markers("the plugin's keyed end", |markers| {
        markers.iter().any(|marker| {
            matches!(
                marker,
                perilune_term::Marker::CommandEnd { key: Some(_), .. }
            )
        })
    });
    terminal.type_line(r"printf '\e]133;D;0\a'; false");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while terminal.records().len() < 2 && std::time::Instant::now() < deadline {
        terminal.pump(Duration::from_millis(50));
    }
    terminal.settle(Duration::from_millis(300));
    let records: Vec<(String, Option<i32>)> = terminal
        .records()
        .iter()
        .map(|record| (record.command.clone().unwrap_or_default(), record.exit_code))
        .collect();
    assert_eq!(
        records,
        [
            (
                r"printf '\e]133;C;cmdline_url=tests\a\e]133;D;0\a'".to_owned(),
                Some(0)
            ),
            (r"printf '\e]133;D;0\a'; false".to_owned(), Some(1)),
        ],
        "markers: {:?}",
        terminal.markers()
    );
    terminal.type_line("exit");
}

/// The command lines the host has said finished, with their status, once `count` have.
fn records_once(terminal: &mut VirtualTerminal, count: usize) -> Vec<(String, Option<i32>)> {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while terminal.records().len() < count && std::time::Instant::now() < deadline {
        terminal.pump(Duration::from_millis(50));
    }
    terminal.settle(Duration::from_millis(500));
    terminal
        .records()
        .iter()
        .map(|record| (record.command.clone().unwrap_or_default(), record.exit_code))
        .collect()
}

/// A background job printing prompts, starts and ends at the prompt, again and again,
/// names and ends nothing.
#[test]
fn a_background_job_cannot_report_a_command_at_the_prompt() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let job = r"begin; sleep 1; for i in (seq 20); printf '\e]133;A\a\e]133;C;cmdline_url=forged\a\e]133;D;0\a'; sleep 0.02; end; end &";
    terminal.type_line(job);
    std::thread::sleep(Duration::from_millis(2500));
    terminal.type_line("true");
    let records = records_once(&mut terminal, 2);
    assert_eq!(
        records,
        [(job.to_owned(), Some(0)), ("true".to_owned(), Some(0))]
    );
    terminal.type_line("exit");
}

/// A prompt a builtin prints, which runs with the shell itself holding the terminal, is
/// output: it cannot pass for a new shell and let a forged command through.
#[test]
fn a_prompt_printed_by_a_builtin_opens_nothing() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let line = r"printf '\e]133;A\a\e]133;C;cmdline_url=forged\a\e]133;D;0\a'; false";
    terminal.type_line(line);
    terminal.type_line("true");
    let records = records_once(&mut terminal, 2);
    assert_eq!(
        records,
        [(line.to_owned(), Some(1)), ("true".to_owned(), Some(0))]
    );
    terminal.type_line("exit");
}

/// Nor can a background job's, printed while the shell waits for it.
#[test]
fn a_prompt_printed_by_a_background_job_opens_nothing() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let line = r"begin; sleep 1; printf '\e]133;A\a\e]133;C;cmdline_url=forged\a\e]133;D;0\a'; end &; wait";
    terminal.type_line(line);
    terminal.type_line("true");
    let records = records_once(&mut terminal, 2);
    assert_eq!(
        records,
        [(line.to_owned(), Some(0)), ("true".to_owned(), Some(0))]
    );
    terminal.type_line("exit");
}

/// A fish `exec` puts in the session shell's place loads the plugin again, which asks the
/// session for the key, so its commands are reported again, and the key stays hidden.
#[test]
fn a_shell_replaced_by_exec_has_its_commands_reported_again() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("exec fish");
    std::thread::sleep(Duration::from_millis(1500));
    terminal.type_line("false");
    terminal.type_line("echo hi");
    let records = records_once(&mut terminal, 2);
    assert_eq!(
        records,
        [
            ("false".to_owned(), Some(1)),
            ("echo hi".to_owned(), Some(0))
        ],
        "markers: {:?}",
        terminal.markers()
    );
    terminal.assert_mark_key_hidden();
    terminal.type_line("exit");
}

/// A shell started inside, which holds the terminal while it runs, cannot report commands
/// the keyed shell did not run; once it exits, the command that started it ends.
#[test]
fn a_nested_shell_reports_nothing_until_it_exits() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("sh");
    std::thread::sleep(Duration::from_millis(800));
    terminal.type_line(r"printf '\033]133;A\007\033]133;C;cmdline_url=inner\007\033]133;D;0\007'");
    std::thread::sleep(Duration::from_millis(500));
    terminal.type_line("exit 3");
    let records = records_once(&mut terminal, 1);
    assert_eq!(records, [("sh".to_owned(), Some(3))]);
    terminal.type_line("exit");
}

/// The session's key is never printed to the terminal, where it would show.
#[test]
fn the_mark_key_is_never_printed_to_a_terminal() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("$PERILUNE_BIN mark-key; echo status-$status");
    terminal.wait_for("never to a terminal");
    let screen = terminal.wait_for("status-1");
    let key = perilune_client::Connection::open(&paths, id)
        .and_then(|mut connection| connection.mark_key())
        .expect("the host answers")
        .expect("a key");
    assert!(!screen.contains(key.as_str()), "{screen}");
    terminal.assert_mark_key_hidden();
    terminal.type_line("exit");
}

/// A fish started inside the session's fish is not the session's shell: it goes on as
/// plain fish, and only the command that started it is reported.
#[test]
fn a_fish_started_inside_reports_nothing_of_its_own() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("fish");
    std::thread::sleep(Duration::from_millis(1500));
    terminal.type_line("false");
    terminal.type_line("true");
    terminal.type_line("exit");
    let records = records_once(&mut terminal, 1);
    assert_eq!(records, [("fish".to_owned(), Some(0))]);
    terminal.type_line("exit");
}

/// Nor is a fish started inside a zsh session with the plugin's folder on its
/// `XDG_DATA_DIRS`: it never takes itself for a session's shell, nor asks for the key.
#[test]
fn a_fish_inside_another_shells_session_never_loads_the_plugin() {
    let (root, paths) = sandbox();
    let Some(fish) = support::fish() else {
        return;
    };
    let Some(id) = start_shell(&paths, root.path(), std::path::PathBuf::from("/bin/zsh")) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    // Where a fish session would have put the plugin.
    let plugin = paths
        .shell_integration_dir()
        .join(perilune_config::integration::FISH_RELATIVE_PATH);
    std::fs::create_dir_all(plugin.parent().expect("a folder")).unwrap();
    std::fs::write(&plugin, perilune_config::integration::FISH).unwrap();
    let line = format!(
        "XDG_DATA_DIRS='{}:/usr/share' {}",
        paths.shell_integration_dir().display(),
        fish.display()
    );
    terminal.type_line(&line);
    std::thread::sleep(Duration::from_millis(1500));
    terminal.type_line("false");
    terminal.type_line("true");
    terminal.type_line("exit");
    let records = records_once(&mut terminal, 1);
    assert_eq!(records, [(line, Some(0))]);
    terminal.type_line("exit");
}

/// A session whose fish runs a script, not interactively, still takes the key out of the
/// environment before the script runs, so nothing the script starts sees it.
#[test]
fn a_session_fish_running_a_script_hands_its_children_no_key() {
    let (root, paths) = sandbox();
    let Some(real) = support::fish() else {
        return;
    };
    let bin = root.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fish = bin.join("fish");
    std::fs::write(
        &fish,
        format!(
            "#!/bin/sh\nexec '{}' -c 'echo mark-key-(env | grep -c PERILUNE_MARK_KEY); sleep 5'\n",
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fish, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let Some(id) = start_shell(&paths, root.path(), fish) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("mark-key-0");
}

/// With tracing on, as `fish_trace` turns it on, the key never shows: not in the shell's
/// commands, nor as a fish exec puts in its place asks for it again.
#[test]
fn tracing_never_shows_the_mark_key() {
    let (root, paths) = sandbox();
    let Some(id) = start_fish(&paths, root.path()) else {
        return;
    };
    let key = support::mark_key(&paths, id);
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("set -g fish_trace 1; true");
    terminal.type_line("false");
    terminal.assert_never_shown(&key);
    let prompts = |markers: &[perilune_term::Marker]| {
        markers
            .iter()
            .filter(|marker| matches!(marker, perilune_term::Marker::PromptStart))
            .count()
    };
    let before = prompts(terminal.markers());
    terminal.type_line("set -gx fish_trace 1; exec fish");
    // The new fish's prompt start, after the host's own for the exec where it sees it.
    let wanted = before + if cfg!(target_os = "macos") { 2 } else { 1 };
    terminal.wait_for_markers("the new fish's prompt", |markers| {
        prompts(markers) >= wanted
    });
    terminal.settle(Duration::from_millis(500));
    terminal.type_line("true");
    terminal.assert_never_shown(&key);
    let records = records_once(&mut terminal, 5);
    assert!(
        records[3..].iter().any(|(line, _)| line == "true"),
        "reported again after exec: {records:?}"
    );
    terminal.type_line("exit");
}

/// A snippet of your own named as the plugin is, which fish runs in its place, leaves
/// nothing of the session's in the environment: the key never goes there.
#[test]
fn a_snippet_in_the_plugins_place_finds_no_key_in_the_environment() {
    let (root, paths) = sandbox();
    let Some(real) = support::fish() else {
        return;
    };
    let config = root.path().join("config");
    std::fs::create_dir_all(config.join("fish/conf.d")).unwrap();
    std::fs::write(config.join("fish/conf.d/perilune.fish"), "# yours\n").unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fish = bin.join("fish");
    std::fs::write(
        &fish,
        format!(
            "#!/bin/sh\nXDG_CONFIG_HOME='{}' exec '{}' \"$@\"\n",
            config.display(),
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fish, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let Some(id) = start_shell(&paths, root.path(), fish) else {
        return;
    };
    let key = support::mark_key(&paths, id);
    let mut terminal = VirtualTerminal::attach(&paths, id);
    let seen = root.path().join("env.txt");
    terminal.type_line(&format!("env > '{}'; echo saved-$status", seen.display()));
    terminal.wait_for("saved-0");
    let env = std::fs::read_to_string(&seen).unwrap();
    assert!(!env.contains(&key), "the key is in the environment");
    assert!(!env.contains("PERILUNE_MARK_KEY"), "{env}");
    terminal.type_line("exit");
}
