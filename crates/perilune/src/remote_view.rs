//! What a remote pane shows while its link is down: its last screen, dimmed, under a card
//! saying how the link stands, with a button to bring it back and one to close. The
//! dimming takes no clicks, so the screen below still scrolls, selects and searches.

use std::time::{Duration, Instant};

use iced::widget::{Column, button, column, container, row, text};
use iced::{Background, Color, Element, Fill, Subscription, Task, time};

use crate::app::{App, Message};
use crate::chrome::{card_style, sentence};
use crate::lifecycle::Closing;
use crate::pane::{Dropped, Pane, PaneId, PaneState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconnectAction {
    /// Retry Now, or Reconnect once retrying stopped.
    RetryNow,
    /// Takes the session back from another window or terminal.
    Reattach,
    Close,
}

/// When the next try comes, as the card says it.
fn when(attempt: u32, left: Duration) -> String {
    if left.is_zero() {
        return format!("Trying now (attempt {attempt}).");
    }
    let seconds = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    format!("Trying again in {seconds} s (attempt {attempt}).")
}

/// What the card over a remote pane says, and its button to bring the pane back.
pub fn says(pane: &Pane, host: &str) -> Option<(Vec<String>, &'static str, ReconnectAction)> {
    let lines = match &pane.state {
        PaneState::Reconnecting {
            attempt,
            next,
            reason,
        } => {
            let left = next.saturating_duration_since(Instant::now());
            let mut lines = vec![
                format!("Reconnecting to {host}…"),
                sentence(reason),
                when(*attempt, left),
            ];
            if let Some(dropped) = pane.dropped_typing() {
                lines.push(format!(
                    "Nothing typed now will be sent: {}.",
                    dropped.why()
                ));
            }
            return Some((lines, "Retry Now", ReconnectAction::RetryNow));
        }
        PaneState::Lost(reason) => vec![
            format!("Disconnected from {host}."),
            reason
                .as_deref()
                .map_or_else(|| "The link ended.".to_owned(), sentence),
            "Reconnect tries again. Closing this pane leaves anything running there as it is."
                .to_owned(),
        ],
        PaneState::Elsewhere => vec![
            "Attached elsewhere.".to_owned(),
            format!("Another window or terminal took up the session on {host}."),
            "Reattach takes it back. Closing this pane leaves it running there.".to_owned(),
        ],
        _ => return None,
    };
    Some(if pane.state == PaneState::Elsewhere {
        (lines, "Reattach", ReconnectAction::Reattach)
    } else {
        (lines, "Reconnect", ReconnectAction::RetryNow)
    })
}

/// The card over a remote pane whose link is down, reconnecting or not.
pub fn card<'a>(app: &App, pane: &Pane) -> Option<Element<'a, Message>> {
    let host = pane.host()?;
    let (said, again, action) = says(pane, host.as_str())?;
    let mut lines = Column::new().spacing(4);
    for (index, line) in said.into_iter().enumerate() {
        lines = lines.push(if index == 0 {
            text(line).size(14)
        } else {
            text(line).size(12).style(text::secondary)
        });
    }
    let id = pane.id;
    let buttons = row![
        button(text(again).size(12))
            .on_press(Message::Reconnect(id, action))
            .style(button::primary),
        button(text("Close").size(12))
            .on_press(Message::Reconnect(id, ReconnectAction::Close))
            .style(button::secondary),
    ]
    .spacing(8);
    let card = container(column![lines, buttons].spacing(10))
        .padding(12)
        .style(card_style(app));
    let dimmed = container(card)
        .padding(16)
        .width(Fill)
        .height(Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.45))),
            ..container::Style::default()
        });
    Some(dimmed.into())
}

/// A redraw each second while a pane reconnects, so its countdown moves.
pub fn ticks(app: &App) -> Subscription<Message> {
    let waiting = app
        .panes
        .values()
        .any(|pane| matches!(pane.state, PaneState::Reconnecting { .. }));
    if waiting {
        time::every(Duration::from_secs(1)).map(|_| Message::Redraw)
    } else {
        Subscription::none()
    }
}

impl App {
    pub fn on_reconnect(&mut self, pane: PaneId, action: ReconnectAction) -> Task<Message> {
        match action {
            ReconnectAction::RetryNow => {
                if let Some(pane) = self.panes.get(&pane) {
                    pane.retry_now();
                }
                Task::none()
            }
            // Only while the card offers it, so a stale press never takes a session.
            ReconnectAction::Reattach => {
                if let Some(pane) = self
                    .panes
                    .get(&pane)
                    .filter(|pane| pane.state == PaneState::Elsewhere)
                {
                    // Another client may have left a line half typed at the prompt.
                    pane.drop_held(Dropped::Taken);
                    pane.reattach();
                }
                Task::none()
            }
            // The session keeps running on its host, as when any pane closes.
            ReconnectAction::Close => self.close_pane(pane, Closing::Detach),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_counts_down_to_the_next_try() {
        assert_eq!(when(3, Duration::ZERO), "Trying now (attempt 3).");
        assert_eq!(
            when(1, Duration::from_millis(1500)),
            "Trying again in 2 s (attempt 1)."
        );
        assert_eq!(
            when(6, Duration::from_secs(30)),
            "Trying again in 30 s (attempt 6)."
        );
    }
}
