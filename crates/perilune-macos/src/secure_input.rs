//! macOS's Secure Keyboard Entry: while it is on, other apps cannot read what is typed,
//! as with a password field. Elsewhere it does nothing.

/// Holds Secure Keyboard Entry on while it says so, and turns it off when dropped.
#[derive(Debug, Default)]
pub struct SecureInput {
    on: bool,
}

#[derive(Debug, thiserror::Error)]
#[error("Secure Keyboard Entry could not be turned {state} (status {status})")]
pub struct SecureInputError {
    state: &'static str,
    status: i32,
}

impl SecureInput {
    /// Turns it on or off. Asking for what is already so does nothing, which keeps the
    /// system's count of requests balanced.
    pub fn set(&mut self, on: bool) -> Result<(), SecureInputError> {
        if on == self.on {
            return Ok(());
        }
        platform::set(on)?;
        self.on = on;
        Ok(())
    }

    pub fn is_on(&self) -> bool {
        self.on
    }
}

impl Drop for SecureInput {
    fn drop(&mut self) {
        if self.on
            && let Err(err) = platform::set(false)
        {
            eprintln!("perilune: {err}");
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use super::SecureInputError;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn EnableSecureEventInput() -> i32;
        fn DisableSecureEventInput() -> i32;
        #[cfg(test)]
        pub(super) fn IsSecureEventInputEnabled() -> bool;
    }

    pub(super) fn set(on: bool) -> Result<(), SecureInputError> {
        // SAFETY: neither takes arguments or touches memory of ours; each only raises or
        // lowers this process's count of secure input requests, which `SecureInput` keeps
        // balanced by calling at most once per change of state.
        let status = unsafe {
            if on {
                EnableSecureEventInput()
            } else {
                DisableSecureEventInput()
            }
        };
        if status == 0 {
            Ok(())
        } else {
            Err(SecureInputError {
                state: if on { "on" } else { "off" },
                status,
            })
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::SecureInputError;

    pub(super) fn set(_on: bool) -> Result<(), SecureInputError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_turns_on_once_and_off_once() {
        let mut secure = SecureInput::default();
        secure.set(true).expect("on");
        assert!(secure.is_on());
        #[cfg(target_os = "macos")]
        {
            #[allow(unsafe_code)]
            // SAFETY: a query with no arguments.
            let enabled = unsafe { platform::IsSecureEventInputEnabled() };
            assert!(enabled, "macOS reports it on");
        }
        secure.set(true).expect("asking again does nothing");
        secure.set(false).expect("off");
        assert!(!secure.is_on());
    }
}
