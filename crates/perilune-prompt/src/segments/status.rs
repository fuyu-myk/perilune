use perilune_config::{Roles, StatusSegment};

use crate::color::StyledText;
use crate::input::PromptInput;

/// Shells report a command killed by signal `n` as status `128 + n`.
const SIGNAL_BASE: i32 = 128;

/// The last command's status: nothing or the success mark when it worked, the error
/// mark and code when it failed. A pipeline that failed part way shows every stage and
/// then the result, as `[ ✓ | ✗ 1 ] => ✗ 1`.
pub(super) fn render(
    input: &PromptInput,
    config: &StatusSegment,
    roles: &Roles,
) -> Vec<StyledText> {
    let pipeline_failed = config.pipestatus
        && input.pipestatus.len() > 1
        && input.pipestatus.iter().any(|code| *code != 0);
    if !pipeline_failed {
        return stage(input.status, config, roles).into_iter().collect();
    }
    let shown = |code: i32| {
        stage(code, config, roles).unwrap_or_else(|| StyledText::new("0", roles.status_success))
    };
    let mut pieces = vec![StyledText::new("[ ", roles.muted)];
    for (index, code) in input.pipestatus.iter().enumerate() {
        if index > 0 {
            pieces.push(StyledText::new(" | ", roles.muted));
        }
        pieces.push(shown(*code));
    }
    pieces.push(StyledText::new(" ] => ", roles.muted));
    pieces.push(shown(input.status));
    pieces
}

/// One exit code as a mark: `None` for a success with no success symbol.
fn stage(code: i32, config: &StatusSegment, roles: &Roles) -> Option<StyledText> {
    if code == 0 {
        return (!config.success_symbol.is_empty())
            .then(|| StyledText::new(&config.success_symbol, roles.status_success));
    }
    let label = label(code, config.signal_names);
    let text = if config.symbol.is_empty() {
        label
    } else {
        format!("{} {label}", config.symbol)
    };
    Some(StyledText::new(text, roles.status_error))
}

fn label(code: i32, signal_names: bool) -> String {
    code.checked_sub(SIGNAL_BASE)
        .filter(|_| signal_names)
        .and_then(signal_name)
        .map_or_else(|| code.to_string(), str::to_owned)
}

fn signal_name(signal: i32) -> Option<&'static str> {
    let index = usize::try_from(signal).ok()?.checked_sub(1)?;
    SIGNALS.get(index).copied()
}

#[cfg(target_os = "linux")]
const SIGNALS: [&str; 31] = [
    "SIGHUP",
    "SIGINT",
    "SIGQUIT",
    "SIGILL",
    "SIGTRAP",
    "SIGABRT",
    "SIGBUS",
    "SIGFPE",
    "SIGKILL",
    "SIGUSR1",
    "SIGSEGV",
    "SIGUSR2",
    "SIGPIPE",
    "SIGALRM",
    "SIGTERM",
    "SIGSTKFLT",
    "SIGCHLD",
    "SIGCONT",
    "SIGSTOP",
    "SIGTSTP",
    "SIGTTIN",
    "SIGTTOU",
    "SIGURG",
    "SIGXCPU",
    "SIGXFSZ",
    "SIGVTALRM",
    "SIGPROF",
    "SIGWINCH",
    "SIGIO",
    "SIGPWR",
    "SIGSYS",
];

