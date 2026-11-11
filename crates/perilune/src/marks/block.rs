//! A block: one prompt, the command typed at it and that command's output, from one
//! prompt mark to the next. Lines are counted from the top of scrollback.

use std::sync::Arc;

use crate::folds::Fold;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockState {
    /// No command started here: the shell waiting, or Return on an empty line.
    Prompt,
    Running,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub id: u64,
    pub prompt: i64,
    /// Where typing began, after the prompt.
    pub input: Option<(i64, usize)>,
    /// The first line of output, once a command started.
    pub output: Option<i64>,
    /// The last line, just above the next prompt.
    pub end: i64,
    /// The command as the shell reported it, which may not be what the screen shows.
    pub command: Option<Arc<str>>,
    pub state: BlockState,
    pub folded: bool,
}

impl Block {
    pub fn ran(&self) -> bool {
        self.state != BlockState::Prompt
    }

    pub fn contains(&self, line: i64) -> bool {
        (self.prompt..=self.end).contains(&line)
    }

    /// The prompt's lines and the command's.
    pub fn head(&self) -> (i64, i64) {
        let last = self.output.map_or(self.end, |output| output - 1);
        (self.prompt, last.clamp(self.prompt, self.end))
    }

    pub fn output_lines(&self) -> Option<(i64, i64)> {
        let start = self.output?;
        (start <= self.end).then_some((start, self.end))
    }

    /// Only a finished command with output folds; the one still running never does.
    pub fn foldable(&self) -> bool {
        self.state == BlockState::Finished && self.output_lines().is_some()
    }

    pub fn fold(&self) -> Option<Fold> {
        let (start, end) = self.output_lines()?;
        (self.folded && self.foldable()).then_some(Fold { start, end })
    }
}

/// What a pane is doing, for whether a command can be typed at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Shell {
    /// A command the shell started is still running.
    pub running: bool,
    /// A full-screen program has the alternate screen.
    pub full_screen: bool,
    pub copy_mode: bool,
    /// The shell is at a prompt with nothing typed yet.
    pub waiting: bool,
    /// The shell asked for pastes to be bracketed.
    pub bracketed: bool,
    /// The shell is on a machine other than its session's, reached over ssh.
    pub remote: bool,
}

/// Run Again types a finished block's command at the prompt, so only while the session's
/// own shell waits at an empty one.
pub fn can_run_again(block: &Block, shell: Shell) -> bool {
    block.state == BlockState::Finished
        && block
            .command
            .as_deref()
            .is_some_and(|command| !command.trim().is_empty() && typeable(command, shell.bracketed))
        && shell.waiting
        && !shell.running
        && !shell.full_screen
        && !shell.copy_mode
        && !shell.remote
}

/// Whether typing `command` types only its text: a control character would act as a
/// key, so only line breaks pass, and tabs only in a bracketed paste, where they do not
/// complete.
pub fn typeable(command: &str, bracketed: bool) -> bool {
    command
        .chars()
        .all(|c| !c.is_control() || c == '\n' || (c == '\t' && bracketed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(state: BlockState) -> Block {
        Block {
            id: 1,
            prompt: 10,
            input: Some((10, 2)),
            output: Some(11),
            end: 14,
            command: Some("ls".into()),
            state,
            folded: true,
        }
    }

    #[test]
    fn a_block_has_a_head_and_output_and_folds_once_finished() {
        let finished = block(BlockState::Finished);
        assert_eq!(finished.head(), (10, 10));
        assert_eq!(finished.output_lines(), Some((11, 14)));
        assert_eq!(finished.fold(), Some(Fold { start: 11, end: 14 }));
        assert!(finished.contains(14) && !finished.contains(15));
        let running = block(BlockState::Running);
        assert!(!running.foldable());
        assert_eq!(running.fold(), None, "the block still running never folds");
        let silent = Block {
            output: Some(15),
            ..block(BlockState::Finished)
        };
        assert_eq!(silent.output_lines(), None);
        assert!(!silent.foldable());
        assert_eq!(silent.head(), (10, 14));
    }

    #[test]
    fn run_again_needs_a_finished_command_and_a_waiting_shell() {
        let waiting = Shell {
            waiting: true,
            ..Shell::default()
        };
        let finished = block(BlockState::Finished);
        assert!(can_run_again(&finished, waiting));
        let unknown = Block {
            command: None,
            ..finished.clone()
        };
        assert!(
            !can_run_again(&unknown, waiting),
            "not reported by the plugin"
        );
        let blank = Block {
            command: Some("  ".into()),
            ..finished.clone()
        };
        assert!(!can_run_again(&blank, waiting));
        assert!(!can_run_again(&block(BlockState::Running), waiting));
        assert!(!can_run_again(&block(BlockState::Prompt), waiting));
        for busy in [
            Shell {
                running: true,
                ..waiting
            },
            Shell {
                full_screen: true,
                ..waiting
            },
            Shell {
                copy_mode: true,
                ..waiting
            },
            Shell {
                remote: true,
                ..waiting
            },
            Shell::default(),
        ] {
            assert!(!can_run_again(&finished, busy), "{busy:?}");
        }
    }

    #[test]
    fn a_command_is_typed_only_without_keys_hidden_in_it() {
        assert!(typeable("ls -la", false));
        assert!(typeable("for x in a\ndo echo $x\ndone", false));
        assert!(!typeable("ls\x1b[2J", true), "an escape acts as keys");
        assert!(!typeable("ls\rrm", true));
        assert!(!typeable("printf 'a\tb'", false), "a bare tab completes");
        assert!(typeable("printf 'a\tb'", true), "pasted, a tab is text");
        let tabbed = Block {
            command: Some("a\tb".into()),
            ..block(BlockState::Finished)
        };
        let waiting = Shell {
            waiting: true,
            ..Shell::default()
        };
        assert!(!can_run_again(&tabbed, waiting));
        assert!(can_run_again(
            &tabbed,
            Shell {
                bracketed: true,
                ..waiting
            }
        ));
    }
}
