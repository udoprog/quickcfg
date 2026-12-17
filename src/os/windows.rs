//! Windows-specific implementations.

use crate::error::{Error, Message};
use crate::unit::AddMode;
use std::borrow::Cow;
use std::env::consts;
use std::path::Path;
use terrarium::{Filesystem, Metadata};

/// Convert into an executable path.
pub fn exe_path<P>(path: &P) -> Cow<'_, Path>
where
    P: ?Sized + AsRef<Path>,
{
    let path = path.as_ref();

    if path.extension() == Some(consts::EXE_EXTENSION.as_ref()) {
        return Cow::Borrowed(path);
    }

    let mut path = path.to_owned();
    path.set_extension(consts::EXE_EXTENSION);
    Cow::Owned(path)
}

/// Convert the given command into a path.
///
/// This adds the platform-specific extension for Windows.
pub fn command<P>(base: &P) -> Cow<'_, Path>
where
    P: ?Sized + AsRef<Path>,
{
    exe_path(base)
}

/// Add the given modes (on top of the existing ones).
pub fn add_mode(_: &dyn Filesystem, mode: &AddMode) -> Result<(), Error> {
    if mode.is_executable() {
        // NB: windows files are executable if they have the .exe extension.
        if mode.path.extension() != Some(consts::EXE_EXTENSION.as_ref()) {
            return Err(Message::NotExecutable(mode.path.clone()).into());
        }
    }

    Ok(())
}

/// Test if the permission bits of `from` and `to` differ.
///
/// NB: see [copy_permissions], there is nothing for us to sync on windows.
pub fn permissions_differ(_: &Metadata, _: &Metadata) -> bool {
    false
}

/// The permission bits of the given metadata, which windows does not have.
pub fn mode(_: &Metadata) -> Option<u32> {
    None
}

/// Copy the permissions of `from` onto `to`.
///
/// NB: the only permission windows has is the readonly flag. Propagating it
/// would mark the destination readonly and cause the next copy over it to
/// fail, so this is deliberately a no-op.
pub fn copy_permissions(_: &dyn Filesystem, _: &Path, _: &Path) -> Result<(), Error> {
    Ok(())
}
