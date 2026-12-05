//! Drives bash with the Perilune plugin through a real session, once for each bash on this
//! machine, as older ones such as macOS's /bin/bash work differently. Skipped when peri is
//! missing.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use perilune_term::Marker;
use support::{VirtualTerminal, sandbox, start_login_shell, start_shell, start_shell_with};

/// A `bash` running `real` with its home and history in the sandbox, so the test reads
/// none of your startup files and leaves your history alone.
fn sandboxed_bash(root: &Path, real: &Path) -> PathBuf {
    let home = root.join("home");
    let bin = root.join("bin");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let bash = bin.join("bash");
    perilune_testkit::write_script(
        &bash,
        &format!(
            "#!/bin/sh\nHOME='{}' HISTFILE='{}' exec '{}' \"$@\"\n",
            home.display(),
            home.join(".bash_history").display(),
            real.display()
        ),
    );
    bash
}

fn home(root: &Path) -> PathBuf {
    root.join("home")
}

#[test]
fn bash_gets_the_prompt_and_marks_without_editing_user_files() {
    for (bash, modern) in support::bashes() {
        prompt_and_marks(&bash, modern);
    }
}

fn prompt_and_marks(real: &Path, modern: bool) {
    let (root, paths) = sandbox();
    let work = root.path().join("project");
    std::fs::create_dir_all(&work).unwrap();
    let bash = sandboxed_bash(root.path(), real);
    // Like macOS's /etc/zshrc outside Terminal.app, this .bashrc ends in a failed test.
    std::fs::write(
        home(root.path()).join(".bashrc"),
        "echo bashrc-ran\n[[ -f ~/.aliases ]] && . ~/.aliases\n",
    )
    .unwrap();
    let Some(id) = start_shell(&paths, &work, bash) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    let screen = terminal.wait_for("❯");
    assert!(
        screen.contains("bashrc-ran"),
        "{real:?} read ~/.bashrc:\n{screen}"
    );
    assert!(
        !screen.contains('✘'),
        "{real:?} has run no command yet:\n{screen}"
    );

    terminal.type_line("false");
    let screen = terminal.wait_for("✘ 1");
    assert!(
        screen.lines().any(|line| line == "❯ false"),
        "{real:?}:\n{screen}"
    );
    // "fetch" is among the names that ask peri, which finds nothing to show.
    terminal.type_line("echo fetched");
    terminal.wait_for("fetched\n");
    if modern {
        // The earlier prompts collapse as bash redraws, which can land just after the
        // output does.
        let screen = terminal.wait_until("each finished prompt collapsed", |text| {
            text.contains("fetched\n") && text.matches("project").count() == 1
        });
        assert!(
            screen.lines().any(|line| line == "❯ echo fetched"),
            "{real:?}:\n{screen}"
        );
    }
    terminal.type_line("true");
    terminal.wait_for_markers("the third command's end", |markers| {
        let ends = markers
            .iter()
            .filter(|marker| matches!(marker, Marker::CommandEnd { .. }));
        ends.count() == 3
    });
    let markers = terminal.markers();
    let commands: Vec<_> = markers
        .iter()
        .filter_map(|marker| match marker {
            Marker::CommandStart { command, .. } => Some(command.as_deref()),
            _ => None,
        })
        .collect();
    let ends: Vec<_> = markers
        .iter()
        .filter_map(|marker| match marker {
            Marker::CommandEnd { exit_code, .. } => Some(*exit_code),
            _ => None,
        })
        .collect();
    assert_eq!(
        commands,
        [Some("false"), Some("echo fetched"), Some("true")],
        "{real:?}"
    );
    assert_eq!(ends, [Some(1), Some(0), Some(0)], "{real:?}");
    let count = |wanted: &Marker| markers.iter().filter(|marker| *marker == wanted).count();
    assert!(count(&Marker::PromptStart) >= 3, "{real:?}: {markers:?}");
    assert!(count(&Marker::InputStart) >= 3, "{real:?}: {markers:?}");
    let key = support::mark_key(&paths, id);
    assert_eq!(terminal.command_keys(), vec![Some(key); 3], "{real:?}");
    terminal.assert_mark_key_hidden();

    terminal.type_line(
        "echo plugin=${PERILUNE_BASH_PLUGIN:-unset} login=${PERILUNE_BASH_LOGIN:-unset}",
    );
    terminal.wait_for("plugin=unset login=unset");
    terminal.type_line("exit");
}

#[test]
fn the_working_directory_reaches_the_terminal() {
    for (bash, _) in support::bashes() {
        working_directory(&bash);
    }
}

