//! Packages abstraction for Fedora.

use crate::error::{Error, Message};
use crate::{command, os, packages::Package};
use because::Context as _;
use fanfare::Scope;
use std::ffi::OsStr;

#[derive(Debug)]
pub struct Dnf {
    sudo: command::Command,
    dnf: command::Command,
}

impl Dnf {
    /// Create a new dnf command wrapper.
    pub fn new() -> Self {
        Dnf {
            sudo: command::Command::new(os::command("sudo")),
            dnf: command::Command::new(os::command("dnf")),
        }
    }

    /// Test that the command is available.
    pub fn test(&self) -> Result<bool, Error> {
        let mut dnf = self.dnf.clone();
        dnf.arg("--version");
        dnf.test()
    }

    /// Install the given packages.
    pub fn install_packages<I>(&self, scope: &Scope, packages: I) -> Result<(), Error>
    where
        I: IntoIterator,
        I::Item: AsRef<OsStr>,
    {
        let mut sudo = self.sudo.clone();
        sudo.args(&["-p", "[sudo] password for %u to install packages: ", "--"]);
        sudo.args(&["dnf", "install", "-y"]);
        sudo.args(packages);
        sudo.run_inherited(scope)?;
        Ok(())
    }

    /// List all the packages which are installed.
    pub fn list_installed(&self) -> Result<Vec<Package>, Error> {
        let mut dnf = self.dnf.clone();
        dnf.args(["repoquery", "--installed", "--qf", "%{name} %{arch}\\n"]);
        parse_installed(&dnf.run_stdout()?)
    }
}

/// The packages in lines of a name and an architecture, both as `name` and as
/// `name.arch`, since either can be installed.
fn parse_installed(output: &str) -> Result<Vec<Package>, Error> {
    let mut out = Vec::new();

    for line in output.lines() {
        let mut it = line.split_whitespace();

        let Some(name) = it.next() else {
            continue;
        };

        let arch = it
            .next()
            .with_context(|| Message::MissingArchitecture(name.to_owned()))?;

        out.push(Package {
            name: name.to_owned(),
        });

        out.push(Package {
            name: format!("{name}.{arch}"),
        });
    }

    Ok(out)
}

/// Packages abstraction for Fedora.
#[derive(Debug)]
pub struct PackageManager {
    dnf: Dnf,
}

impl PackageManager {
    /// Construct a new dnf package manager.
    pub fn new() -> Self {
        PackageManager { dnf: Dnf::new() }
    }
}

impl super::PackageManager for PackageManager {
    fn primary(&self) -> bool {
        true
    }

    fn needs_interaction(&self) -> bool {
        // needs interaction because we use `sudo`.
        true
    }

    fn name(&self) -> &str {
        "fedora"
    }

    /// Test that we have everything we need.
    fn test(&self) -> Result<bool, Error> {
        self.dnf.test()
    }

    fn list_packages(&self) -> Result<Vec<Package>, Error> {
        self.dnf.list_installed()
    }

    fn install_packages(&self, scope: &Scope, packages: &[String]) -> Result<(), Error> {
        self.dnf.install_packages(scope, packages)
    }
}

#[cfg(test)]
mod tests {
    use super::parse_installed;

    #[test]
    fn installed() {
        // dnf 4 ends each line itself as well, which leaves empty ones.
        let output = "\
7zip x86_64
dotnet-sdk-10.0 x86_64

glibc i686
glibmm2.4 x86_64
";

        let names = parse_installed(output)
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect::<Vec<_>>();

        assert_eq!(
            names,
            [
                "7zip",
                "7zip.x86_64",
                "dotnet-sdk-10.0",
                "dotnet-sdk-10.0.x86_64",
                "glibc",
                "glibc.i686",
                "glibmm2.4",
                "glibmm2.4.x86_64",
            ]
        );
    }

    #[test]
    fn missing_architecture() {
        let error = parse_installed("7zip\n").unwrap_err();
        assert_eq!(error.to_string(), "no architecture for package `7zip`");
    }
}
