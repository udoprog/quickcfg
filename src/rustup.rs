//! Packages abstraction for rustup.

use crate::error::Error;
use crate::{command, os, packages::Package};
use fanfare::Scope;
use std::env::consts;
use std::ffi::OsStr;

#[derive(Debug)]
pub struct Rustup {
    rustup: command::Command,
    sub_command: &'static str,
    install: &'static str,
    list_args: &'static [&'static str],
}

impl Rustup {
    /// Create a new rustup command wrapper, passing `list_args` on to `list` so
    /// that it only prints what is installed.
    pub fn new(
        sub_command: &'static str,
        install: &'static str,
        list_args: &'static [&'static str],
    ) -> Self {
        Rustup {
            rustup: command::Command::new(os::command("rustup")),
            sub_command,
            install,
            list_args,
        }
    }

    /// Test that the command is available.
    pub fn test(&self) -> Result<bool, Error> {
        let mut rustup = self.rustup.clone();
        rustup.arg("--version");
        rustup.test()
    }

    /// Install the given packages.
    pub fn install_packages<I>(&self, scope: &Scope, packages: I) -> Result<(), Error>
    where
        I: IntoIterator,
        I::Item: AsRef<OsStr>,
    {
        let packages = packages.into_iter().collect::<Vec<_>>();

        let mut rustup = self.rustup.clone();
        rustup.arg(self.sub_command);
        rustup.arg(self.install);
        rustup.args(packages);
        rustup.run_checked_in(scope)?;
        Ok(())
    }

    /// List all the packages which are installed.
    pub fn list_installed(&self) -> Result<Vec<Package>, Error> {
        let mut rustup = self.rustup.clone();
        rustup.arg(self.sub_command);
        rustup.arg("list");
        rustup.args(self.list_args);

        // What Rust calls `x86` is `i686` in the name of a host.
        let arch = match consts::ARCH {
            "x86" => "i686",
            arch => arch,
        };

        Ok(parse_installed(&rustup.run_stdout()?, arch))
    }
}

/// The names in a list of toolchains or installed components, both as they are
/// and without the target if it is one for `arch`.
fn parse_installed(output: &str, arch: &str) -> Vec<Package> {
    let target = format!("-{arch}-");
    let mut out = Vec::new();

    for line in output.lines() {
        let mut it = line.split_whitespace();

        let Some(name) = it.next() else {
            continue;
        };

        // Anything but a note like `(active, default)` after the name makes it
        // a sentence, such as `no installed toolchains`.
        if it.next().is_some_and(|note| !note.starts_with('(')) {
            continue;
        }

        if let Some((short, _)) = name.split_once(&target) {
            out.push(Package {
                name: short.to_owned(),
            });
        }

        out.push(Package {
            name: name.to_owned(),
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::parse_installed;

    fn names(output: &str) -> Vec<String> {
        parse_installed(output, "x86_64")
            .into_iter()
            .map(|p| p.name)
            .collect()
    }

    #[test]
    fn toolchains() {
        let output = "\
stable-x86_64-unknown-linux-gnu (active, default)
nightly-x86_64-unknown-linux-gnu
1.98.1-x86_64-unknown-linux-gnu
nightly-aarch64-unknown-linux-gnu
custom
";

        assert_eq!(
            names(output),
            [
                "stable",
                "stable-x86_64-unknown-linux-gnu",
                "nightly",
                "nightly-x86_64-unknown-linux-gnu",
                "1.98.1",
                "1.98.1-x86_64-unknown-linux-gnu",
                "nightly-aarch64-unknown-linux-gnu",
                "custom",
            ]
        );
    }

    #[test]
    fn no_toolchains() {
        assert!(names("no installed toolchains\n").is_empty());
        assert!(names("").is_empty());
    }

    #[test]
    fn components() {
        let output = "\
clippy-x86_64-unknown-linux-gnu
rust-src
rust-std-wasm32-unknown-unknown
";

        assert_eq!(
            names(output),
            [
                "clippy",
                "clippy-x86_64-unknown-linux-gnu",
                "rust-src",
                "rust-std-wasm32-unknown-unknown",
            ]
        );
    }
}
