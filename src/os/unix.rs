//! Unix-specific implementations.

use crate::error::{Message, Result};
use crate::unit::AddMode;
use because::Context as _;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use terrarium::unix::{OpenOptionsExt as _, PermissionsExt as _};
use terrarium::{Filesystem, Metadata, OpenOptions, Permissions};

/// Convert into an executable path.
pub fn exe_path(path: &Path) -> Cow<'_, Path> {
    Cow::Borrowed(path)
}

/// Convert the given command into a path.
///
/// This adds the platform-specific extension for Windows.
pub fn command(base: &str) -> Cow<'_, Path> {
    Cow::from(Path::new(base))
}

/// Detect git command.
#[allow(unused)]
pub fn detect_git() -> Result<PathBuf> {
    Ok(PathBuf::from("git"))
}

/// Add the given modes (on top of the existing ones).
pub fn add_mode(fs: &Filesystem, add_mode: &AddMode) -> Result<()> {
    let mode = fs
        .metadata(&add_mode.path)
        .with_context(|| Message::ReadingMetadata(add_mode.path.clone()))?
        .permissions()
        .mode();

    let permissions = Permissions::from_mode(mode | add_mode.unix_mode());

    fs.set_permissions(&add_mode.path, permissions)
        .with_context(|| Message::AddingMode(add_mode.path.clone()))?;

    Ok(())
}

/// Test if the permission bits of `from` and `to` differ.
pub fn permissions_differ(from: &Metadata, to: &Metadata) -> bool {
    from.permissions() != to.permissions()
}

/// The permission bits of the given metadata.
pub fn mode(meta: &Metadata) -> Option<u32> {
    Some(meta.permissions().mode())
}

/// Let only the owner open the file which is created.
pub fn only_for_owner(options: &mut OpenOptions) {
    options.mode(0o600);
}

/// Copy the permissions of `from` onto `to`.
pub fn copy_permissions(fs: &Filesystem, from: &Path, to: &Path) -> Result<()> {
    let permissions = fs
        .metadata(from)
        .with_context(|| Message::ReadingMetadata(from.to_owned()))?
        .permissions();

    fs.set_permissions(to, permissions)
        .with_context(|| Message::CopyingPermissions(to.to_owned()))?;

    Ok(())
}