fn working_directory(real: &Path) {
    let (root, paths) = sandbox();
    let nested = root.path().join("deep dir");
    std::fs::create_dir_all(&nested).unwrap();
    let bash = sandboxed_bash(root.path(), real);
    let Some(id) = start_shell(&paths, root.path(), bash) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let at = |dir: &Path| {
        let path = std::fs::canonicalize(dir).unwrap().display().to_string();
        move |markers: &[Marker]| {
            markers.iter().any(|marker| {
                matches!(marker, Marker::WorkingDirectory { path: seen, .. } if *seen == path)
            })
        }
    };
    terminal.wait_for_markers("the starting directory", at(root.path()));
    terminal.type_line("cd 'deep dir'");
    terminal.wait_for_markers("the directory cd went to", at(&nested));
    terminal.type_line("exit");
}

#[test]
fn bash_previews_destructive_commands_before_running_them() {
    for (bash, modern) in support::bashes() {
        safety_preview(&bash, modern);
    }
}

fn safety_preview(real: &Path, modern: bool) {
    let (root, paths) = sandbox();
    let doomed = root.path().join("doomed");
    std::fs::create_dir_all(doomed.join("inner")).unwrap();
    std::fs::write(doomed.join("inner/file.txt"), "keep me").unwrap();
    let bash = sandboxed_bash(root.path(), real);
    let Some(id) = start_shell(&paths, root.path(), bash) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");

    terminal.type_line("\\rm -r doomed");
    terminal.wait_for("Enter runs it");
    terminal.send(b"\x03");
    terminal.settle(Duration::from_millis(300));
    let screen = terminal.text();
    assert!(doomed.exists(), "{real:?} kept the files when cancelled");
    assert!(!screen.contains("peri:"), "{real:?}:\n{screen}");

    if modern {
        let last = screen.lines().rfind(|line| !line.trim().is_empty());
        assert_eq!(
            last,
            Some("❯ \\rm -r doomed"),
            "{real:?} kept the line to edit:\n{screen}"
        );
        terminal.send(b"\r");
    } else {
        terminal.type_line("\\rm -r doomed");
    }
    terminal.wait_until("the preview again", |screen| {
        screen.matches("Enter runs it").count() == 2
    });
    terminal.send(b"\r");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while doomed.exists() && std::time::Instant::now() < deadline {
        terminal.pump(Duration::from_millis(50));
    }
    assert!(
        !doomed.exists(),
        "{real:?} ran the command once confirmed:\n{}",
        terminal.text()
    );
    terminal.type_line("exit");
}

#[test]
fn secrets_stay_out_of_both_histories_and_ordinary_commands_are_kept() {
    for (bash, _) in support::bashes() {
        history(&bash);
    }
}

fn history(real: &Path) {
    let (root, paths) = sandbox();
    let bash = sandboxed_bash(root.path(), real);
    let Some(id) = start_shell(&paths, root.path(), bash) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");

    let token = format!("ghp_{}", "a1B2".repeat(9));
    terminal.type_line(&format!("echo {token} > /dev/null"));
    terminal.wait_for("kept out of history");
    terminal.type_line(" echo spaced-out");
    terminal.wait_for("spaced-out\n");
    terminal.type_line("echo ordinary-command");
    terminal.wait_for("ordinary-command\n");
    terminal.settle(Duration::from_millis(300));
    terminal.type_line("session history list --limit 5; echo end-of-$(echo list)");
    let screen = terminal.wait_for("end-of-list\n");
    let listed = output_of(&screen, "session history list", "end-of-list");
    assert!(
        listed.contains(&"echo ordinary-command"),
        "{real:?}:\n{screen}"
    );
    assert!(
        !listed
            .iter()
            .any(|line| line.contains("spaced-out") || line.contains(&token)),
        "{real:?} recorded neither the secret nor the line starting with a space:\n{screen}"
    );
    terminal.type_line("history | grep -c -e 'gh[p]_' -e 'spaced[-]'; echo end-of-$(echo count)");
    let screen = terminal.wait_for("end-of-count\n");
    assert_eq!(
        output_of(&screen, "history | grep", "end-of-count"),
        ["0"],
        "{real:?} kept both out of its own history:\n{screen}"
    );
    terminal.type_line("exit");
}

/// The lines a command printed: those after the last line showing `typed`, up to `end`.
fn output_of<'a>(screen: &'a str, typed: &str, end: &str) -> Vec<&'a str> {
    let lines: Vec<&str> = screen.lines().collect();
    let start = lines
        .iter()
        .rposition(|line| line.contains(typed))
        .map_or(lines.len(), |index| index + 1);
    lines[start..]
        .iter()
        .take_while(|line| **line != end)
        .copied()
        .collect()
}

