//! Display sleep and screensaver inhibition during active video playback.
//!
//! Uses `SetThreadExecutionState` on Windows and restores normal power policy automatically on
//! pause or [`Drop`]. Thread-safe interior atomic state allows calling [`SleepInhibitor::set_active`]
//! and [`SleepInhibitor::set_inhibited`] through shared `&self` references.

use std::sync::atomic::{AtomicU8, Ordering};

use crate::PlatformError;

const STATE_NONE: u8 = 0;
const STATE_DISPLAY_AND_SYSTEM: u8 = 1;
const STATE_SYSTEM_ONLY: u8 = 2;

/// Level of operating system sleep inhibition requested during playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SleepInhibitKind {
    /// Prevent both display dimming/screensaver and system idle sleep (active video playback).
    DisplayAndSystem,
    /// Prevent system idle sleep while allowing the monitor to turn off (audio-only playback).
    SystemOnly,
}

impl SleepInhibitKind {
    const fn to_raw(kind: Option<Self>) -> u8 {
        match kind {
            None => STATE_NONE,
            Some(Self::DisplayAndSystem) => STATE_DISPLAY_AND_SYSTEM,
            Some(Self::SystemOnly) => STATE_SYSTEM_ONLY,
        }
    }

    const fn from_raw(raw: u8) -> Option<Self> {
        match raw {
            STATE_DISPLAY_AND_SYSTEM => Some(Self::DisplayAndSystem),
            STATE_SYSTEM_ONLY => Some(Self::SystemOnly),
            _ => None,
        }
    }
}

/// RAII guard inhibiting display and system idle sleep while media plays.
#[derive(Debug, Default)]
pub struct SleepInhibitor {
    active: AtomicU8,
}

impl SleepInhibitor {
    /// Creates an inactive [`SleepInhibitor`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active: AtomicU8::new(STATE_NONE),
        }
    }

    /// Acquires sleep inhibition immediately for `kind` and returns an RAII guard.
    ///
    /// # Errors
    /// Returns [`PlatformError::PowerInhibit`] if the OS rejects the power state change.
    pub fn acquire(kind: SleepInhibitKind) -> Result<Self, PlatformError> {
        let guard = Self::new();
        guard.set_inhibited(Some(kind))?;
        Ok(guard)
    }

    /// Convenience helper toggling display + system sleep inhibition on (`true`) or off (`false`).
    ///
    /// # Errors
    /// Returns [`PlatformError::PowerInhibit`] if the OS rejects the power state change.
    pub fn set_active(&self, active: bool) -> Result<(), PlatformError> {
        self.set_inhibited(active.then_some(SleepInhibitKind::DisplayAndSystem))
    }

    /// Updates sleep inhibition to `kind`, or releases inhibition when `None`.
    ///
    /// # Errors
    /// Returns [`PlatformError::PowerInhibit`] if the OS rejects the power state change.
    pub fn set_inhibited(&self, kind: Option<SleepInhibitKind>) -> Result<(), PlatformError> {
        let target = SleepInhibitKind::to_raw(kind);
        if self.active.load(Ordering::Acquire) == target {
            return Ok(());
        }
        apply_os_inhibit(kind)?;
        self.active.store(target, Ordering::Release);
        Ok(())
    }

    /// Returns `true` when sleep inhibition is currently held.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire) != STATE_NONE
    }

    /// Returns the currently active [`SleepInhibitKind`], if any.
    #[must_use]
    pub fn kind(&self) -> Option<SleepInhibitKind> {
        SleepInhibitKind::from_raw(self.active.load(Ordering::Acquire))
    }

    /// Explicitly releases sleep inhibition without dropping the guard.
    ///
    /// # Errors
    /// Returns [`PlatformError::PowerInhibit`] if the OS fails to restore normal power state.
    pub fn release(&self) -> Result<(), PlatformError> {
        self.set_inhibited(None)
    }
}

impl Drop for SleepInhibitor {
    fn drop(&mut self) {
        if self.active.swap(STATE_NONE, Ordering::AcqRel) != STATE_NONE {
            let _ = apply_os_inhibit(None);
        }
    }
}

#[cfg(target_os = "windows")]
fn apply_os_inhibit(kind: Option<SleepInhibitKind>) -> Result<(), PlatformError> {
    const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
    const ES_DISPLAY_REQUIRED: u32 = 0x0000_0002;
    const ES_CONTINUOUS: u32 = 0x8000_0000;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetThreadExecutionState(es_flags: u32) -> u32;
    }

    let flags = match kind {
        Some(SleepInhibitKind::DisplayAndSystem) => {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
        }
        Some(SleepInhibitKind::SystemOnly) => ES_CONTINUOUS | ES_SYSTEM_REQUIRED,
        None => ES_CONTINUOUS,
    };

    // SAFETY: `SetThreadExecutionState` is a thread-safe Win32 power-management call taking a
    // bitmask of valid `ES_*` flags and returning `0` on failure.
    let prev = unsafe { SetThreadExecutionState(flags) };
    if prev == 0 {
        return Err(PlatformError::PowerInhibit(
            "SetThreadExecutionState returned failure".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn apply_os_inhibit(_kind: Option<SleepInhibitKind>) -> Result<(), PlatformError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inhibitor_transitions_and_releases_cleanly_on_drop() {
        let inhibitor =
            SleepInhibitor::acquire(SleepInhibitKind::DisplayAndSystem).expect("acquire display");
        assert!(inhibitor.is_active());
        assert_eq!(inhibitor.kind(), Some(SleepInhibitKind::DisplayAndSystem));

        inhibitor
            .set_inhibited(Some(SleepInhibitKind::SystemOnly))
            .expect("switch to system only");
        assert_eq!(inhibitor.kind(), Some(SleepInhibitKind::SystemOnly));

        inhibitor.set_active(false).expect("deactivate");
        assert!(!inhibitor.is_active());
        assert_eq!(inhibitor.kind(), None);

        inhibitor.set_active(true).expect("reactivate");
        assert_eq!(inhibitor.kind(), Some(SleepInhibitKind::DisplayAndSystem));
        inhibitor.release().expect("release");
        assert!(!inhibitor.is_active());

        // Re-acquire and allow Drop to release automatically.
        inhibitor.set_active(true).expect("re-acquire");
        drop(inhibitor);
    }
}
