//! What a remote pane shows while it reconnects: its last screen, dimmed, under a card
//! saying how reconnecting goes, with Retry Now and Close. The dimming takes no clicks, so
//! the screen below still scrolls, selects and searches.

use std::time::{Duration, Instant};

use iced::widget::{button, column, container, row, text};
use iced::{Background, Color, Element, Fill, Subscription, Task, time};

use crate::app::{App, Message};
use crate::chrome::{card_style, sentence};
use crate::lifecycle::Closing;
use crate::pane::{MAX_HELD, Pane, PaneId, PaneState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconnectAction {
    RetryNow,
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

/// The reconnecting card over a remote pane, while it reconnects.
pub fn reconnecting<'a>(app: &App, pane: &Pane) -> Option<Element<'a, Message>> {
    let PaneState::Reconnecting {
        attempt,
        next,
        reason,
    } = &pane.state
    else {
        return None;
    };
    let host = pane.host()?;
    let left = next.saturating_duration_since(Instant::now());
    let mut lines = column![
        text(format!("Reconnecting to {host}…")).size(14),
        text(sentence(reason)).size(12).style(text::secondary),
        text(when(*attempt, left)).size(12).style(text::secondary),
    ]
    .spacing(4);
    if pane.dropped_typing() {
        let dropped = format!(
            "More than {} KiB was typed, so none of it will be sent.",
            MAX_HELD / 1024
        );
        lines = lines.push(text(dropped).size(12));
    }
    let id = pane.id;
    let buttons = row![
        button(text("Retry Now").size(12))
            .on_press(Message::Reconnect(id, ReconnectAction::RetryNow))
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
