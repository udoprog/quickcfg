//! The user's `Path` on Windows, behind a trait so that what is planned for it
//! can be tested without a registry.

use std::fmt;
use std::io;

/// Where the user's `Path` is read from and written to.
pub trait UserPath: fmt::Debug + Send + Sync {
    /// The value as it is stored, with nothing expanded, or `None` if there is
    /// none.
    fn get(&self) -> io::Result<Option<String>>;

    /// Store the value, as one which may hold `%VARIABLES%`.
    fn set(&self, value: &str) -> io::Result<()>;

    /// Tell running programs that the environment changed, so that the
    /// processes they start next see it.
    fn broadcast(&self) -> io::Result<()>;
}

/// The `Path` value under `HKCU\Environment`.
#[cfg(windows)]
#[derive(Debug)]
pub struct Registry;

#[cfg(windows)]
impl UserPath for Registry {
    fn get(&self) -> io::Result<Option<String>> {
        crate::ffi::win::registry::get_user_string("Environment", "Path")
    }

    fn set(&self, value: &str) -> io::Result<()> {
        crate::ffi::win::registry::set_user_expand_string("Environment", "Path", value)
    }

    fn broadcast(&self) -> io::Result<()> {
        crate::ffi::win::registry::broadcast_setting_change("Environment")
    }
}

/// The user's `Path`, where there is one to manage.
pub fn system() -> Option<std::sync::Arc<dyn UserPath>> {
    #[cfg(windows)]
    {
        Some(std::sync::Arc::new(Registry))
    }

    #[cfg(not(windows))]
    {
        None
    }
}