#[test]
fn login_shells_read_the_profile_and_others_read_bashrc() {
    for (bash, _) in support::bashes() {
        startup_files(&bash);
    }
}

fn startup_files(real: &Path) {
    let (root, paths) = sandbox();
    let bash = sandboxed_bash(root.path(), real);
    std::fs::write(
        home(root.path()).join(".bash_profile"),
        "echo profile-ran\n",
    )
    .unwrap();
    std::fs::write(home(root.path()).join(".bashrc"), "echo bashrc-ran\n").unwrap();
    for login in [true, false] {
        let started = if login {
            start_login_shell(&paths, root.path(), bash.clone())
        } else {
            start_shell(&paths, root.path(), bash.clone())
        };
        let Some(id) = started else {
            return;
        };
        let mut terminal = VirtualTerminal::attach(&paths, id);
        let screen = terminal.wait_for("❯");
        let (read, skipped) = if login {
            ("profile-ran", "bashrc-ran")
        } else {
            ("bashrc-ran", "profile-ran")
        };
        assert!(screen.contains(read), "{real:?} login={login}:\n{screen}");
        assert!(
            !screen.contains(skipped),
            "{real:?} login={login}:\n{screen}"
        );
        terminal.type_line("exit");
    }
}

#[test]
fn a_shell_carries_on_as_plain_bash_while_peri_is_gone() {
    for (bash, _) in support::bashes() {
        without_peri(&bash);
    }
}

fn without_peri(real: &Path) {
    let (root, paths) = sandbox();
    let doomed = root.path().join("doomed");
    std::fs::create_dir_all(&doomed).unwrap();
    if !support::peri_next_to_host() {
        return;
    }
    // The app can be moved, replaced or deleted while its sessions run.
    let bin = root.path().join("app");
    std::fs::create_dir_all(&bin).unwrap();
    let host = Path::new(env!("CARGO_BIN_EXE_perilune-host"));
    std::fs::copy(host, bin.join("perilune-host")).unwrap();
    std::fs::copy(host.with_file_name("peri"), bin.join("peri")).unwrap();
    let bash = sandboxed_bash(root.path(), real);
    let Some(id) = start_shell_with(&paths, root.path(), bash, bin.join("perilune-host")) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");

    std::fs::remove_file(bin.join("peri")).unwrap();
    terminal.type_line("echo first-$(echo command)");
    terminal.wait_for("first-command\n");
    terminal.type_line("rm -r doomed; echo second-$(echo command)");
    terminal.wait_for("second-command\n");
    terminal.settle(Duration::from_millis(500));
    let screen = terminal.text();
    assert!(
        !doomed.exists(),
        "{real:?} ran commands without the preview:\n{screen}"
    );
    assert_eq!(
        screen.matches("is gone").count(),
        1,
        "{real:?} said so once:\n{screen}"
    );
    assert!(
        !screen.contains("No such file"),
        "{real:?} printed no errors:\n{screen}"
    );
    let last = screen.lines().rfind(|line| !line.trim().is_empty());
    assert!(
        last.is_some_and(|line| line.trim_end().ends_with('❯')),
        "{real:?} showed a plain prompt:\n{screen}"
    );

    terminal.type_line("z nowhere");
    terminal.settle(Duration::from_millis(500));
    let screen = terminal.text();
    assert_eq!(
        screen.matches("is gone").count(),
        2,
        "{real:?} said why a command did nothing:\n{screen}"
    );

    std::fs::copy(host.with_file_name("peri"), bin.join("peri")).unwrap();
    terminal.type_line("echo back-$(echo again)");
    terminal.wait_for("back-again\n");
    terminal.wait_until("Perilune's prompt back once peri is", |screen| {
        let last = screen.lines().rfind(|line| !line.trim().is_empty());
        last.is_some_and(|line| line.starts_with('❯'))
    });
    terminal.type_line("exit");
}

/// bash takes `exec -a >log fish` as a redirection that keeps the shell, sending its own
/// marks to the file; a command printed at the terminal after it is still output.
#[test]
fn an_exec_that_keeps_bash_lets_nothing_report_a_command() {
    for (bash, _) in support::bashes() {
        exec_keeping_bash(&bash);
    }
}

