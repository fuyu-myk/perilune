//! Gives each window a reader for screen readers such as VoiceOver: AccessKit's adapter,
//! added to the window's content view before the window first shows. Adapters are kept
//! by a key the app chooses, on the main thread, and dropped when the window closes.
//! Elsewhere every call does nothing.

use accesskit::{ActionHandler, ActivationHandler, TreeUpdate};
use raw_window_handle::{HandleError, HasWindowHandle};

#[derive(Debug, thiserror::Error)]
pub enum AccessError {
    #[error("the window has no native handle: {0}")]
    Handle(#[from] HandleError),
    #[error("this needs an AppKit window")]
    Unsupported,
    #[error("readers can only be reached on the main thread")]
    NotMainThread,
    #[error("the window already has a reader")]
    Attached,
    #[error("the window already shows")]
    Shown,
    #[error("the window's view is already observed as {0}")]
    Observed(String),
    #[error("the reader could not be added")]
    Failed,
    #[error("the readers are busy with another call")]
    Busy,
}

/// Adds a reader to the window. `activation` hands it a first tree when a screen reader
/// first asks, and `actions` takes what the screen reader asks to be done. Both are called
/// on the main thread from inside AppKit, so neither may call back in here.
pub fn attach(
    window: &impl HasWindowHandle,
    key: u64,
    activation: impl ActivationHandler + 'static,
    actions: impl ActionHandler + 'static,
) -> Result<(), AccessError> {
    platform::attach(window, key, activation, actions)
}

/// Sends the tree `build` makes, which it is asked for only while a screen reader listens.
pub fn update(key: u64, build: impl FnOnce() -> TreeUpdate) -> Result<(), AccessError> {
    platform::update(key, build)
}

/// Tells the reader whether its window has the keyboard.
pub fn focus(key: u64, focused: bool) -> Result<(), AccessError> {
    platform::focus(key, focused)
}

/// Takes the reader away, giving the view back its own class.
pub fn detach(key: u64) -> Result<(), AccessError> {
    platform::detach(key)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use accesskit::{ActionHandler, ActivationHandler, TreeUpdate};
    use accesskit_macos::{QueuedEvents, SubclassingAdapter};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{MainThreadMarker, msg_send};
    use objc2_app_kit::NSView;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::AccessError;

    thread_local! {
        static ADAPTERS: RefCell<HashMap<u64, SubclassingAdapter>> = RefCell::new(HashMap::new());
    }

    /// Runs `with` on the registry, failing rather than waiting if it is already in use.
    fn with_adapters<T>(
        with: impl FnOnce(&mut HashMap<u64, SubclassingAdapter>) -> T,
    ) -> Result<T, AccessError> {
        MainThreadMarker::new().ok_or(AccessError::NotMainThread)?;
        ADAPTERS.with(|adapters| {
            let mut adapters = adapters.try_borrow_mut().map_err(|_| AccessError::Busy)?;
            Ok(with(&mut adapters))
        })
    }

    pub fn attach(
        window: &impl HasWindowHandle,
        key: u64,
        activation: impl ActivationHandler + 'static,
        actions: impl ActionHandler + 'static,
    ) -> Result<(), AccessError> {
        MainThreadMarker::new().ok_or(AccessError::NotMainThread)?;
        let handle = window.window_handle()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return Err(AccessError::Unsupported);
        };
        if with_adapters(|adapters| adapters.contains_key(&key))? {
            return Err(AccessError::Attached);
        }
        // SAFETY: an AppKit window handle points at the window's live content view, and
        // the toolkit only hands it out on the main thread, checked above, while the
        // window exists. The view is borrowed no longer than `handle`.
        let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        if view.window().is_some_and(|window| window.isVisible()) {
            return Err(AccessError::Shown);
        }
        // Key-value observing swaps in a subclass of its own that hides behind `class`.
        // AccessKit panics on such a view, so it is left alone.
        // SAFETY: `class` takes no arguments and returns the class the object claims.
        let claimed: &AnyClass = unsafe { msg_send![view, class] };
        let actual = AnyObject::class(view);
        if !std::ptr::eq(claimed, actual) {
            return Err(AccessError::Observed(
                actual.name().to_string_lossy().into_owned(),
            ));
        }
        // The checks above rule out each panic AccessKit documents; anything else it
        // panics on leaves the window without a reader rather than taking the app down.
        let adapter = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: the pointer is the window's content view, valid as shown above;
            // the adapter retains it for as long as it lives.
            unsafe { SubclassingAdapter::new(appkit.ns_view.as_ptr(), activation, actions) }
        }))
        .map_err(|_| AccessError::Failed)?;
        with_adapters(|adapters| adapters.insert(key, adapter))?;
        Ok(())
    }

    /// AppKit hears of the changes only once the registry is free again, since a screen
    /// reader may answer them at once.
    fn raise(events: Option<QueuedEvents>) {
        if let Some(events) = events {
            events.raise();
        }
    }

    pub fn update(key: u64, build: impl FnOnce() -> TreeUpdate) -> Result<(), AccessError> {
        let events = with_adapters(|adapters| {
            adapters
                .get_mut(&key)
                .and_then(|adapter| adapter.update_if_active(build))
        })?;
        raise(events);
        Ok(())
    }

    pub fn focus(key: u64, focused: bool) -> Result<(), AccessError> {
        let events = with_adapters(|adapters| {
            adapters
                .get_mut(&key)
                .and_then(|adapter| adapter.update_view_focus_state(focused))
        })?;
        raise(events);
        Ok(())
    }

    pub fn detach(key: u64) -> Result<(), AccessError> {
        let adapter = with_adapters(|adapters| adapters.remove(&key))?;
        // Dropped outside the registry, since that hands the view back to AppKit.
        drop(adapter);
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use accesskit::{ActionHandler, ActivationHandler, TreeUpdate};
    use raw_window_handle::HasWindowHandle;

    use super::AccessError;

    pub fn attach(
        _window: &impl HasWindowHandle,
        _key: u64,
        _activation: impl ActivationHandler + 'static,
        _actions: impl ActionHandler + 'static,
    ) -> Result<(), AccessError> {
        Ok(())
    }

    pub fn update(_key: u64, _build: impl FnOnce() -> TreeUpdate) -> Result<(), AccessError> {
        Ok(())
    }

    pub fn focus(_key: u64, _focused: bool) -> Result<(), AccessError> {
        Ok(())
    }

    pub fn detach(_key: u64) -> Result<(), AccessError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readers_are_never_reached_off_the_main_thread_or_without_a_window() {
        let build = || -> TreeUpdate { unreachable!("no reader listens") };
        if cfg!(target_os = "macos") {
            // Tests run off the main thread, where AppKit must not be touched.
            assert!(matches!(update(7, build), Err(AccessError::NotMainThread)));
            assert!(matches!(focus(7, true), Err(AccessError::NotMainThread)));
            assert!(matches!(detach(7), Err(AccessError::NotMainThread)));
        } else {
            assert!(update(7, build).is_ok());
            assert!(focus(7, true).is_ok());
            assert!(detach(7).is_ok());
        }
    }
}
