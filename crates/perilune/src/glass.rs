//! Liquid Glass behind a window's content on macOS 26, or a blurred backdrop on
//! earlier releases. Elsewhere windows stay as they are.

use iced::{Task, window};

use crate::app::Message;

/// The theme background's alpha over the window: solid unless glass or transparency
/// is wanted.
pub fn background_alpha(config: &perilune_config::Config) -> f32 {
    if config.app.glass || config.app.opacity < 1.0 {
        config.app.opacity
    } else {
        1.0
    }
}

pub fn set(window: window::Id, enabled: bool) -> Task<Message> {
    window::run(window, move |handle| apply(handle, enabled)).discard()
}

fn apply(handle: &dyn window::Window, enabled: bool) {
    if let Err(err) = perilune_macos::set_glass(&handle, enabled) {
        eprintln!("perilune: could not change the window glass: {err}");
    }
}
