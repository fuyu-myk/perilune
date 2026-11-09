//! How a window shows itself to the desktop: the app icon on Windows and Linux, and on
//! Linux the app id that ties it to its launcher entry. macOS takes both from the bundle.

use std::io::Cursor;

use anyhow::{Context, ensure};
use iced::window;

/// The launcher entry's file name, `Icon=` and `StartupWMClass=`.
#[cfg(any(target_os = "linux", test))]
const APP_ID: &str = "perilune";
const ICON: &[u8] = include_bytes!("../../../assets/icons/png/perilune-256.png");

/// Gives a window Perilune's icon and app id.
pub fn apply(settings: window::Settings) -> window::Settings {
    window::Settings {
        icon: icon(),
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: APP_ID.to_owned(),
            ..settings.platform_specific
        },
        ..settings
    }
}

fn icon() -> Option<window::Icon> {
    if cfg!(target_os = "macos") {
        return None;
    }
    decode(ICON)
        .inspect_err(|err| eprintln!("perilune: no window icon: {err:#}"))
        .ok()
}

fn decode(png: &[u8]) -> anyhow::Result<window::Icon> {
    let mut reader = png::Decoder::new(Cursor::new(png)).read_info()?;
    let size = reader
        .output_buffer_size()
        .context("the icon is too large")?;
    let mut rgba = vec![0; size];
    let frame = reader.next_frame(&mut rgba)?;
    ensure!(
        (frame.color_type, frame.bit_depth) == (png::ColorType::Rgba, png::BitDepth::Eight),
        "the icon is not 8-bit RGBA"
    );
    rgba.truncate(frame.buffer_size());
    Ok(window::icon::from_rgba(rgba, frame.width, frame.height)?)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn the_icon_decodes_to_square_rgba() {
        let (rgba, size) = decode(ICON).expect("the icon decodes").into_raw();
        assert_eq!((size.width, size.height), (256, 256));
        assert_eq!(rgba.len(), 256 * 256 * 4);
    }

    #[test]
    fn only_8_bit_rgba_makes_an_icon() {
        assert!(decode(b"not a png").is_err());
        let mut gray = Vec::new();
        let mut encoder = png::Encoder::new(&mut gray, 2, 2);
        encoder.set_color(png::ColorType::GrayscaleAlpha);
        encoder.set_depth(png::BitDepth::Sixteen);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(&[0; 16]).expect("pixels");
        writer.finish().expect("end");
        let err = decode(&gray).expect_err("16-bit gray has the bytes of RGBA but not its colours");
        assert!(err.to_string().contains("RGBA"), "{err}");
    }

    #[test]
    fn the_launcher_entry_and_its_icons_carry_the_app_id() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let entry = std::fs::read_to_string(assets.join(format!("linux/{APP_ID}.desktop")))
            .expect("the launcher entry exists");
        for key in ["Icon", "StartupWMClass"] {
            let line = format!("{key}={APP_ID}");
            assert!(entry.lines().any(|found| found == line), "no {line}");
        }
        let icons = assets.join("icons/linux/hicolor");
        assert!(icons.join(format!("scalable/apps/{APP_ID}.svg")).is_file());
        assert!(icons.join(format!("256x256/apps/{APP_ID}.png")).is_file());
    }

    #[test]
    fn windows_keep_their_own_settings() {
        let settings = apply(window::Settings {
            exit_on_close_request: false,
            ..window::Settings::default()
        });
        assert!(!settings.exit_on_close_request);
        assert_eq!(settings.icon.is_some(), !cfg!(target_os = "macos"));
    }
}