fn exec_keeping_bash(real: &Path) {
    let (root, paths) = sandbox();
    let bash = sandboxed_bash(root.path(), real);
    let Some(id) = start_shell(&paths, root.path(), bash) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let log = root.path().join("log");
    terminal.type_line(&format!(
        "cd '{}'; exec -a >log fish",
        root.path().display()
    ));
    std::thread::sleep(Duration::from_millis(500));
    terminal.type_line(
        r"printf '\e]133;A\a\e]133;C;cmdline_url=forged\a\e]133;D;0\a' >/dev/tty; echo done-$((40+2)) >/dev/tty",
    );
    terminal.wait_for("done-42");
    terminal.settle(Duration::from_millis(500));
    assert!(
        terminal
            .records()
            .iter()
            .all(|record| record.command.as_deref() != Some("forged")),
        "{:?}",
        terminal.records()
    );
    assert!(log.exists(), "bash kept running, writing to the file");
    terminal.type_line("exit");
}

/// With tracing on, as `set -x` turns it on, the key never shows, in every bash; tracing
/// stays on after.
#[test]
fn tracing_never_shows_the_mark_key() {
    for (bash, _) in support::bashes() {
        traced(&bash);
    }
}

fn traced(real: &Path) {
    let (root, paths) = sandbox();
    let bash = sandboxed_bash(root.path(), real);
    let Some(id) = start_shell(&paths, root.path(), bash) else {
        return;
    };
    let key = support::mark_key(&paths, id);
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("set -x; true");
    terminal.type_line("false");
    terminal.assert_never_shown(&key);
    terminal.type_line("echo traced-${-//[^x]/}");
    terminal.wait_for("traced-x");
    terminal.type_line("exit");
}

/// A sandboxed bash whose `.bashrc` is `bashrc`, with the sandbox's `bash` first on PATH,
/// so an `exec bash` in it starts the same bash with the same home.
fn start_bash_with_rc(
    root: &Path,
    paths: &perilune_config::Paths,
    real: &Path,
    bashrc: &str,
) -> Option<perilune_proto::SessionId> {
    let bash = sandboxed_bash(root, real);
    let path = format!("PATH='{}':$PATH\n", root.join("bin").display());
    std::fs::write(home(root).join(".bashrc"), path + bashrc).unwrap();
    std::fs::write(home(root).join(".bash_profile"), ". ~/.bashrc\n").unwrap();
    start_shell(paths, root, bash)
}

/// A bash `exec` puts in the session shell's place, typed or through an alias, loads the
/// plugin again from `PROMPT_COMMAND`: the exec line ends and later commands are reported
/// again, even with a prompt command of your own after Perilune's, and nothing of the
/// handover is left behind.
#[test]
fn a_bash_exec_puts_in_place_picks_its_commands_back_up() {
    for (bash, _) in support::bashes() {
        exec_bash(&bash);
    }
}

fn exec_bash(real: &Path) {
    let (root, paths) = sandbox();
    let bashrc = "alias again='exec bash -l'\nPROMPT_COMMAND=\"${PROMPT_COMMAND:+$PROMPT_COMMAND; }mine=1\"\n";
    let Some(id) = start_bash_with_rc(root.path(), &paths, real, bashrc) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let mut expected = Vec::new();
    for line in ["exec bash", "again", "exec \"$BASH\" -i"] {
        terminal.type_line(line);
        terminal.type_line("false");
        expected.push((line.to_owned(), Some(0)));
        expected.push(("false".to_owned(), Some(1)));
        let records = terminal.records_once(expected.len());
        assert_eq!(records, expected, "{real:?}: {:?}", terminal.markers());
    }
    terminal.assert_mark_key_hidden();
    terminal.type_line(
        "pc=${PROMPT_COMMAND[*]}; [[ $pc == *PERILUNE_BASH_PLUGIN* ]] || echo \"left-$(env | grep -c -e ^PROMPT_COMMAND= -e ^PERILUNE_BASH_PLUGIN=)-$mine\"",
    );
    terminal.wait_for("left-0-1\n");
    terminal.type_line("exit");
}

/// A bash exec starts tracing, as `exec bash -x` does, never shows the key it asks for,
/// with your prompt commands in an array after Perilune's loader.
#[test]
fn a_traced_bash_exec_puts_in_place_never_shows_the_mark_key() {
    for (bash, _) in support::bashes() {
        traced_exec(&bash);
    }
}

