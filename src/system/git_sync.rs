use crate::{
    config, environment as e,
    error::{Error, Message},
    system::SystemInput,
    template::Template,
    unit::{GitClone, GitUpdate, SystemUnit},
};
use because::Context as _;
use std::fmt;
use std::path::Path;
use std::time::Duration;
use terrarium::Kind;

const DEFAULT_REFRESH: u64 = 3600 * 24;

system_struct! {
    #[doc = "Checkout a git repository to the given path."]
    GitSync {
        #[doc="Path to check out the repo."]
        pub path: Template,
        #[doc="Remote to keep in sync with."]
        pub remote: String,
        #[serde(
            default = "default_refresh",
            deserialize_with = "config::human_duration"
        )]
        pub refresh: Duration,
    }
}

/// Get default refresh.
fn default_refresh() -> Duration {
    Duration::from_secs(DEFAULT_REFRESH)
}

impl GitSync {
    system_defaults!(translate);

    /// Copy one directory to another.
    pub fn apply<E>(&self, input: SystemInput<E>) -> Result<Vec<SystemUnit>, Error>
    where
        E: Copy + e::Environment,
    {
        let SystemInput {
            root,
            dirs,
            allocator,
            file_system,
            state,
            facts,
            environment,
            now,
            opts,
            ..
        } = input;

        let id = self.id.as_ref().context(Message::MissingId)?;

        let id = format!("git-sync/{id}");

        let mut units = Vec::new();

        let path = match self
            .path
            .as_path(root, dirs, facts, environment)
            .with_context(|| Message::Resolving(self.path.to_string()))?
        {
            Some(path) => path,
            None => return Ok(units),
        };

        if !opts.reset_repos
            && let Some(last_update) = state.last_update(&id)
            && !last_update.is_older_than(now, self.refresh)
        {
            return Ok(units);
        }

        let is_dir = |path: &Path| {
            let meta = file_system.fs().metadata(path);
            meta.is_ok_and(|meta| meta.kind() == Kind::Dir)
        };

        if is_dir(&path) {
            let git_update = allocator.unit(GitUpdate {
                id,
                path,
                reset: opts.reset_repos,
            });

            units.push(git_update);
            return Ok(units);
        }

        // Initial clone.
        let parent_dir = match path.parent() {
            Some(parent) if !is_dir(parent) => {
                units.extend(file_system.create_dir_all(parent)?);
                Some(file_system.dir_dependency(parent)?)
            }
            _ => None,
        };

        let dir_dependencies = file_system.dir_dependency(&path)?;

        let mut git_clone = allocator.unit(GitClone {
            id,
            path,
            remote: self.remote.to_string(),
        });

        git_clone.dependencies.extend(parent_dir);
        git_clone.provides.push(dir_dependencies);

        units.push(git_clone);
        Ok(units)
    }
}

impl fmt::Display for GitSync {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "syncing remote `{}` to `{}`", self.remote, self.path)
    }
}
