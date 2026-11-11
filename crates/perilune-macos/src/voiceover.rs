//! Whether VoiceOver is on, and news each time that changes, by key-value observing the
//! workspace as Apple documents for it. Elsewhere it is never on.

use crate::access::AccessError;

/// Keeps the news coming; dropping it stops it.
pub struct VoiceOverWatch {
    _watch: platform::Watch,
}

pub fn voiceover_on() -> bool {
    platform::on()
}

/// Calls `changed` with VoiceOver's state each time it turns on or off, until the watch
/// is dropped. It is called from inside AppKit, on whichever thread AppKit tells of the
/// change, so it must not call back in here.
pub fn watch_voiceover(
    changed: impl Fn(bool) + Send + Sync + 'static,
) -> Result<VoiceOverWatch, AccessError> {
    platform::watch(Box::new(changed)).map(|watch| VoiceOverWatch { _watch: watch })
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use std::ffi::c_void;

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{
        NSKeyValueObservingOptions, NSObject, NSObjectNSKeyValueObserverRegistration, NSString,
        ns_string,
    };

    use crate::access::AccessError;

    pub struct Ivars {
        changed: Box<dyn Fn(bool) + Send + Sync>,
    }

    define_class!(
        // SAFETY: NSObject asks nothing of its subclasses, and `Observer` has no `Drop`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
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
                (self.ivars().changed)(on());
            }
        }
    );

    pub struct Watch {
        workspace: Retained<NSWorkspace>,
        observer: Retained<Observer>,
    }

    fn key() -> &'static NSString {
        ns_string!("voiceOverEnabled")
    }

    pub fn on() -> bool {
        NSWorkspace::sharedWorkspace().isVoiceOverEnabled()
    }

    pub fn watch(changed: Box<dyn Fn(bool) + Send + Sync>) -> Result<Watch, AccessError> {
        let main = MainThreadMarker::new().ok_or(AccessError::NotMainThread)?;
        let observer = Observer::alloc(main).set_ivars(Ivars { changed });
        // SAFETY: NSObject's `init` takes nothing and hands back the object it was given.
        let observer: Retained<Observer> = unsafe { msg_send![super(observer), init] };
        let workspace = NSWorkspace::sharedWorkspace();
        // SAFETY: the observer answers observeValueForKeyPath:ofObject:change:context:,
        // the context is null, and `Watch` removes the observer before releasing it.
        unsafe {
            workspace.addObserver_forKeyPath_options_context(
                &observer,
                key(),
                NSKeyValueObservingOptions::New,
                std::ptr::null_mut(),
            );
        }
        Ok(Watch {
            workspace,
            observer,
        })
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            // SAFETY: `watch` added this observer for this key path, once.
            unsafe {
                self.workspace
                    .removeObserver_forKeyPath(&self.observer, key());
            }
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

    pub fn watch(_changed: Box<dyn Fn(bool) + Send + Sync>) -> Result<Watch, AccessError> {
        Ok(Watch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watching_needs_the_main_thread_where_appkit_is() {
        let watched = watch_voiceover(|_| {});
        if cfg!(target_os = "macos") {
            assert!(matches!(watched, Err(AccessError::NotMainThread)));
        } else {
            assert!(watched.is_ok());
            assert!(!voiceover_on());
        }
    }
}
