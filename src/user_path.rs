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

/// The user's `Path` with `wanted` first and then the entries of `current`
/// which are neither wanted nor `recorded`, or `None` if `current` already has
/// exactly those entries. Empty entries are ignored.
pub(crate) fn user_path_value(
    current: Option<&str>,
    wanted: &[String],
    recorded: &[String],
) -> Option<String> {
    let current = current
        .unwrap_or_default()
        .split(';')
        .filter(|e| !e.is_empty())
        .collect::<Vec<_>>();

    let mut new = wanted.iter().map(String::as_str).collect::<Vec<_>>();

    for &entry in &current {
        let ours = wanted.iter().chain(recorded).any(|e| same_entry(e, entry));

        if !ours {
            new.push(entry);
        }
    }

    if new == current {
        return None;
    }

    Some(new.join(";"))
}

/// Whether two `Path` entries name the same directory, as Windows compares
/// them: ignoring ASCII case and trailing backslashes.
pub(crate) fn same_entry(a: &str, b: &str) -> bool {
    a.trim_end_matches('\\')
        .eq_ignore_ascii_case(b.trim_end_matches('\\'))
}