#[cfg(not(target_os = "linux"))]
const SIGNALS: [&str; 31] = [
    "SIGHUP",
    "SIGINT",
    "SIGQUIT",
    "SIGILL",
    "SIGTRAP",
    "SIGABRT",
    "SIGEMT",
    "SIGFPE",
    "SIGKILL",
    "SIGBUS",
    "SIGSEGV",
    "SIGSYS",
    "SIGPIPE",
    "SIGALRM",
    "SIGTERM",
    "SIGURG",
    "SIGSTOP",
    "SIGTSTP",
    "SIGCONT",
    "SIGCHLD",
    "SIGTTIN",
    "SIGTTOU",
    "SIGIO",
    "SIGXCPU",
    "SIGXFSZ",
    "SIGVTALRM",
    "SIGPROF",
    "SIGWINCH",
    "SIGINFO",
    "SIGUSR1",
    "SIGUSR2",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn status(status: i32, pipestatus: &[i32], config: &StatusSegment) -> String {
        let input = PromptInput {
            status,
            pipestatus: pipestatus.to_vec(),
            ..PromptInput::default()
        };
        render(&input, config, &Roles::default())
            .into_iter()
            .map(|piece| piece.text)
            .collect()
    }

    #[test]
    fn success_shows_nothing() {
        let config = StatusSegment::default();
        assert_eq!(status(0, &[0], &config), "");
        assert_eq!(status(0, &[0, 0], &config), "");
    }

    #[test]
    fn failures_show_the_code_or_signal() {
        let config = StatusSegment::default();
        assert_eq!(status(1, &[1], &config), "✘ 1");
        assert_eq!(status(127, &[127], &config), "✘ 127");
        assert_eq!(status(128, &[128], &config), "✘ 128");
        assert_eq!(status(130, &[130], &config), "✘ SIGINT");
        assert_eq!(status(137, &[137], &config), "✘ SIGKILL");
        assert_eq!(status(143, &[143], &config), "✘ SIGTERM");
        assert_eq!(status(200, &[200], &config), "✘ 200");
        let numeric = StatusSegment {
            signal_names: false,
            ..StatusSegment::default()
        };
        assert_eq!(status(130, &[130], &numeric), "✘ 130");
    }

    #[test]
    fn pipelines_that_fail_part_way_show_every_stage_then_the_result() {
        let config = StatusSegment::default();
        assert_eq!(status(0, &[0, 1, 0], &config), "[ 0 | ✘ 1 | 0 ] => 0");
        assert_eq!(status(0, &[141, 0], &config), "[ ✘ SIGPIPE | 0 ] => 0");
        assert_eq!(status(2, &[0, 2], &config), "[ 0 | ✘ 2 ] => ✘ 2");
        assert_eq!(status(0, &[0, 0], &config), "");
        let off = StatusSegment {
            pipestatus: false,
            ..StatusSegment::default()
        };
        assert_eq!(status(0, &[0, 1, 0], &off), "");
        assert_eq!(status(2, &[0, 2], &off), "✘ 2");
    }

    #[test]
    fn a_success_symbol_shows_when_the_last_command_succeeded() {
        let marked = StatusSegment {
            symbol: "✗".into(),
            success_symbol: "✓".into(),
            ..StatusSegment::default()
        };
        assert_eq!(status(0, &[0], &marked), "✓");
        assert_eq!(status(0, &[0, 0], &marked), "✓");
        assert_eq!(status(1, &[1], &marked), "✗ 1");
        assert_eq!(status(1, &[0, 1], &marked), "[ ✓ | ✗ 1 ] => ✗ 1");
        assert_eq!(status(0, &[1, 0], &marked), "[ ✗ 1 | ✓ ] => ✓");
        assert_eq!(status(2, &[0, 1, 2], &marked), "[ ✓ | ✗ 1 | ✗ 2 ] => ✗ 2");
        assert_eq!(
            status(141, &[0, 130, 141], &marked),
            "[ ✓ | ✗ SIGINT | ✗ SIGPIPE ] => ✗ SIGPIPE"
        );
        let input = PromptInput {
            status: 1,
            pipestatus: vec![0, 1],
            ..PromptInput::default()
        };
        let roles = Roles::default();
        let styles: Vec<_> = render(&input, &marked, &roles)
            .into_iter()
            .map(|piece| (piece.text, piece.style))
            .collect();
        assert_eq!(styles[0], ("[ ".into(), roles.muted));
        assert_eq!(styles[1], ("✓".into(), roles.status_success));
        assert_eq!(styles[3], ("✗ 1".into(), roles.status_error));
    }

    #[test]
    fn symbol_can_be_empty() {
        let bare = StatusSegment {
            symbol: String::new(),
            ..StatusSegment::default()
        };
        assert_eq!(status(1, &[1], &bare), "1");
    }
}
