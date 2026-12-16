//! Packages abstraction for pip/pip3.

use crate::error::{Error, Message};
use crate::{command, os, packages::Package};
use because::Context as _;
use fanfare::Scope;
use std::ffi::OsStr;

#[derive(Debug)]
pub struct Pip {
    command: command::Command,
}

impl Pip {
    /// Create a new pip command wrapper.
    pub fn new(name: &'static str) -> Self {
        Pip {
            command: command::Command::new(os::command(name)),
        }
    }

    /// Test that the command is available.
    pub fn test(&self) -> Result<bool, Error> {
        let mut command = self.command.clone();
        command.arg("--version");
        command.test()
    }

    /// List all the packages which are installed.
    pub fn list_installed(&self) -> Result<Vec<Package>, Error> {
        let mut out = Vec::new();

        let mut command = self.command.clone();
        command.args(&["list", "--format=columns"]);

        for line in command.run_lines()? {
            let line = line.trim();

            if line.is_empty() {
                continue;
            }

            let mut it = line.split(' ');
            let name = it
                .next()
                .with_context(|| Message::MissingPackageName(line.to_owned()))?;

            out.push(Package {
                name: name.to_string(),
            });
        }

        Ok(out)
    }

    /// List all the packages which are installed.
    pub fn install_packages<I>(&self, scope: &Scope, packages: I) -> Result<(), Error>
    where
        I: IntoIterator,
        I::Item: AsRef<OsStr>,
    {
        let mut command = self.command.clone();
        command.arg("install");
        command.arg("--user");
        command.args(packages);
        command.run_checked_in(scope)?;
        Ok(())
    }
}

/// Packages abstraction for pip.
#[derive(Debug)]
pub struct PackageManager {
    name: &'static str,
    pip: Pip,
}

impl PackageManager {
    /// Construct a new pip package manager.
    pub fn new(name: &'static str) -> Self {
        PackageManager {
            name,
            pip: Pip::new(name),
        }
    }
}

impl super::PackageManager for PackageManager {
    fn primary(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        self.name
    }

    /// Test if command is available.
    fn test(&self) -> Result<bool, Error> {
        self.pip.test()
    }

    fn list_packages(&self) -> Result<Vec<Package>, Error> {
        self.pip.list_installed()
    }

    fn install_packages(&self, scope: &Scope, packages: &[String]) -> Result<(), Error> {
        self.pip.install_packages(scope, packages)
    }
}
