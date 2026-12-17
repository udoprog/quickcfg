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
use terrarium::Kind;

system_struct! {
    #[doc = "Recursively creates directories and copies files."]
    LinkDir {
        #[doc="Where to link files from."]
        pub from: Template,
        #[doc="Where to link files to."]
        pub to: Template,
    }
}

impl LinkDir {
    system_defaults!(translate);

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

        let from = match self
            .from
            .as_path(root, dirs, facts, environment)
            .with_context(|| Message::Resolving(self.from.to_string()))?
        {
            Some(from) => from,
            None => return Ok(units),
        };

        // resolve destination, if unspecified defaults to relative current directory.
        let to = match self
            .to
            .as_path(root, dirs, facts, environment)
            .with_context(|| Message::Resolving(self.to.to_string()))?
        {
            Some(to) => to,
            None => return Ok(units),
        };

        for e in ignore::WalkBuilder::new(&from).hidden(false).build() {
            let e = e.with_context(|| Message::Walking(from.clone()))?;
            let from_path = e.path();
            let to_path =
                to.join(
                    from_path
                        .strip_prefix(&from)
                        .with_context(|| Message::Relativizing {
                            path: from_path.to_owned(),
                            base: from.clone(),
                        })?,
                );

            let from = file_system
                .fs()
                .symlink_metadata(from_path)
                .with_context(|| Message::ReadingMetadata(from_path.to_owned()))?;
            let to = file_system.try_open_meta(&to_path)?;

            let source_type = from.kind();

            if source_type == Kind::Dir {
                if FileSystem::should_create_dir(&to_path, to.as_ref())? {
                    units.extend(file_system.create_dir_all(&to_path)?);
                } else {
                    input.record_unchanged(&to_path, FileKind::Directory, None)?;
                }

                continue;
            }

            let link = to_path
                .parent()
                .and_then(|p| FileSystem::path_relative_from(from_path, p))
                .unwrap_or_else(|| from_path.to_owned());

            match file_system.symlink(from_path, &to_path, link, to.as_ref())? {
                Some(unit) => units.push(unit),
                None => input.record_unchanged(&to_path, FileKind::Symlink, Some(from_path))?,
            }
        }

        Ok(units)
    }
}

impl fmt::Display for LinkDir {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "link directory `{}` to `{}`", self.from, self.to)
    }
}
