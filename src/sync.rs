//! Synchronize the configuration repository with its upstream.

use anyhow::{Context as _, Result, bail};
use std::path::Path;

use crate::git::{self, Git, Rebase};

/// What [`run`] did.
#[derive(Debug)]
pub struct Outcome {
    /// The checkout moved to another commit.
    pub updated: bool,
    /// There were local commits, which have been pushed.
    pub pushed: bool,
}

/// Fetch the upstream of the current branch, rebase local commits onto it and
/// push those which remain.
///
/// Refuses to do anything if there are uncommitted changes outside of
/// `.state/`. `pulled` is called once the checkout is up to date with the
/// upstream, and `push` is only called if there are local commits left.
pub fn run(
    git: &dyn Git,
    pulled: impl FnOnce() -> Result<()>,
    push: impl FnOnce(&Path) -> Result<()>,
) -> Result<Outcome> {
    let mut changes = git.changes().context("Checking for uncommitted changes")?;
    changes.retain(|path| path != ".state" && !path.starts_with(".state/"));

    if !changes.is_empty() {
        changes.sort();

        bail!(
            "Uncommitted changes in {}, commit or remove them first:\n  {}",
            git.path().display(),
            changes.join("\n  ")
        );
    }

    let upstream = git.fetch_upstream().context("Fetching upstream")?;
    let before = git.divergence()?;

    // With local commits the upstream may also have dropped some, which the
    // rebase has to sort out even if nothing new was fetched.
    if before.ahead {
        if let Rebase::Conflict(paths) = git.rebase(&upstream).context("Rebasing")? {
            bail!(
                "Local commits conflict with upstream, the rebase has been aborted. Conflicting files:\n  {}",
                paths.join("\n  ")
            );
        }
    } else if before.behind {
        git.update().context("Fast-forwarding")?;
    }

    let after = git.divergence()?;
    pulled()?;

    if after.ahead {
        push(git.path()).context("Pushing local commits")?;
    }

    Ok(Outcome {
        updated: before.head != after.head,
        pushed: after.ahead,
    })
}

/// Run `git push`, connected to the terminal so that ssh and credential helpers
/// can prompt.
pub fn push(path: &Path) -> Result<()> {
    let mut command = git::command(path);
    command.arg("push");
    Ok(command.run_inherited()?)
}

#[cfg(test)]
mod tests;
