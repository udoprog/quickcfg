//! Package abstraction.
//!
//! Can check which packages are installed.

mod cargo;
mod debian;
mod fedora;
mod python;
mod ruby;
mod rustup_components;
mod rustup_toolchains;
mod winget;

use crate::error::{Error, Message};
use crate::facts::{self, Facts};
use fanfare::Scope;
use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::sync::Arc;

/// Information about an installed package.
#[derive(Debug)]
pub struct Package {
    pub name: String,
}

/// A provider of package managers.
#[derive(Default)]
pub struct Provider {
    default: Option<Arc<dyn PackageManager>>,
}

impl Provider {
    /// Access the default package manager if it is available.
    pub fn default(&self) -> Option<Arc<dyn PackageManager>> {
        self.default.clone()
    }

    /// Look up a package manager by name.
    pub fn get(&self, name: &str) -> Result<Option<Arc<dyn PackageManager>>, Error> {
        if let Some(default) = self.default.as_ref()
            && default.name() == name
        {
            return Ok(Some(Arc::clone(default)));
        }

        match name {
            "debian" => test(debian::PackageManager::new()),
            "fedora" => test(fedora::PackageManager::new()),
            "pip" => test(python::PackageManager::new("pip")),
            "pip3" => test(python::PackageManager::new("pip3")),
            "gem" => test(ruby::PackageManager::new()),
            "cargo" => test(cargo::PackageManager::new()),
            "winget" => test(winget::PackageManager::new()),
            "rust toolchains" => test(rustup_toolchains::PackageManager::new()),
            "rust components" => test(rustup_components::PackageManager::new()),
            _ => Err(Message::UnknownPackageManager(name.to_owned()).into()),
        }
    }
}

/// Detect which package provider to use.
pub fn detect(scope: &Scope, facts: &Facts) -> Result<Provider, Error> {
    let default = if let Some(default) = by_distro(scope, facts)? {
        Some(default)
    } else {
        by_os(scope, facts)?
    };

    Ok(Provider { default })
}

/// Detect package manager by distro.
fn by_distro(scope: &Scope, facts: &Facts) -> Result<Option<Arc<dyn PackageManager>>, Error> {
    let distro = match facts.get(facts::DISTRO) {
        // NB: unsupported distro, good luck!
        None => return Ok(None),
        Some(distro) => distro,
    };

    match distro {
        "debian" => test(debian::PackageManager::new()),
        "fedora" => test(fedora::PackageManager::new()),
        distro => {
            scope.warning(format_args!("no package integration for distro: {distro}"));
            Ok(None)
        }
    }
}

/// Detect package manager by OS.
fn by_os(scope: &Scope, facts: &Facts) -> Result<Option<Arc<dyn PackageManager>>, Error> {
    let os = match facts.get(facts::OS) {
        // NB: unsupported os, good luck!
        None => return Ok(None),
        Some(os) => os,
    };

    match os {
        "windows" => test(winget::PackageManager::new()),
        os => {
            scope.warning(format_args!("no package integration for os: {os}"));
            Ok(None)
        }
    }
}

/// Return the package manager if it is available.
fn test(manager: impl PackageManager + 'static) -> Result<Option<Arc<dyn PackageManager>>, Error> {
    if manager.test()? {
        Ok(Some(Arc::new(manager)))
    } else {
        Ok(None)
    }
}

/// The packages in `wanted` which are not in `installed`, in order.
pub(crate) fn missing(
    manager: &dyn PackageManager,
    wanted: &BTreeSet<String>,
    installed: &[Package],
) -> Vec<String> {
    let installed = installed
        .iter()
        .map(|p| manager.normalize(&p.name))
        .collect::<HashSet<_>>();

    wanted
        .iter()
        .filter(|name| !installed.contains(&manager.normalize(name)))
        .cloned()
        .collect()
}

/// The trait that describes a package manager.
pub trait PackageManager: fmt::Debug + Sync + Send {
    /// Is this a primary package manager?
    fn primary(&self) -> bool {
        false
    }

    /// Might this package manager require interaction?
    fn needs_interaction(&self) -> bool {
        false
    }

    /// Hierarchy key to use for package manager.
    fn key(&self) -> Option<&str> {
        None
    }

    /// Get the name of the current package manager.
    fn name(&self) -> &str;

    /// The form of a package's name which is equal for every spelling the
    /// package manager takes as the same.
    fn normalize(&self, package: &str) -> String {
        package.to_owned()
    }

    /// Test if package manager is usable.
    fn test(&self) -> Result<bool, Error>;

    /// List all packages on this system.
    fn list_packages(&self) -> Result<Vec<Package>, Error>;

    /// Install the given packages.
    fn install_packages(&self, scope: &Scope, packages: &[String]) -> Result<(), Error>;
}

#[cfg(test)]
mod tests {
    use super::Provider;

    #[test]
    fn unknown_package_manager() {
        let Err(error) = <Provider as Default>::default().get("nope") else {
            panic!("expected an error");
        };

        assert_eq!(error.to_string(), "no package manager named `nope`");
    }
}
