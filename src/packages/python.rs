//! Packages abstraction for pip/pip3.

use crate::error::Error;
use crate::{command, os, packages::Package};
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
        let mut command = self.command.clone();
        command.args(["list", "--format=freeze"]);
        Ok(parse_installed(&command.run_stdout()?))
    }

    /// Install the given packages.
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

/// The names in lines of `name==version`.
fn parse_installed(output: &str) -> Vec<Package> {
    output
        .lines()
        .filter_map(|line| line.split_once("=="))
        .map(|(name, _)| Package {
            name: name.trim().to_owned(),
        })
        .collect()
}

/// The name as pip compares it: in lower case, with every run of `-`, `_` and
/// `.` as one `-`.
fn normalize(name: &str) -> String {
    let mut out = String::with_capacity(name.len());

    for c in name.chars() {
        if !matches!(c, '-' | '_' | '.') {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }

    out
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

    fn normalize(&self, package: &str) -> String {
        normalize(package)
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

#[cfg(test)]
mod tests {
    use super::{PackageManager, normalize, parse_installed};
    use crate::packages::missing;

    const OUTPUT: &str = "\
argon2-cffi==25.1.0
Authlib==1.9.5
PyYAML==6.0.3
typing_extensions==4.16.0
";

    #[test]
    fn installed() {
        let names = parse_installed(OUTPUT)
            .into_iter()
            .map(|p| p.name)
            .collect::<Vec<_>>();

        assert_eq!(
            names,
            ["argon2-cffi", "Authlib", "PyYAML", "typing_extensions"]
        );
    }

    #[test]
    fn normalized() {
        assert_eq!(normalize("PyYAML"), "pyyaml");
        assert_eq!(normalize("Py_YAML"), "py-yaml");
        assert_eq!(normalize("a-_.b"), "a-b");
    }

    #[test]
    fn spelling_does_not_matter() {
        let wanted = ["pyyaml", "Typing.Extensions", "Neovim"].map(str::to_owned);
        let manager = PackageManager::new("pip3");

        assert_eq!(
            missing(&manager, &wanted.into(), &parse_installed(OUTPUT)),
            ["Neovim"]
        );
    }
}
