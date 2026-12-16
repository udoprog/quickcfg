//! Synchronize the configuration repository with its upstream.

use because::Context as _;
use fanfare::Scope;
use std::path::Path;

use crate::error::{Error, Message, Result};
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
/// push those which remain, each as a step of `scope`.
///
/// Refuses to do anything if there are uncommitted changes outside of
/// `.state/`. `pulled` is called once the checkout is up to date with the
/// upstream, and `push` is only called if there are local commits left.
pub fn run(
    scope: &Scope,
    git: &dyn Git,
    pulled: impl FnOnce() -> Result<()>,
    push: impl FnOnce(&Scope, &Path) -> Result<()>,
) -> Result<Outcome> {
    let mut changes = git.changes()?;
    changes.retain(|path| path != ".state" && !path.starts_with(".state/"));

    if !changes.is_empty() {
        changes.sort();

        return Err(Message::UncommittedChanges {
            path: git.path().to_owned(),
            changes: changes.join("\n  "),
        }
        .into());
    }

    let upstream = scope.step("fetching").run(|_| git.fetch_upstream())?;
    let before = git.divergence()?;

    // With local commits the upstream may also have dropped some, which the
    // rebase has to sort out even if nothing new was fetched.
    if before.ahead {
        scope
            .step("rebasing")
            .run(|_| match git.rebase(&upstream)? {
                Rebase::Conflict(paths) => {
                    Err(Error::from(Message::RebaseConflict(paths.join("\n  "))))
                }
                Rebase::Done => Ok(()),
            })?;
    } else if before.behind {
        scope.step("updating").run(|scope| git.update(scope))?;
    }

    let after = git.divergence()?;
    pulled()?;

    if after.ahead {
        scope
            .step("pushing")
            .run(|scope| push(scope, git.path()).context(Message::Pushing))?;
    }

    Ok(Outcome {
        updated: before.head != after.head,
        pushed: after.ahead,
    })
}

/// Run `git push`, connected to the terminal so that ssh and credential helpers
/// can prompt.
pub fn push(scope: &Scope, path: &Path) -> Result<()> {
    let mut command = git::command(path);
    command.arg("push");
    command.run_inherited(scope)
}

#[cfg(test)]
mod tests;
