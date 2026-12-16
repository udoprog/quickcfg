use crate::{
    FileSystem, environment as e,
    error::{Error, Message},
    state::FileKind,
    system::SystemInput,
    template::Template,
    unit::SystemUnit,
};
use because::Context as _;
use std::fmt;

system_struct! {
    #[doc = "Builds one unit for every directory and file that needs to be copied."]
    Link {
        #[doc="Where to create the symlink."]
        pub path: Template,
        #[doc="Where to point the created symlink."]
        pub link: Template,
    }
}

impl Link {
    system_defaults!(translate);

    /// Copy one directory to another.
    pub fn apply<E>(&self, input: SystemInput<E>) -> Result<Vec<SystemUnit>, Error>
    where
        E: Copy + e::Environment,
    {
        let SystemInput {
            root,
            dirs,
            facts,
            environment,
            file_system,
            ..
        } = input;

        let mut units = Vec::new();

        let path = match self
            .path
            .as_path(root, dirs, facts, environment)
            .with_context(|| Message::Resolving(self.path.to_string()))?
        {
            Some(path) => path,
            None => return Ok(units),
        };

        let link = match self
            .link
            .as_path(root, dirs, facts, environment)
            .with_context(|| Message::Resolving(self.link.to_string()))?
        {
            Some(link) => link,
            None => return Ok(units),
        };

        let m = FileSystem::try_open_meta(&path)?;

        // try to relativize link.
        let relative = if link.is_absolute() {
            path.parent()
                .and_then(|p| FileSystem::path_relative_from(&link, p))
                .unwrap_or_else(|| link.clone())
        } else {
            link.clone()
        };

        match file_system.symlink(&link, &path, relative, m.as_ref())? {
            Some(unit) => units.push(unit),
            None => input.record_unchanged(&path, FileKind::Symlink, Some(&link))?,
        }

        Ok(units)
    }
}

impl fmt::Display for Link {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "link `{}` to `{}`", self.path, self.link)
    }
}
