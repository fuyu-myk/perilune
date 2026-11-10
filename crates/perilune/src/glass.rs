//! A blurred, translucent backdrop behind a window's content on macOS. Elsewhere
//! windows stay as they are.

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

/// On macOS the window's content extends under a transparent title bar.
pub fn content_under_titlebar() -> window::settings::PlatformSpecific {
    #[cfg(target_os = "macos")]
    {
        window::settings::PlatformSpecific {
            titlebar_transparent: true,
            fullsize_content_view: true,
            ..window::settings::PlatformSpecific::default()
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        window::settings::PlatformSpecific::default()
    }
}

/// What sits behind a window's content.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Backdrop {
    /// How much of the frosted glass shows, if there is any.
    glass: Option<f32>,
    /// Only a solid window keeps its shadow. Under a translucent one the shadow shows
    /// through, and darkens the window each time focus returns and the shadow deepens.
    shadow: bool,
}

impl Backdrop {
    pub fn of(config: &perilune_config::Config) -> Self {
        Self {
            glass: config
                .app
                .glass
                .then_some(1.0 - config.app.glass_transparency),
            shadow: background_alpha(config) >= 1.0,
        }
    }
}

pub fn set(window: window::Id, backdrop: Backdrop) -> Task<Message> {
    window::run(window, move |handle| {
        if let Err(err) = perilune_macos::set_glass(&handle, backdrop.glass.map(f64::from)) {
            eprintln!("perilune: could not change the window glass: {err}");
        }
        if let Err(err) = perilune_macos::set_shadow(&handle, backdrop.shadow) {
            eprintln!("perilune: could not change the window shadow: {err}");
        }
    })
    .discard()
}

pub fn appearance(window: window::Id, dark: bool) -> Task<Message> {
    window::run(window, move |handle| {
        if let Err(err) = perilune_macos::set_appearance(&handle, dark) {
            eprintln!("perilune: could not match the window to the theme: {err}");
        }
    })
    .discard()
}

pub fn measure_titlebar(window: window::Id) -> Task<Message> {
    window::run(window, |handle| perilune_macos::titlebar_height(&handle)).then(move |height| {
        match height {
            Ok(height) => Task::done(Message::TitlebarHeight(window, height as f32)),
            Err(err) => {
                eprintln!("perilune: could not measure the title bar: {err}");
                Task::none()
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use perilune_config::Config;

    use super::*;

    fn config(glass: bool, opacity: f32) -> Config {
        let mut config = Config::default();
        config.app.glass = glass;
        config.app.opacity = opacity;
        config
    }

    #[test]
    fn only_a_solid_window_keeps_its_shadow() {
        let solid = Backdrop::of(&config(false, 1.0));
        assert!(solid.shadow && solid.glass.is_none());
        let glass = Backdrop::of(&config(true, 0.6));
        assert!(!glass.shadow && glass.glass == Some(1.0));
        assert!(!Backdrop::of(&config(false, 0.8)).shadow);
        assert!(Backdrop::of(&config(true, 1.0)).shadow);
    }

    #[test]
    fn changing_only_the_opacity_can_change_the_backdrop() {
        assert_ne!(
            Backdrop::of(&config(false, 1.0)),
            Backdrop::of(&config(false, 0.9))
        );
        assert_eq!(
            Backdrop::of(&config(true, 0.6)),
            Backdrop::of(&config(true, 0.7))
        );
    }

    #[test]
    fn transparency_fades_the_glass() {
        let mut clearer = config(true, 0.6);
        clearer.app.glass_transparency = 0.25;
        assert_eq!(Backdrop::of(&clearer).glass, Some(0.75));
        clearer.app.glass = false;
        assert_eq!(Backdrop::of(&clearer).glass, None);
    }
}
