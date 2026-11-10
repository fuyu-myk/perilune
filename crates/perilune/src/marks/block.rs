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
}
