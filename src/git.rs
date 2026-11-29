//! Git abstraction.

use anyhow::Error;
use std::fmt;
use std::path::Path;

#[cfg(not(feature = "git2"))]
#[path = "git/external.rs"]
mod system;
#[cfg(feature = "git2")]
#[path = "git/git2.rs"]
mod system;

pub trait Git: Send + fmt::Debug {
    /// The path this git instance is associated with.
    fn path(&self) -> &Path;

    /// Fetch the current branch from `origin` and check if the repo needs to
    /// be updated.
    ///
    /// A repository without an `origin` remote is reported with a warning and
    /// never needs an update.
    fn needs_update(&self) -> Result<bool, Error>;

    /// Check if the local repository has not been modified without comitting.
    fn is_fresh(&self) -> Result<bool, Error>;

    /// Force update repo.
    fn force_update(&self) -> Result<(), Error>;

    /// Fast-forward the repo to what was fetched by [`Git::needs_update`].
    ///
    /// If the local branch has diverged from the remote no merge is attempted,
    /// a warning is logged instead and `false` is returned. Returns `true` if
    /// HEAD was moved.
    fn update(&self) -> Result<bool, Error>;
}

pub trait GitSystem: Send + Sync {
    fn test(&self) -> Result<bool, Error> {
        Ok(true)
    }

    /// Clone the given path.
    fn clone(&self, url: &str, path: &Path) -> Result<Box<dyn Git>, Error>;

    /// Open the given repository.
    fn open(&self, path: &Path) -> Result<Box<dyn Git>, Error>;
}

/// Open the given path.
pub fn setup() -> Result<Box<dyn GitSystem>, Error> {
    Ok(Box::new(system::GitSystem::new()))
}
