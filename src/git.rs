//! Git abstraction.

use crate::error::{Message, Result};
use crate::{Command, os};
use because::Context as _;
use fanfare::Scope;
use std::fmt;
use std::path::Path;

#[cfg(not(feature = "gix"))]
#[path = "git/external.rs"]
mod system;
#[cfg(feature = "gix")]
#[path = "git/gix.rs"]
mod system;

/// The upstream branch fetched by [`Git::fetch_upstream`].
#[derive(Debug)]
pub struct Upstream {
    /// The tracking branch, or else the fetched commit.
    pub onto: String,
    /// Whether `onto` is a tracking branch. Its reflog tells local commits
    /// apart from those the upstream has since dropped.
    pub tracking: bool,
}

/// How `HEAD` relates to the fetched upstream commit.
#[derive(Debug)]
pub struct Divergence {
    /// The commit `HEAD` points to.
    pub head: String,
    /// `HEAD` has commits which the upstream lacks.
    pub ahead: bool,
    /// The upstream has commits which `HEAD` lacks.
    pub behind: bool,
}

/// The outcome of [`Git::rebase`].
#[derive(Debug)]
pub enum Rebase {
    Done,
    /// The rebase was aborted because of conflicts in the given paths.
    Conflict(Vec<String>),
}

pub trait Git: Send + fmt::Debug {
    /// The path this git instance is associated with.
    fn path(&self) -> &Path;

    /// Fetch the current branch from `origin` and check if the repo needs to
    /// be updated.
    ///
    /// A repository without an `origin` remote is reported with a warning to
    /// `scope` and never needs an update.
    fn needs_update(&self, scope: &Scope) -> Result<bool>;

    /// Check if the local repository has not been modified without comitting.
    fn is_fresh(&self) -> Result<bool>;

    /// Force update repo.
    fn force_update(&self) -> Result<()>;

    /// Fast-forward the repo to what was fetched by [`Git::needs_update`].
    ///
    /// If the local branch has diverged from the remote no merge is attempted,
    /// a warning is reported to `scope` instead and `false` is returned.
    /// Returns `true` if HEAD was moved.
    fn update(&self, scope: &Scope) -> Result<bool>;

    /// Paths with uncommitted changes, including untracked files which are not
    /// ignored.
    fn changes(&self) -> Result<Vec<String>>;

    /// Commit the files at `paths`, relative to the repository, as they are
    /// in the working tree, in one commit, leaving any other changes
    /// uncommitted.
    fn commit(&self, paths: &[&str], message: &str) -> Result<()>;

    /// Fetch the upstream of the current branch, updating its tracking branch.
    fn fetch_upstream(&self) -> Result<Upstream>;

    /// Compare `HEAD` to what was fetched by [`Git::fetch_upstream`].
    fn divergence(&self) -> Result<Divergence>;

    /// Rebase local commits onto the upstream, keeping merges.
    ///
    /// This runs the `git` command with every backend, since gitoxide cannot
    /// rebase.
    fn rebase(&self, upstream: &Upstream) -> Result<Rebase> {
        rebase(self.path(), upstream).with_context(|| Message::Rebasing(self.path().to_owned()))
    }
}

pub trait GitSystem: Send + Sync {
    fn test(&self) -> Result<bool> {
        Ok(true)
    }

    /// Clone the given path.
    fn clone(&self, url: &str, path: &Path) -> Result<Box<dyn Git>>;

    /// Open the given repository.
    fn open(&self, path: &Path) -> Result<Box<dyn Git>>;
}

/// The `git` command, run in the repository at `path`.
pub(crate) fn command(path: &Path) -> Command {
    let mut command = Command::new(os::command("git"));
    command.working_directory(path);
    command
}

fn rebase(path: &Path, upstream: &Upstream) -> Result<Rebase> {
    // Never abort a rebase which someone else started.
    if rebasing(path)? {
        return Err(Message::RebaseInProgress(path.to_owned()).into());
    }

    let mut rebase = command(path);
    rebase.args(["rebase", "--rebase-merges"]);

    if upstream.tracking {
        rebase.arg("--fork-point");
    }

    rebase.arg(&upstream.onto);

    let Err(error) = rebase.run_checked() else {
        return Ok(Rebase::Done);
    };

    if !rebasing(path)? {
        return Err(error);
    }

    let mut diff = command(path);
    diff.args(["diff", "--name-only", "-z", "--diff-filter=U"]);
    let conflicts = diff.run_stdout();

    let mut abort = command(path);
    abort.args(["rebase", "--abort"]);
    abort.run_checked().context(Message::AbortingRebase)?;

    let conflicts = conflicts?
        .split_terminator('\0')
        .map(str::to_owned)
        .collect::<Vec<_>>();

    if conflicts.is_empty() {
        return Err(error);
    }

    Ok(Rebase::Conflict(conflicts))
}

fn rebasing(path: &Path) -> Result<bool> {
    for name in ["rebase-merge", "rebase-apply"] {
        let mut command = command(path);
        command.args(["rev-parse", "--git-path", name]);

        if path.join(command.run_stdout()?.trim_end()).exists() {
            return Ok(true);
        }
    }

    Ok(false)
}

/// Open the given path.
pub fn setup() -> Result<Box<dyn GitSystem>> {
    Ok(Box::new(system::GitSystem::new()))
}
