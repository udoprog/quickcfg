//! Utilities for reading and writing serde types to and from the filesystem.

use because::Context as _;
use serde::de::DeserializeOwned;
use serde::ser::Serialize;
use std::io;
use std::path::Path;
use terrarium::{Filesystem, OpenOptions};

use crate::error::{Error, Message};

pub trait Load: Sized {
    /// Load the file from the given path of `fs`.
    fn load(fs: &Filesystem, path: &Path) -> Result<Option<Self>, Error>;
}

pub trait Save {
    /// Save the state to the given file of `fs`.
    fn save(&self, fs: &Filesystem, path: &Path) -> Result<(), Error>;
}

impl<T> Load for T
where
    T: DeserializeOwned,
{
    fn load(fs: &Filesystem, path: &Path) -> Result<Option<Self>, Error> {
        let f = match fs.open(path) {
            Ok(f) => f,
            Err(e) => match e.kind() {
                io::ErrorKind::NotFound => return Ok(None),
                _ => return Err(e).with_context(|| Message::Opening(path.to_owned())),
            },
        };

        let out: T =
            serde_yaml::from_reader(f).with_context(|| Message::ParsingYaml(path.to_owned()))?;
        Ok(Some(out))
    }
}

impl<T> Save for T
where
    T: Serialize,
{
    fn save(&self, fs: &Filesystem, path: &Path) -> Result<(), Error> {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);

        let f = fs
            .open_with(path, &options)
            .with_context(|| Message::Creating(path.to_owned()))?;

        serde_yaml::to_writer(f, self).with_context(|| Message::Writing(path.to_owned()))?;
        Ok(())
    }
}
