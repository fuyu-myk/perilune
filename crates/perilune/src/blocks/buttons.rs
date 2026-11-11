//! What the toolbar's buttons do.

use iced::Task;
use perilune_term::alacritty_terminal::Term;
use perilune_term::alacritty_terminal::grid::Scroll;
use perilune_term::alacritty_terminal::term::TermMode;

use super::{Shown, command};
use crate::app::{App, Message};
use crate::marks::Block;
use crate::marks::block::{Shell, can_run_again};
use crate::pane::{Pane, PaneId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockMessage {
    CopyCommand(u64),
    CopyOutput(u64),
    RunAgain(u64),
    ToggleFold(u64),
}

/// What the pane is doing, for whether a command can be typed at it now.
pub fn shell<T>(pane: &Pane, term: &Term<T>, blocks: &[Block]) -> Shell {
    Shell {
        running: pane.is_running(),
        full_screen: pane.in_tui() || term.mode().contains(TermMode::ALT_SCREEN),
        copy_mode: crate::copy_mode::is_on(term),
        waiting: command::waiting(term, blocks),
        bracketed: term.mode().contains(TermMode::BRACKETED_PASTE),
        remote: pane
            .machine
            .as_ref()
            .map_or(pane.remote.is_some(), |machine| !machine.shell_at_home()),
    }
}

/// The shell's process group: it leads its own, so the group is its pid.
fn shell_group(pane: &Pane) -> Option<i32> {
    i32::try_from(pane.info.as_ref()?.shell_pid).ok()
}

impl App {
    pub fn on_block(&mut self, pane_id: PaneId, message: BlockMessage) -> Task<Message> {
        let Some(pane) = self.panes.get(&pane_id) else {
            return Task::none();
        };
        let mut screen = pane.screen();
        let mut marks = pane.marks();
        let shown = Shown::of(screen.term(), &marks);
        let Some(block) = shown.block(message_block(message)).filter(|_| shown.active) else {
            return Task::none();
        };
        let term = screen.term_mut();
        match message {
            BlockMessage::CopyCommand(_) => copy(block.command.as_deref().map(str::to_owned)),
            BlockMessage::CopyOutput(_) => copy(command::output(term, block)),
            BlockMessage::ToggleFold(id) => {
                if block.foldable() {
                    marks.set_folded(id, !block.folded);
                }
                Task::none()
            }
            BlockMessage::RunAgain(_) => {
                let shell = shell(pane, term, &shown.blocks);
                let Some((command, group)) = block
                    .command
                    .as_deref()
                    .filter(|_| can_run_again(block, shell))
                    .zip(shell_group(pane))
                else {
                    return Task::none();
                };
                let typed = command::typed(command, shell.bracketed);
                term.scroll_display(Scroll::Bottom);
                term.selection = None;
                drop(marks);
                drop(screen);
                // The host types it only while the shell holds the terminal, so a program
                // that took over in the meantime never receives it.
                pane.type_while_holding(group, &typed);
                self.blink_on = true;
                Task::none()
            }
        }
    }
}

fn message_block(message: BlockMessage) -> u64 {
    match message {
        BlockMessage::CopyCommand(id)
        | BlockMessage::CopyOutput(id)
        | BlockMessage::RunAgain(id)
        | BlockMessage::ToggleFold(id) => id,
    }
}

fn copy(text: Option<String>) -> Task<Message> {
    text.map_or_else(Task::none, iced::clipboard::write)
}
