//! Packages abstraction for rustup.

use crate::error::{Error, Message};
use crate::{command, os, packages::Package};
use because::Context as _;
use fanfare::Scope;
use std::ffi::OsStr;

#[derive(Debug)]
pub struct Rustup {
    rustup: command::Command,
    sub_command: &'static str,
    install: &'static str,
}

impl Rustup {
    /// Create a new rustup command wrapper.
    pub fn new(sub_command: &'static str, install: &'static str) -> Self {
        Rustup {
            rustup: command::Command::new(os::command("rustup")),
            sub_command,
            install,
        }
    }

    /// Test that the command is available.
    pub fn test(&self) -> Result<bool, Error> {
        let mut rustup = self.rustup.clone();
        rustup.arg("--version");
        rustup.test()
    }

    /// List all the packages which are installed.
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
        use std::env::consts;

        let mut out = Vec::new();

        let mut rustup = self.rustup.clone();
        rustup.arg(self.sub_command);
        rustup.arg("list");

        for line in rustup.run_lines()? {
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

            match it.next() {
                Some("(default)") => {}
                Some("(installed)") => {}
                _ => continue,
            }

            let name = match name.split_once(consts::ARCH) {
                Some((name, _)) => name.trim_matches('-'),
                None => continue,
            };

            out.push(Package {
                name: name.to_string(),
            });
        }

        Ok(out)
    }
}
