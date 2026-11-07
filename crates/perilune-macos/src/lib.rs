//! AppKit calls the window toolkit does not expose: a translucent backdrop behind a
//! window's content, the window's light or dark appearance, and its title bar height.

use raw_window_handle::{HandleError, HasWindowHandle};

#[derive(Debug, thiserror::Error)]
pub enum WindowError {
    #[error("the window has no native handle: {0}")]
    Handle(#[from] HandleError),
    #[error("this needs a macOS window")]
    Unsupported,
    #[error("windows can only change on the main thread")]
    NotMainThread,
}

/// Shows the backdrop at `alpha`, from 0 (clear) to 1 (fully frosted), or with `None`
/// removes it. The window must have been created transparent.
pub fn set_glass(window: &impl HasWindowHandle, alpha: Option<f64>) -> Result<(), WindowError> {
    platform::set_glass(window, alpha)
}

/// Shows or hides the shadow macOS draws under the window.
pub fn set_shadow(window: &impl HasWindowHandle, shown: bool) -> Result<(), WindowError> {
    platform::set_shadow(window, shown)
}

/// Matches the title bar, traffic lights and backdrop to a dark or light theme.
pub fn set_appearance(window: &impl HasWindowHandle, dark: bool) -> Result<(), WindowError> {
    platform::set_appearance(window, dark)
}

/// Points between the top of the window and its content area, which a window whose
/// content extends under the title bar keeps clear.
pub fn titlebar_height(window: &impl HasWindowHandle) -> Result<f64, WindowError> {
    platform::titlebar_height(window)
}

/// Pops `menu` up at the pointer over the window, returning once it closes. A choice
/// arrives through muda's menu events like any other.
#[cfg(target_os = "macos")]
pub fn show_context_menu(
    window: &impl HasWindowHandle,
    menu: &dyn muda::ContextMenu,
) -> Result<(), WindowError> {
    platform::show_context_menu(window, menu)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use objc2::rc::Retained;
    use objc2::runtime::NSObjectProtocol;
    use objc2::{ClassType, MainThreadMarker};
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSAutoresizingMaskOptions, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
        NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowOrderingMode,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::WindowError;

    /// Below the Metal layer the window's content view renders into, which is a
    /// sibling of the layers of its subviews.
    const BEHIND_CONTENT: f64 = -1.0;

    /// Runs `with` on the window's content view, on the main thread.
    fn with_view<T>(
        window: &impl HasWindowHandle,
        with: impl FnOnce(MainThreadMarker, &NSView) -> T,
    ) -> Result<T, WindowError> {
        let handle = window.window_handle()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return Err(WindowError::Unsupported);
        };
        let main = MainThreadMarker::new().ok_or(WindowError::NotMainThread)?;
        // SAFETY: an AppKit window handle points at the window's live content view, and
        // the toolkit only hands it out on the main thread while the window exists. The
        // view is borrowed no longer than `handle`, which keeps that guarantee in force.
        let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        Ok(with(main, view))
    }

    fn window_of(view: &NSView) -> Result<Retained<NSWindow>, WindowError> {
        view.window().ok_or(WindowError::Unsupported)
    }

    /// An existing backdrop only changes its alpha, so dragging a slider never rebuilds it.
    pub fn set_glass(window: &impl HasWindowHandle, alpha: Option<f64>) -> Result<(), WindowError> {
        with_view(window, |main, view| match (alpha, backdrop_of(view)) {
            (None, _) => remove_backdrops(view),
            (Some(alpha), Some(backdrop)) => backdrop.setAlphaValue(alpha),
            (Some(alpha), None) => add_backdrop(main, view).setAlphaValue(alpha),
        })
    }

    /// The HUD material kept active, so it looks the same whether or not the window has
    /// focus instead of dimming and darkening again as focus comes and goes.
    fn add_backdrop(main: MainThreadMarker, view: &NSView) -> Retained<NSVisualEffectView> {
        let backdrop = NSVisualEffectView::initWithFrame(main.alloc(), view.bounds());
        backdrop.setMaterial(NSVisualEffectMaterial::HUDWindow);
        backdrop.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        backdrop.setState(NSVisualEffectState::Active);
        backdrop.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        backdrop.setWantsLayer(true);
        view.addSubview_positioned_relativeTo(&backdrop, NSWindowOrderingMode::Below, None);
        if let Some(layer) = backdrop.layer() {
            layer.setZPosition(BEHIND_CONTENT);
        }
        backdrop
    }

    fn backdrop_of(view: &NSView) -> Option<Retained<NSView>> {
        view.subviews()
            .iter()
            .find(|subview| subview.isKindOfClass(NSVisualEffectView::class()))
    }

    fn remove_backdrops(view: &NSView) {
        for subview in view.subviews().iter() {
            if subview.isKindOfClass(NSVisualEffectView::class()) {
                subview.removeFromSuperview();
            }
        }
    }

    pub fn set_shadow(window: &impl HasWindowHandle, shown: bool) -> Result<(), WindowError> {
        with_view(window, |_, view| {
            window_of(view)?.setHasShadow(shown);
            Ok(())
        })?
    }

    pub fn set_appearance(window: &impl HasWindowHandle, dark: bool) -> Result<(), WindowError> {
        with_view(window, |_, view| {
            let window = window_of(view)?;
            // SAFETY: AppKit's appearance names are immutable strings it initialises
            // before any window exists.
            let name = unsafe {
                if dark {
                    NSAppearanceNameDarkAqua
                } else {
                    NSAppearanceNameAqua
                }
            };
            window.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
            Ok(())
        })?
    }

    pub fn titlebar_height(window: &impl HasWindowHandle) -> Result<f64, WindowError> {
        with_view(window, |_, view| {
            let window = window_of(view)?;
            Ok(window.frame().size.height - window.contentLayoutRect().size.height)
        })?
    }

    pub fn show_context_menu(
        window: &impl HasWindowHandle,
        menu: &dyn muda::ContextMenu,
    ) -> Result<(), WindowError> {
        with_view(window, |_, view| {
            let view: *const NSView = view;
            // SAFETY: `view` is the window's live content view, borrowed from its handle
            // on the main thread for the length of this call, as muda requires.
            unsafe { menu.show_context_menu_for_nsview(view.cast(), None) };
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use raw_window_handle::HasWindowHandle;

    use super::WindowError;

    pub fn set_glass(
        _window: &impl HasWindowHandle,
        alpha: Option<f64>,
    ) -> Result<(), WindowError> {
        match alpha {
            Some(_) => Err(WindowError::Unsupported),
            None => Ok(()),
        }
    }

    pub fn set_shadow(_window: &impl HasWindowHandle, _shown: bool) -> Result<(), WindowError> {
        Ok(())
    }

    pub fn set_appearance(_window: &impl HasWindowHandle, _dark: bool) -> Result<(), WindowError> {
        Ok(())
    }

    pub fn titlebar_height(_window: &impl HasWindowHandle) -> Result<f64, WindowError> {
        Ok(0.0)
    }
}
