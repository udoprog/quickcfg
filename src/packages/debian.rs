//! Packages abstraction for Debian.

use crate::error::{Error, Message};
use crate::{command, os, packages::Package};
use because::Context as _;
use fanfare::Scope;
use std::ffi::OsStr;

#[derive(Debug)]
pub struct Apt {
    sudo: command::Command,
    apt: command::Command,
}

impl Apt {
    /// Create a new apt command wrapper.
    pub fn new() -> Self {
        Apt {
            sudo: command::Command::new(os::command("sudo")),
            apt: command::Command::new(os::command("apt")),
        }
    }

    /// Test that the command is available.
    pub fn test(&self) -> Result<bool, Error> {
        let mut apt = self.apt.clone();
        apt.arg("--version");
        apt.test()
    }

    /// Install the given packages.
    pub fn install_packages<I>(&self, scope: &Scope, packages: I) -> Result<(), Error>
    where
        I: IntoIterator,
        I::Item: AsRef<OsStr>,
    {
        let mut sudo = self.sudo.clone();
        sudo.args(&["-p", "[sudo] password for %u to install packages: ", "--"]);
        sudo.args(&["apt", "install", "-y"]);
        sudo.args(packages);
        sudo.run_inherited(scope)?;
        Ok(())
    }
}

#[derive(Debug)]
pub struct Dpkg {
    dpkg: command::Command,
    dpkg_query: command::Command,
}

impl Dpkg {
    /// Create a new dpkg command wrapper.
    pub fn new() -> Self {
        Dpkg {
            dpkg: command::Command::new(os::command("dpkg")),
            dpkg_query: command::Command::new(os::command("dpkg-query")),
        }
    }

    /// List all the packages which are installed.
    pub fn list_installed(&self) -> Result<Vec<Package>, Error> {
        let mut dpkg = self.dpkg.clone();
        dpkg.arg("--print-architecture");
        let native = dpkg.run_stdout()?;

        let mut dpkg_query = self.dpkg_query.clone();
        dpkg_query.args([
            "-W",
            "--showformat=${db:Status-Abbrev} ${Package} ${Architecture}\\n",
        ]);

        parse_installed(&dpkg_query.run_stdout()?, native.trim())
    }
}

/// The installed packages in lines of a status, a name and an architecture.
///
/// Each is there as `name:arch`, and as `name` unless it is for another
/// architecture than `native`, since `apt install name` picks the native one.
fn parse_installed(output: &str, native: &str) -> Result<Vec<Package>, Error> {
    let mut out = Vec::new();

    for line in output.lines() {
        let mut it = line.split_whitespace();

        let Some(status) = it.next() else {
            continue;
        };

        // What is wanted, then what it is, then any error: a package on hold
        // is `hi`.
        if status.len() != 2 || !status.ends_with('i') {
            continue;
        }

        let name = it
            .next()
            .with_context(|| Message::MissingPackageName(line.to_owned()))?;

        let arch = it
            .next()
            .with_context(|| Message::MissingArchitecture(name.to_owned()))?;

        if arch == native || arch == "all" {
            out.push(Package {
                name: name.to_owned(),
            });
        }

        out.push(Package {
            name: format!("{name}:{arch}"),
        });
    }

    Ok(out)
}

/// Packages abstraction for Debian.
#[derive(Debug)]
pub struct PackageManager {
    dpkg: Dpkg,
    apt: Apt,
}

impl PackageManager {
    /// Construct a new debian package manager.
    pub fn new() -> Self {
        PackageManager {
            dpkg: Dpkg::new(),
            apt: Apt::new(),
        }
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
        "debian"
    }

    /// Test that we have everything we need.
    fn test(&self) -> Result<bool, Error> {
        self.apt.test()
    }

    fn list_packages(&self) -> Result<Vec<Package>, Error> {
        self.dpkg.list_installed()
    }

    fn install_packages(&self, scope: &Scope, packages: &[String]) -> Result<(), Error> {
        self.apt.install_packages(scope, packages)
    }
}

#[cfg(test)]
mod tests {
    use super::parse_installed;

    #[test]
    fn installed() {
        let output = "\
ii  adduser all
ii  libssl-dev amd64
ii  libssl-dev i386
hi  linux-image-amd64 amd64
rc  removed amd64
iU  unpacked amd64
iiR broken amd64
ii  wine32 i386
";

        let names = parse_installed(output, "amd64")
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect::<Vec<_>>();

        assert_eq!(
            names,
            [
                "adduser",
                "adduser:all",
                "libssl-dev",
                "libssl-dev:amd64",
                "libssl-dev:i386",
                "linux-image-amd64",
                "linux-image-amd64:amd64",
                "wine32:i386",
            ]
        );
    }
}
