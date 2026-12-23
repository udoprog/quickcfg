use crate::{
    environment as e,
    error::{Error, Message, parse_url},
    system::SystemInput,
    template::Template,
    unit::{self, Dependency},
};
use because::Context as _;
use std::fmt;

system_struct! {
    #[doc = "Downloads a file, unless it exists."]
    Download {
        #[doc="URL to download."]
        pub url: String,
        #[doc="Where to download the file to."]
        pub path: Template,
    }
}

impl Download {
    system_defaults!(translate);

    /// Download the file, creating the directories it is in.
    pub fn apply<E>(&self, input: SystemInput<E>) -> Result<Vec<unit::SystemUnit>, Error>
    where
        E: Copy + e::Environment,
    {
        let SystemInput {
            root,
            dirs,
            allocator,
            facts,
            environment,
            file_system,
            ..
        } = input;

        let url = parse_url(&self.url)?;

        let path = self
            .path
            .as_path(root, dirs, facts, environment)
            .with_context(|| Message::Resolving(self.path.to_string()))?
            .with_context(|| Message::UnsupportedPath(self.path.to_string()))?;

        let mut units = Vec::new();
        let mut create_dirs = Vec::new();

        if let Some(parent) = path.parent() {
            create_dirs.extend(file_system.create_dir_all(parent)?);
        }

        let mut download = allocator.unit(unit::Download { url, path });

        download
            .dependencies
            .extend(create_dirs.iter().map(|u| Dependency::Dir(u.id)));

        units.extend(create_dirs);
        units.push(download);

        Ok(units)
    }
}

impl fmt::Display for Download {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "download `{}`", self.url)
    }
}
