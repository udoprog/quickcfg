//! Git integration using libgit2

use anyhow::{Context as _, Result, anyhow, bail};
use git2::{ErrorCode, ObjectType, Oid, Repository, ResetType, build::CheckoutBuilder};
use std::fmt;
use std::path::{Path, PathBuf};

pub struct GitSystem(());

impl GitSystem {
    pub fn new() -> Self {
        GitSystem(())
    }
}

impl super::GitSystem for GitSystem {
    fn clone(&self, url: &str, path: &Path) -> Result<Box<dyn super::Git>> {
        Ok(Box::new(Git2 {
            path: path.to_owned(),
            repo: Repository::clone(url, path)?,
        }))
    }

    fn open(&self, path: &Path) -> Result<Box<dyn super::Git>> {
        Ok(Box::new(Git2 {
            path: path.to_owned(),
            repo: Repository::open(path)?,
        }))
    }
}

/// Helper to interact with a git repository.
pub struct Git2 {
    pub path: PathBuf,
    pub repo: Repository,
}

impl fmt::Debug for Git2 {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.debug_struct("Git2").field("path", &self.path).finish()
    }
}

impl Git2 {
    fn rev_parse(&self, git_ref: &str) -> Result<Oid> {
        let spec = self.repo.revparse(git_ref)?;

        if !spec.mode().contains(git2::RevparseMode::SINGLE) {
            bail!("bad rev spec");
        }

        let from = spec.from().ok_or_else(|| anyhow!("missing `from`"))?;
        Ok(from.id())
    }

    /// Find the merge base between two commits.
    fn merge_base(&self, a: Oid, b: Oid) -> Result<Oid> {
        Ok(self.repo.merge_base(a, b)?)
    }

    /// Get the current head branch.
    fn head_branch(&self) -> Result<String> {
        Ok(self
            .repo
            .head()?
            .name()
            .context("could not find HEAD")?
            .to_owned())
    }
}

impl super::Git for Git2 {
    fn path(&self) -> &Path {
        &self.path
    }

    fn needs_update(&self) -> Result<bool> {
        let head_branch = self.head_branch()?;

        let mut remote = match self.repo.find_remote("origin") {
            Ok(remote) => remote,
            Err(e) if e.code() == ErrorCode::NotFound => {
                log::warn!(
                    "{}: no `origin` remote, not checking for updates",
                    self.path.display()
                );
                return Ok(false);
            }
            Err(e) => return Err(e.into()),
        };

        remote.fetch(&[head_branch.as_str()], None, None)?;

        let head = self.rev_parse("HEAD")?;
        let fetch_head = self.rev_parse("FETCH_HEAD")?;

        if fetch_head != head {
            // check if remote is a base
            return Ok(self.merge_base(fetch_head, head)? != fetch_head);
        }

        Ok(false)
    }

    fn is_fresh(&self) -> Result<bool> {
        let diff = self.repo.diff_index_to_workdir(None, None)?;
        Ok(diff.deltas().next().is_none())
    }

    fn force_update(&self) -> Result<()> {
        let fetch_head = self.rev_parse("FETCH_HEAD")?;
        let fetch_head = self
            .repo
            .find_object(fetch_head, Some(ObjectType::Commit))?;
        self.repo.reset(&fetch_head, ResetType::Hard, None)?;
        Ok(())
    }

    fn update(&self) -> Result<bool> {
        let fetch_head = self
            .repo
            .find_annotated_commit(self.rev_parse("FETCH_HEAD")?)?;
        let (analysis, _) = self.repo.merge_analysis(&[&fetch_head])?;

        if analysis.is_up_to_date() {
            return Ok(false);
        }

        if !analysis.is_fast_forward() {
            log::warn!(
                "{}: local branch has diverged from `origin`, not updating (use --force to reset to the remote)",
                self.path.display()
            );
            return Ok(false);
        }

        let target = self
            .repo
            .find_object(fetch_head.id(), Some(ObjectType::Commit))?;
        // Safe checkout: refuses to overwrite local modifications.
        self.repo
            .checkout_tree(&target, Some(CheckoutBuilder::new().safe()))?;

        let mut head = self.repo.head()?;

        if head.is_branch() {
            head.set_target(fetch_head.id(), "quickcfg: fast-forward")?;
        } else {
            self.repo.set_head_detached(fetch_head.id())?;
        }

        Ok(true)
    }
}
