use crate::{command, os};
use anyhow::{Error, bail};
use std::io;
use std::path::{Path, PathBuf};

pub struct GitSystem {
    command: command::Command,
}

impl GitSystem {
    pub fn new() -> Self {
        Self {
            command: command::Command::new(os::command("git")),
        }
    }
}

impl super::GitSystem for GitSystem {
    fn test(&self) -> Result<bool, Error> {
        let mut command = self.command.clone();
        command.arg("--version");

        match command.run() {
            Ok(output) => Ok(output.status.success()),
            Err(e) => match e.kind() {
                io::ErrorKind::NotFound => Ok(false),
                _ => Err(e.into()),
            },
        }
    }

    fn clone(&self, url: &str, path: &Path) -> Result<Box<dyn super::Git>, Error> {
        let mut command = self.command.clone();
        command.arg("clone");
        command.arg(url);
        command.arg(path);
        command.run_checked()?;

        Ok(Box::new(External {
            path: path.to_owned(),
            command: self.command.clone(),
        }))
    }

    fn open(&self, path: &Path) -> Result<Box<dyn super::Git>, Error> {
        Ok(Box::new(External {
            path: path.to_owned(),
            command: self.command.clone(),
        }))
    }
}

/// Helper to interact with a git repository through an external command.
#[derive(Debug)]
struct External {
    pub path: PathBuf,
    command: command::Command,
}

impl External {
    fn rev_parse(&self, git_ref: &str) -> Result<String, Error> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["rev-parse", git_ref]);
        Ok(command.run_stdout()?.trim().to_string())
    }

    /// Test if the repository has a remote named `origin`.
    fn has_origin(&self) -> Result<bool, Error> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.arg("remote");
        Ok(command
            .run_stdout()?
            .lines()
            .any(|line| line.trim() == "origin"))
    }

    /// The branch HEAD points to, or `HEAD` if it is detached.
    fn head_branch(&self) -> Result<String, Error> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["symbolic-ref", "-q", "HEAD"]);
        let output = command.run()?;

        if output.status.success() {
            return Ok(output.stdout.trim().to_string());
        }

        Ok(String::from("HEAD"))
    }

    /// The value of the given configuration variable, if it is set.
    fn config(&self, name: &str) -> Result<Option<String>, Error> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(["config", "--get", name]);
        let output = command.run()?;

        Ok(output
            .status
            .success()
            .then(|| output.stdout.trim_end().to_owned()))
    }

    /// Find the merge base between two commits.
    fn merge_base(&self, a: &str, b: &str) -> Result<String, Error> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["merge-base", a, b]);
        Ok(command.run_stdout()?.trim().to_string())
    }
}

impl super::Git for External {
    fn path(&self) -> &Path {
        &self.path
    }

    fn needs_update(&self) -> Result<bool, Error> {
        if !self.has_origin()? {
            log::warn!(
                "{}: no `origin` remote, not checking for updates",
                self.path.display()
            );
            return Ok(false);
        }

        let head_branch = self.head_branch()?;
        let head = self.rev_parse("HEAD")?;

        let mut command = self.command.clone();
        command.working_directory(self.path());
        command.args(&["fetch", "origin", head_branch.as_str()]);
        command.run_checked()?;

        let remote_head = self.rev_parse("FETCH_HEAD")?;

        if remote_head != head {
            // check if remote is a base
            return Ok(self.merge_base(&remote_head, &head)? != remote_head);
        }

        Ok(false)
    }

    fn is_fresh(&self) -> Result<bool, Error> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["diff-index", "--quiet", "HEAD"]);
        Ok(command.status()?.success())
    }

    fn force_update(&self) -> Result<(), Error> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["reset", "--hard", "FETCH_HEAD"]);
        Ok(command.run_checked()?)
    }

    fn update(&self) -> Result<bool, Error> {
        let head = self.rev_parse("HEAD")?;
        let fetch_head = self.rev_parse("FETCH_HEAD")?;

        if head == fetch_head {
            return Ok(false);
        }

        let base = self.merge_base(&head, &fetch_head)?;

        if base == fetch_head {
            return Ok(false);
        }

        if base != head {
            log::warn!(
                "{}: local branch has diverged from `origin`, not updating (use --force to reset to the remote)",
                self.path.display()
            );
            return Ok(false);
        }

        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["merge", "--ff-only", "FETCH_HEAD"]);
        command.run_checked()?;
        Ok(true)
    }

    fn changes(&self) -> Result<Vec<String>, Error> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args([
            "status",
            "--porcelain",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ]);

        // Each entry is two status letters and a space followed by the path.
        Ok(command
            .run_stdout()?
            .split_terminator('\0')
            .filter_map(|entry| entry.get(3..))
            .map(str::to_owned)
            .collect())
    }

    fn fetch_upstream(&self) -> Result<super::Upstream, Error> {
        let head = self.head_branch()?;

        let Some(branch) = head.strip_prefix("refs/heads/") else {
            bail!("HEAD is detached, check out the branch to synchronize");
        };

        let remote = self.config(&format!("branch.{branch}.remote"))?;
        let merge = self.config(&format!("branch.{branch}.merge"))?;

        let (Some(remote), Some(merge)) = (remote, merge) else {
            bail!("`{branch}` has no upstream branch, set one with `git branch --set-upstream-to`");
        };

        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(["fetch", remote.as_str(), merge.as_str()]);
        command.run_checked()?;

        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(["rev-parse", "--symbolic-full-name"]);
        command.arg(format!("{branch}@{{upstream}}"));
        let output = command.run()?;
        let tracking = output.stdout.trim_end();

        if output.status.success() && !tracking.is_empty() {
            return Ok(super::Upstream {
                onto: tracking.to_owned(),
                tracking: true,
            });
        }

        Ok(super::Upstream {
            onto: self.rev_parse("FETCH_HEAD")?,
            tracking: false,
        })
    }

    fn divergence(&self) -> Result<super::Divergence, Error> {
        let head = self.rev_parse("HEAD")?;
        let fetched = self.rev_parse("FETCH_HEAD")?;

        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(["merge-base", head.as_str(), fetched.as_str()]);
        // Prints nothing when the histories are unrelated.
        let base = command.run()?.stdout;
        let base = base.trim_end();

        Ok(super::Divergence {
            ahead: base != head,
            behind: base != fetched,
            head,
        })
    }
}
