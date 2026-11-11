//! Whether VoiceOver or Switch Control is on, the assistive apps that need every change
//! told at once, and news each time that changes, by key-value observing the workspace
//! as Apple documents for both. Elsewhere neither is ever on.

use crate::access::AccessError;

/// Keeps the news coming; dropping it stops it.
pub struct VoiceOverWatch {
    _watch: platform::Watch,
}

/// Whether VoiceOver or Switch Control is on.
pub fn voiceover_on() -> bool {
    platform::on()
}

/// Calls `changed` each time VoiceOver or Switch Control turns on or off, until the watch
/// is dropped. It is called from inside AppKit, on whichever thread AppKit tells of the
/// change, so it must not call back in here; news from two threads can arrive out of
/// order, so `voiceover_on` read later on one thread says how things stand.
pub fn watch_voiceover(
    changed: impl Fn() + Send + Sync + 'static,
) -> Result<VoiceOverWatch, AccessError> {
    platform::watch(Box::new(changed)).map(|watch| VoiceOverWatch { _watch: watch })
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use std::ffi::c_void;

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{AnyThread, DefinedClass, define_class, msg_send};
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{
        NSKeyValueObservingOptions, NSObject, NSObjectNSKeyValueObserverRegistration, NSString,
        ns_string,
    };

    use crate::access::AccessError;

    pub struct Ivars {
        changed: Box<dyn Fn() + Send + Sync>,
    }

    define_class!(
        // SAFETY: NSObject asks nothing of its subclasses, and `Observer` has no `Drop`.
        // AppKit may tell of a change on any thread, so it may be used on any; its one
        // ivar is Send and Sync.
        #[unsafe(super(NSObject))]
        #[name = "PeriluneVoiceOverObserver"]
        #[ivars = Ivars]
        pub struct Observer;

        impl Observer {
            // SAFETY: the signature matches observeValueForKeyPath:ofObject:change:context:,
            // `v@:@@@^v`: three objects, each possibly nil, and the context pointer.
            #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
            fn observe(
                &self,
                _path: Option<&NSString>,
                _object: Option<&AnyObject>,
                _change: Option<&AnyObject>,
                _context: *mut c_void,
            ) {
                (self.ivars().changed)();
            }
        }
    );

    pub struct Watch {
        workspace: Retained<NSWorkspace>,
        observer: Retained<Observer>,
    }

    fn keys() -> [&'static NSString; 2] {
        [
            ns_string!("voiceOverEnabled"),
            ns_string!("switchControlEnabled"),
        ]
    }

    pub fn on() -> bool {
        let workspace = NSWorkspace::sharedWorkspace();
        workspace.isVoiceOverEnabled() || workspace.isSwitchControlEnabled()
    }

    pub fn watch(changed: Box<dyn Fn() + Send + Sync>) -> Result<Watch, AccessError> {
        let observer = Observer::alloc().set_ivars(Ivars { changed });
        // SAFETY: NSObject's `init` takes nothing and hands back the object it was given.
        let observer: Retained<Observer> = unsafe { msg_send![super(observer), init] };
        let workspace = NSWorkspace::sharedWorkspace();
        for key in keys() {
            // SAFETY: the observer answers observeValueForKeyPath:ofObject:change:context:,
            // the context is null, and `Watch` removes it for each key before releasing it.
            unsafe {
                workspace.addObserver_forKeyPath_options_context(
                    &observer,
                    key,
                    NSKeyValueObservingOptions::New,
                    std::ptr::null_mut(),
                );
            }
        }
        Ok(Watch {
            workspace,
            observer,
        })
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            for key in keys() {
                // SAFETY: `watch` added this observer for each of these key paths, once.
                unsafe {
                    self.workspace
                        .removeObserver_forKeyPath(&self.observer, key)
                };
            }
            // A change told on another thread as this runs may still reach the observer,
            // which observing does not retain, so it is never released.
            std::mem::forget(self.observer.clone());
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use crate::access::AccessError;

    pub struct Watch;

    pub fn on() -> bool {
        false
    }

    pub fn watch(_changed: Box<dyn Fn() + Send + Sync>) -> Result<Watch, AccessError> {
        Ok(Watch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watch_starts_and_stops_from_any_thread() {
        let watched = watch_voiceover(|| {});
        assert!(watched.is_ok());
        drop(watched);
        if cfg!(not(target_os = "macos")) {
            assert!(!voiceover_on());
        }
    }
}
