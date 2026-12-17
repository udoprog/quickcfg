use crate::error::{Message, Result};
use crate::{command, os};
use because::Context as _;
use fanfare::Scope;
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
    fn test(&self) -> Result<bool> {
        let mut command = self.command.clone();
        command.arg("--version");
        command.test()
    }

    fn clone(&self, url: &str, path: &Path) -> Result<Box<dyn super::Git>> {
        let mut command = self.command.clone();
        command.arg("clone");
        command.arg(url);
        command.arg(path);
        command.run_checked().with_context(|| Message::Cloning {
            remote: url.to_owned(),
            path: path.to_owned(),
        })?;

        Ok(Box::new(External {
            path: path.to_owned(),
            command: self.command.clone(),
        }))
    }

    fn open(&self, path: &Path) -> Result<Box<dyn super::Git>> {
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
    fn rev_parse(&self, git_ref: &str) -> Result<String> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["rev-parse", git_ref]);
        Ok(command.run_stdout()?.trim().to_string())
    }

    /// Test if the repository has a remote named `origin`.
    fn has_origin(&self) -> Result<bool> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.arg("remote");
        Ok(command
            .run_stdout()?
            .lines()
            .any(|line| line.trim() == "origin"))
    }

    /// The branch HEAD points to, or `HEAD` if it is detached.
    fn head_branch(&self) -> Result<String> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["symbolic-ref", "-q", "HEAD"]);
        let output = command.run_output()?;

        if output.status.success() {
            return Ok(output.stdout.trim().to_string());
        }

        Ok(String::from("HEAD"))
    }

    /// The value of the given configuration variable, if it is set.
    fn config(&self, name: &str) -> Result<Option<String>> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(["config", "--get", name]);
        let output = command.run_output()?;

        Ok(output
            .status
            .success()
            .then(|| output.stdout.trim_end().to_owned()))
    }

    /// Find the merge base between two commits.
    fn merge_base(&self, a: &str, b: &str) -> Result<String> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["merge-base", a, b]);
        Ok(command.run_stdout()?.trim().to_string())
    }

    fn try_needs_update(&self, scope: &Scope) -> Result<bool> {
        if !self.has_origin()? {
            scope.warning(format_args!(
                "{}: no `origin` remote, not checking for updates",
                self.path.display()
            ));
            return Ok(false);
        }

        let head_branch = self.head_branch()?;
        let head = self.rev_parse("HEAD")?;

        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["fetch", "origin", head_branch.as_str()]);
        command.run_checked()?;

        let remote_head = self.rev_parse("FETCH_HEAD")?;

        if remote_head != head {
            // check if remote is a base
            return Ok(self.merge_base(&remote_head, &head)? != remote_head);
        }

        Ok(false)
    }

    fn try_is_fresh(&self) -> Result<bool> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["diff-index", "--quiet", "HEAD"]);
        Ok(command.run_output()?.status.success())
    }

    fn try_force_update(&self) -> Result<()> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["reset", "--hard", "FETCH_HEAD"]);
        command.run_checked()
    }

    fn try_update(&self, scope: &Scope) -> Result<bool> {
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
            scope
                .warning(format_args!(
                    "{}: local branch has diverged from `origin`, not updating",
                    self.path.display()
                ))
                .hint("use --force to reset it to the remote");
            return Ok(false);
        }

        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(&["merge", "--ff-only", "FETCH_HEAD"]);
        command.run_checked()?;
        Ok(true)
    }

    fn try_changes(&self) -> Result<Vec<String>> {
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

    fn try_commit(&self, path: &str, message: &str) -> Result<()> {
        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(["add", "--", path]);
        command.run_checked()?;

        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args([
            "commit",
            "--quiet",
            "--only",
            "--message",
            message,
            "--",
            path,
        ]);
        command.run_checked()
    }

    fn try_fetch_upstream(&self) -> Result<super::Upstream> {
        let head = self.head_branch()?;

        let Some(branch) = head.strip_prefix("refs/heads/") else {
            return Err(Message::DetachedHead.into());
        };

        let remote = self.config(&format!("branch.{branch}.remote"))?;
        let merge = self.config(&format!("branch.{branch}.merge"))?;

        let (Some(remote), Some(merge)) = (remote, merge) else {
            return Err(Message::MissingUpstream(branch.to_owned()).into());
        };

        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(["fetch", remote.as_str(), merge.as_str()]);
        command.run_checked()?;

        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(["rev-parse", "--symbolic-full-name"]);
        command.arg(format!("{branch}@{{upstream}}"));
        let output = command.run_output()?;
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

    fn try_divergence(&self) -> Result<super::Divergence> {
        let head = self.rev_parse("HEAD")?;
        let fetched = self.rev_parse("FETCH_HEAD")?;

        let mut command = self.command.clone();
        command.working_directory(&self.path);
        command.args(["merge-base", head.as_str(), fetched.as_str()]);
        // Prints nothing when the histories are unrelated.
        let base = command.run_output()?.stdout;
        let base = base.trim_end();

        Ok(super::Divergence {
            ahead: base != head,
            behind: base != fetched,
            head,
        })
    }
}

impl super::Git for External {
    fn path(&self) -> &Path {
        &self.path
    }

    fn needs_update(&self, scope: &Scope) -> Result<bool> {
        self.try_needs_update(scope)
            .with_context(|| Message::CheckingRepository(self.path.clone()))
    }

    fn is_fresh(&self) -> Result<bool> {
        self.try_is_fresh()
            .with_context(|| Message::ReadingStatus(self.path.clone()))
    }

    fn force_update(&self) -> Result<()> {
        self.try_force_update()
            .with_context(|| Message::UpdatingRepository(self.path.clone()))
    }

    fn update(&self, scope: &Scope) -> Result<bool> {
        self.try_update(scope)
            .with_context(|| Message::UpdatingRepository(self.path.clone()))
    }

    fn changes(&self) -> Result<Vec<String>> {
        self.try_changes()
            .with_context(|| Message::CheckingChanges(self.path.clone()))
    }

    fn commit(&self, path: &str, message: &str) -> Result<()> {
        self.try_commit(path, message)
            .with_context(|| Message::Committing {
                path: path.to_owned(),
                repo: self.path.clone(),
            })
    }

    fn fetch_upstream(&self) -> Result<super::Upstream> {
        self.try_fetch_upstream()
            .with_context(|| Message::FetchingUpstream(self.path.clone()))
    }

    fn divergence(&self) -> Result<super::Divergence> {
        self.try_divergence()
            .with_context(|| Message::ComparingUpstream(self.path.clone()))
    }
}
