//! Packages abstraction for Cargo.

use crate::error::{Error, Message};
use crate::{command, os, packages::Package};
use because::Context as _;
use fanfare::Scope;
use std::ffi::OsStr;

#[derive(Debug)]
pub struct Cargo {
    cargo: command::Command,
}

impl Cargo {
    /// Create a new cargo command wrapper.
    pub fn new() -> Self {
        Cargo {
            cargo: command::Command::new(os::command("cargo")),
        }
    }

    /// Test that the command is available.
    pub fn test(&self) -> Result<bool, Error> {
        let mut cargo = self.cargo.clone();
        cargo.arg("--version");
        cargo.test()
    }

    /// List all the packages which are installed.
    pub fn install_packages<I>(&self, scope: &Scope, packages: I) -> Result<(), Error>
    where
        I: IntoIterator,
        I::Item: AsRef<OsStr>,
    {
        let mut cargo = self.cargo.clone();
        cargo.arg("install");
        cargo.args(packages);
        cargo.run_checked_in(scope)?;
        Ok(())
    }

    /// List all the packages which are installed.
    pub fn list_installed(&self) -> Result<Vec<Package>, Error> {
        let mut out = Vec::new();

        let mut cargo = self.cargo.clone();
        cargo.args(&["install", "--list"]);

        for line in cargo.run_lines()? {
            if line.starts_with(char::is_whitespace) {
                continue;
            }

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
}

/// Packages abstraction for Cargo.
#[derive(Debug)]
pub struct PackageManager {
    cargo: Cargo,
}

impl PackageManager {
    /// Construct a new cargo package manager.
    pub fn new() -> Self {
        PackageManager {
            cargo: Cargo::new(),
        }
    }
}

impl super::PackageManager for PackageManager {
    fn primary(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "cargo"
    }

    /// Test that we have everything we need.
    fn test(&self) -> Result<bool, Error> {
        self.cargo.test()
    }

    fn list_packages(&self) -> Result<Vec<Package>, Error> {
        self.cargo.list_installed()
    }

    fn install_packages(&self, scope: &Scope, packages: &[String]) -> Result<(), Error> {
        self.cargo.install_packages(scope, packages)
    }
}