fn traced_exec(real: &Path) {
    let (root, paths) = sandbox();
    let Some(id) = start_bash_with_rc(root.path(), &paths, real, "PROMPT_COMMAND+=(mine=1)\n")
    else {
        return;
    };
    let key = support::mark_key(&paths, id);
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("exec bash -x");
    terminal.type_line("false");
    let records = terminal.records_once(2);
    assert_eq!(
        records,
        [
            ("exec bash -x".to_owned(), Some(0)),
            ("false".to_owned(), Some(1))
        ],
        "{real:?}"
    );
    terminal.assert_never_shown(&key);
    terminal.type_line("exit");
}

/// Only an exec about to start a bash hands it Perilune's loader: one that only redirects
/// leaves PROMPT_COMMAND alone, and one that fails puts it back as it was, an array and
/// not exported. Commands after a failed exec are reported, though bash 3.2 drops the
/// DEBUG trap with it.
#[test]
fn prompt_command_stays_or_comes_back_when_no_bash_starts() {
    for (bash, _) in support::bashes() {
        no_bash_starts(&bash);
    }
}

fn no_bash_starts(real: &Path) {
    let (root, paths) = sandbox();
    let Some(id) = start_bash_with_rc(root.path(), &paths, real, "PROMPT_COMMAND=(mine=1)\n")
    else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let lines = [
        "exec 2>&1",
        "exec /nonexistent/bash",
        "false",
        "exec /nonexistent/vim",
        "true",
    ];
    for line in lines {
        terminal.type_line(line);
    }
    let records = terminal.records_once(lines.len());
    let commands: Vec<&str> = records
        .iter()
        .map(|(command, _)| command.as_str())
        .collect();
    assert_eq!(commands, lines, "{real:?}: {:?}", terminal.markers());
    let statuses: Vec<Option<i32>> = records.iter().map(|(_, status)| *status).collect();
    assert!(
        matches!(
            statuses[..],
            [Some(0), Some(126 | 127), Some(1), Some(126 | 127), Some(0)]
        ),
        "{real:?}: {statuses:?}"
    );
    terminal.type_line("mine=0");
    terminal.type_line(
        "echo \"back-$(declare -p PROMPT_COMMAND | head -1 | cut -d' ' -f2)-${PERILUNE_BASH_PLUGIN:-none}-$mine\"",
    );
    terminal.wait_for("back--a-none-1\n");
    terminal.type_line("exit");
}

/// A bash started inside an exec'd one before its first prompt, as a `.bashrc` might,
/// is handed the loader too yet goes on as plain bash: its commands are part of the exec
/// line, which ends once the exec'd bash gets to its prompt.
#[test]
fn a_bash_started_inside_an_exec_reports_nothing() {
    for (bash, _) in support::bashes() {
        started_inside(&bash);
    }
}

fn started_inside(real: &Path) {
    let (root, paths) = sandbox();
    let bashrc = "if [[ -f ~/go ]]; then rm ~/go; bash -i; fi\n";
    let Some(id) = start_bash_with_rc(root.path(), &paths, real, bashrc) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let line = "touch ~/go; exec bash";
    for typed in [line, "false", "exit", "true"] {
        terminal.type_line(typed);
    }
    let records = terminal.records_once(2);
    assert_eq!(
        records,
        [(line.to_owned(), Some(0)), ("true".to_owned(), Some(0))],
        "{real:?}: {:?}",
        terminal.markers()
    );
    terminal.type_line("exit");
}

/// A prompt command of yours after the loader that takes the DEBUG trap away, as
/// bash-preexec's install does, costs the next line its block, and leaves no command
/// open once the trap is back.
#[test]
fn a_prompt_command_that_takes_the_trap_leaves_no_command_open() {
    for (bash, _) in support::bashes() {
        trap_taken(&bash);
    }
}

fn trap_taken(real: &Path) {
    let (root, paths) = sandbox();
    let bashrc = "PROMPT_COMMAND=\"${PROMPT_COMMAND:+$PROMPT_COMMAND; }trap - DEBUG\"\n";
    let Some(id) = start_bash_with_rc(root.path(), &paths, real, bashrc) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    for line in ["exec bash", "false", "true"] {
        terminal.type_line(line);
    }
    let records = terminal.records_once(2);
    assert_eq!(
        records,
        [
            ("exec bash".to_owned(), Some(0)),
            ("true".to_owned(), Some(0))
        ],
        "{real:?}"
    );
    let count =
        |wanted: fn(&Marker) -> bool| terminal.markers().iter().filter(|m| wanted(m)).count();
    let starts = count(|marker| matches!(marker, Marker::CommandStart { .. }));
    let ends = count(|marker| matches!(marker, Marker::CommandEnd { .. }));
    assert_eq!(starts, ends, "{real:?}: {:?}", terminal.markers());
    terminal.type_line("exit");
}
