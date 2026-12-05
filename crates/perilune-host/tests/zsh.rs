//! Drives zsh with the Perilune plugin through a real session. Skipped when peri is missing.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use perilune_term::Marker;
use support::{VirtualTerminal, sandbox, start_shell, start_shell_with};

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
    let key = support::mark_key(&paths, id);
    assert_eq!(terminal.command_keys(), [Some(key)]);
    terminal.assert_mark_key_hidden();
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
fn zsh_reports_its_working_directory_to_the_terminal() {
    let (root, paths) = sandbox();
    let nested = root.path().join("deep dir");
    std::fs::create_dir_all(&nested).unwrap();
    let Some(id) = start_shell(&paths, root.path(), PathBuf::from("/bin/zsh")) else {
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

#[test]
fn a_shell_carries_on_as_plain_zsh_while_peri_is_gone() {
    let (root, paths) = sandbox();
    let doomed = root.path().join("doomed");
    std::fs::create_dir_all(&doomed).unwrap();
    if !support::peri_next_to_host() {
        return;
    }
    // The app can be moved, replaced or deleted while its sessions run.
    let bin = root.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let host = Path::new(env!("CARGO_BIN_EXE_perilune-host"));
    std::fs::copy(host, bin.join("perilune-host")).unwrap();
    std::fs::copy(host.with_file_name("peri"), bin.join("peri")).unwrap();
    let zsh = PathBuf::from("/bin/zsh");
    let Some(id) = start_shell_with(&paths, root.path(), zsh, bin.join("perilune-host")) else {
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
        "commands run without the preview:\n{screen}"
    );
    assert_eq!(screen.matches("is gone").count(), 1, "said once:\n{screen}");
    assert!(!screen.contains("no such file"), "no zsh errors:\n{screen}");
    let last = screen.lines().rfind(|line| !line.trim().is_empty());
    assert!(
        last.is_some_and(|line| line.trim_end().ends_with('❯')),
        "a plain prompt stands in:\n{screen}"
    );

    terminal.type_line("z nowhere");
    terminal.settle(Duration::from_millis(500));
    let screen = terminal.text();
    assert_eq!(
        screen.matches("is gone").count(),
        2,
        "a command you type says why it did nothing:\n{screen}"
    );
    assert!(!screen.contains("no such file"), "no zsh errors:\n{screen}");

    std::fs::copy(host.with_file_name("peri"), bin.join("peri")).unwrap();
    terminal.type_line("echo back-$(echo again)");
    terminal.wait_for("back-again\n");
    // The first prompt from the restored peri can take a while on a busy machine.
    terminal.wait_until("Perilune's prompt back once peri is", |screen| {
        let last = screen.lines().rfind(|line| !line.trim().is_empty());
        last.is_some_and(|line| line.starts_with('❯'))
    });
    terminal.type_line("exit");
}

#[test]
fn the_first_prompt_ignores_how_the_startup_files_ended() {
    let (root, paths) = sandbox();
    // Like macOS's /etc/zshrc outside Terminal.app, this .zshrc ends in a failed test.
    let dotdir = root.path().join("dotdir");
    std::fs::create_dir_all(&dotdir).unwrap();
    std::fs::write(
        dotdir.join(".zshrc"),
        "[[ -f \"$ZDOTDIR/.aliases\" ]] && source \"$ZDOTDIR/.aliases\"\n",
    )
    .unwrap();
    // Named zsh, so the session loads Perilune's plugin, which then hands over to dotdir.
    let zsh = root.path().join("bin").join("zsh");
    std::fs::create_dir_all(zsh.parent().unwrap()).unwrap();
    perilune_testkit::write_script(
        &zsh,
        &format!(
            "#!/bin/sh\nPERILUNE_ZDOTDIR='{}' exec /bin/zsh \"$@\"\n",
            dotdir.display()
        ),
    );
    let Some(id) = start_shell(&paths, root.path(), zsh) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    let screen = terminal.wait_for("❯");
    assert!(
        !screen.contains('✘'),
        "no command has failed yet:\n{screen}"
    );
    terminal.type_line("false");
    terminal.wait_for("✘ 1");
    terminal.type_line("exit");
}

/// Output printing an end of its own ends nothing: zsh's keyed end does, with its status.
#[test]
fn an_end_printed_by_a_command_is_its_output() {
    let (root, paths) = sandbox();
    let Some(id) = start_shell(&paths, root.path(), PathBuf::from("/bin/zsh")) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line(r"printf '\e]133;C;cmdline_url=tests\a\e]133;D;0\a'; false");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while terminal.records().is_empty() && std::time::Instant::now() < deadline {
        terminal.pump(std::time::Duration::from_millis(50));
    }
    terminal.settle(std::time::Duration::from_millis(300));
    let records: Vec<(Option<String>, Option<i32>)> = terminal
        .records()
        .iter()
        .map(|record| (record.command.clone(), record.exit_code))
        .collect();
    assert_eq!(
        records,
        [(
            Some(r"printf '\e]133;C;cmdline_url=tests\a\e]133;D;0\a'; false".to_owned()),
            Some(1)
        )]
    );
    terminal.type_line("exit");
}

/// A line that starts with `exec` but goes on, as `exec 2>&1; …` does, keeps the shell,
/// so a prompt a builtin prints after it is output and names nothing.
#[test]
fn a_line_that_only_starts_with_exec_keeps_the_shells_marks_keyed() {
    let (root, paths) = sandbox();
    let Some(id) = start_shell(&paths, root.path(), PathBuf::from("/bin/zsh")) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let line = r"exec 2>&1; printf '\e]133;A\a\e]133;C;cmdline_url=forged\a\e]133;D;0\a'; false";
    terminal.type_line(line);
    terminal.type_line("true");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while terminal.records().len() < 2 && std::time::Instant::now() < deadline {
        terminal.pump(std::time::Duration::from_millis(50));
    }
    terminal.settle(std::time::Duration::from_millis(300));
    let records: Vec<(Option<String>, Option<i32>)> = terminal
        .records()
        .iter()
        .map(|record| (record.command.clone(), record.exit_code))
        .collect();
    assert_eq!(
        records,
        [
            (Some(line.to_owned()), Some(1)),
            (Some("true".to_owned()), Some(0))
        ]
    );
    terminal.type_line("exit");
}

/// zsh reads `command exec` otherwise than a lone `exec`; whatever it does, a prompt and
/// command printed after it are output.
#[test]
fn a_command_exec_line_names_nothing_it_prints() {
    let (root, paths) = sandbox();
    let Some(id) = start_shell(&paths, root.path(), PathBuf::from("/bin/zsh")) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let line =
        r"command exec nosuch; printf '\e]133;A\a\e]133;C;cmdline_url=forged\a\e]133;D;0\a'; false";
    terminal.type_line(line);
    terminal.type_line("true");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while terminal.records().len() < 2 && std::time::Instant::now() < deadline {
        terminal.pump(std::time::Duration::from_millis(50));
    }
    terminal.settle(std::time::Duration::from_millis(300));
    let records: Vec<(Option<String>, Option<i32>)> = terminal
        .records()
        .iter()
        .map(|record| (record.command.clone(), record.exit_code))
        .collect();
    assert_eq!(
        records,
        [
            (Some(line.to_owned()), Some(1)),
            (Some("true".to_owned()), Some(0))
        ]
    );
    terminal.type_line("exit");
}

/// A zsh `exec` puts in the session shell's place without its startup files, as `zsh -f`
/// starts, goes without the plugin, so it reports nothing, and a command printed at its
/// prompt is output.
#[test]
fn a_zsh_exec_puts_in_place_reports_nothing() {
    let (root, paths) = sandbox();
    let Some(id) = start_shell(&paths, root.path(), PathBuf::from("/bin/zsh")) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("exec zsh -f");
    std::thread::sleep(std::time::Duration::from_millis(800));
    terminal.type_line(r"printf '\e]133;A\a\e]133;C;cmdline_url=forged\a\e]133;D;0\a'; false");
    terminal.type_line("echo done-$((40+2))");
    terminal.wait_for("done-42");
    terminal.settle(std::time::Duration::from_millis(500));
    assert!(terminal.records().is_empty(), "{:?}", terminal.records());
    terminal.type_line("exit");
}

/// A zsh with `dotdir` as the user's ZDOTDIR, holding `zshrc` as its .zshrc.
fn start_zsh_with_rc(
    root: &Path,
    paths: &perilune_config::Paths,
    zshrc: &str,
) -> Option<perilune_proto::SessionId> {
    let dotdir = root.join("dotdir");
    std::fs::create_dir_all(&dotdir).unwrap();
    std::fs::write(dotdir.join(".zshrc"), zshrc).unwrap();
    start_zsh_with_zdotdir(root, paths, &dotdir.display().to_string())
}

/// A zsh whose user has `zdotdir` as ZDOTDIR, or none when it is empty.
fn start_zsh_with_zdotdir(
    root: &Path,
    paths: &perilune_config::Paths,
    zdotdir: &str,
) -> Option<perilune_proto::SessionId> {
    // Named zsh, so the session loads Perilune's plugin, which then hands over to zdotdir.
    let zsh = root.join("bin").join("zsh");
    std::fs::create_dir_all(zsh.parent().unwrap()).unwrap();
    perilune_testkit::write_script(
        &zsh,
        &format!("#!/bin/sh\nPERILUNE_ZDOTDIR='{zdotdir}' exec /bin/zsh \"$@\"\n"),
    );
    start_shell(paths, root, zsh)
}

/// A zsh `exec` puts in the session shell's place, typed, through an alias or as
/// oh-my-zsh's `omz reload` runs it, loads the plugin again, which asks the session for
/// the key: the exec line ends, later commands are reported again, and the key, the
/// plugin's folder and the user's ZDOTDIR stay where they were.
#[test]
fn a_zsh_exec_puts_in_place_picks_its_commands_back_up() {
    let (root, paths) = sandbox();
    let zshrc = "omz() { [[ $1 == reload ]] && exec zsh }\nalias again='exec zsh -l'\n";
    let Some(id) = start_zsh_with_rc(root.path(), &paths, zshrc) else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let mut expected = Vec::new();
    for line in ["exec zsh", "again", "omz reload"] {
        terminal.type_line(line);
        terminal.type_line("false");
        expected.push((line.to_owned(), Some(0)));
        expected.push(("false".to_owned(), Some(1)));
        let records = terminal.records_once(expected.len());
        assert_eq!(records, expected, "markers: {:?}", terminal.markers());
    }
    terminal.assert_mark_key_hidden();
    terminal.type_line("echo zdotdir=$ZDOTDIR plugin=${PERILUNE_ZSH_PLUGIN:-none}");
    let dotdir = root.path().join("dotdir").display().to_string();
    terminal.wait_for(&format!("zdotdir={dotdir} plugin=none"));
    terminal.type_line("exit");
}

/// A zsh exec starts tracing, as `exec zsh -x` does, never shows the key it asks for.
#[test]
fn a_traced_zsh_exec_puts_in_place_never_shows_the_mark_key() {
    let (root, paths) = sandbox();
    let Some(id) = start_zsh_with_rc(root.path(), &paths, "") else {
        return;
    };
    let key = support::mark_key(&paths, id);
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("exec zsh -x");
    terminal.type_line("false");
    let records = terminal.records_once(2);
    assert_eq!(
        records,
        [
            ("exec zsh -x".to_owned(), Some(0)),
            ("false".to_owned(), Some(1))
        ]
    );
    terminal.assert_never_shown(&key);
    terminal.type_line("exit");
}

/// Only an exec that starts a zsh hands it Perilune's .zshenv: one that only redirects
/// leaves ZDOTDIR as it was, for whatever runs next, and a line that was to start one and
/// did not, as `omz reload` without oh-my-zsh, has it put back, exported as it was.
#[test]
fn zdotdir_stays_or_comes_back_when_no_zsh_starts() {
    let (root, paths) = sandbox();
    let Some(id) = start_zsh_with_rc(root.path(), &paths, "") else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let dotdir = root.path().join("dotdir").display().to_string();
    terminal.type_line("exec 2>&1; echo zdotdir=$ZDOTDIR; true");
    terminal.wait_for(&format!("zdotdir={dotdir}\n"));
    terminal.type_line("omz reload");
    terminal.type_line("echo back=$ZDOTDIR ${(t)ZDOTDIR} ${PERILUNE_ZSH_PLUGIN:-none}");
    terminal.wait_for(&format!("back={dotdir} scalar-export none\n"));
    terminal.type_line("exit");
}

/// With no ZDOTDIR of the user's, a line that was to start a zsh and did not leaves none.
#[test]
fn no_zdotdir_comes_back_as_none() {
    let (root, paths) = sandbox();
    let Some(id) = start_zsh_with_zdotdir(root.path(), &paths, "") else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("omz reload");
    terminal.type_line("echo back=${ZDOTDIR-unset} ${PERILUNE_ZDOTDIR-unset}");
    terminal.wait_for("back=unset unset\n");
    terminal.type_line("exit");
}

/// A zsh started inside the session's shell is never the session's shell, even one
/// pointed at Perilune's .zshenv: it reports nothing until it exits, as with fish.
#[test]
fn a_zsh_started_inside_reports_nothing_until_it_exits() {
    let (root, paths) = sandbox();
    let Some(id) = start_zsh_with_rc(root.path(), &paths, "") else {
        return;
    };
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    let injected = paths.shell_integration_dir().join("zsh");
    let line = format!(
        "ZDOTDIR='{dir}' PERILUNE_ZSH_PLUGIN='{dir}/perilune.zsh' zsh -i",
        dir = injected.display()
    );
    terminal.type_line(&line);
    std::thread::sleep(std::time::Duration::from_millis(800));
    terminal.type_line("false");
    terminal.type_line("exit");
    terminal.type_line("true");
    let records = terminal.records_once(2);
    assert_eq!(
        records,
        [(line.clone(), Some(1)), ("true".to_owned(), Some(0))],
        "markers: {:?}",
        terminal.markers()
    );
    terminal.type_line("exit");
}

/// With tracing on, as `setopt xtrace` turns it on, the key never shows.
#[test]
fn tracing_never_shows_the_mark_key() {
    let (root, paths) = sandbox();
    let Some(id) = start_shell(&paths, root.path(), PathBuf::from("/bin/zsh")) else {
        return;
    };
    let key = support::mark_key(&paths, id);
    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("❯");
    terminal.type_line("setopt xtrace; true");
    terminal.type_line("false");
    terminal.assert_never_shown(&key);
    assert!(
        !terminal.records().is_empty(),
        "commands still reported: {:?}",
        terminal.records()
    );
    terminal.type_line("exit");
}
