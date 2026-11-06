//! A glass backdrop behind a window's content: Liquid Glass on macOS 26, a blurred
//! window background on earlier releases.

use raw_window_handle::{HandleError, HasWindowHandle};

#[derive(Debug, thiserror::Error)]
pub enum GlassError {
    #[error("the window has no native handle: {0}")]
    Handle(#[from] HandleError),
    #[error("glass windows need macOS")]
    Unsupported,
    #[error("glass can only change on the main thread")]
    NotMainThread,
}

/// Adds or removes the backdrop. The window must have been created transparent.
pub fn set_glass(window: &impl HasWindowHandle, enabled: bool) -> Result<(), GlassError> {
    platform::set_glass(window, enabled)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, NSObjectProtocol};
    use objc2::{ClassType, MainThreadMarker};
    use objc2_app_kit::{
        NSAutoresizingMaskOptions, NSGlassEffectView, NSView, NSVisualEffectBlendingMode,
        NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::GlassError;

    /// Below the Metal layer the window's content view renders into, which is a
    /// sibling of the layers of its subviews.
    const BEHIND_CONTENT: f64 = -1.0;

    pub fn set_glass(window: &impl HasWindowHandle, enabled: bool) -> Result<(), GlassError> {
        let handle = window.window_handle()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return Err(GlassError::Unsupported);
        };
        let main = MainThreadMarker::new().ok_or(GlassError::NotMainThread)?;
        // SAFETY: an AppKit window handle points at the window's live content view, and
        // the toolkit only hands it out on the main thread while the window exists. The
        // view is borrowed no longer than `handle`, which keeps that guarantee in force.
        let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        remove_backdrops(view);
        if enabled {
            let backdrop = backdrop(main, view);
            backdrop.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            backdrop.setWantsLayer(true);
            view.addSubview_positioned_relativeTo(&backdrop, NSWindowOrderingMode::Below, None);
            if let Some(layer) = backdrop.layer() {
                layer.setZPosition(BEHIND_CONTENT);
            }
        }
        Ok(())
    }

    fn glass_class() -> Option<&'static AnyClass> {
        AnyClass::get(c"NSGlassEffectView")
    }

    fn backdrop(main: MainThreadMarker, view: &NSView) -> Retained<NSView> {
        let frame = view.bounds();
        if glass_class().is_some() {
            return Retained::into_super(NSGlassEffectView::initWithFrame(main.alloc(), frame));
        }
        let blur = NSVisualEffectView::initWithFrame(main.alloc(), frame);
        blur.setMaterial(NSVisualEffectMaterial::UnderWindowBackground);
        blur.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        blur.setState(NSVisualEffectState::Active);
        Retained::into_super(blur)
    }

    fn remove_backdrops(view: &NSView) {
        let glass = glass_class();
        for subview in view.subviews().iter() {
            let is_backdrop = subview.isKindOfClass(NSVisualEffectView::class())
                || glass.is_some_and(|class| subview.isKindOfClass(class));
            if is_backdrop {
                subview.removeFromSuperview();
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use raw_window_handle::HasWindowHandle;

    use super::GlassError;

    pub fn set_glass(_window: &impl HasWindowHandle, enabled: bool) -> Result<(), GlassError> {
        if enabled {
            Err(GlassError::Unsupported)
        } else {
            Ok(())
        }
    }
}
