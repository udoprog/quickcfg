//! Packages abstraction for WinGet.

use crate::error::{Error, Message};
use crate::{command, os, packages::Package};
use because::Context as _;
use fanfare::Scope;
use serde::Deserialize;
use std::fs;

#[derive(Debug)]
pub struct WinGet {
    winget: command::Command,
}

impl WinGet {
    /// Create a new winget command wrapper.
    pub fn new() -> Self {
        Self {
            winget: command::Command::new(os::command("winget")),
        }
    }

    /// Test that the command is available.
    #[cfg(windows)]
    pub fn test(&self) -> Result<bool, Error> {
        let mut winget = self.winget.clone();
        winget.arg("--version");
        winget.test()
    }

    /// NB: Only supported on Windows.
    #[cfg(not(windows))]
    pub fn test(&self) -> Result<bool, Error> {
        Ok(false)
    }

    /// Install the given packages.
    pub fn install_packages<I>(&self, scope: &Scope, packages: I) -> Result<(), Error>
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        for package in packages {
            let mut winget = self.winget.clone();
            winget.arg("install");
            winget.arg("-e");
            winget.arg(package.as_ref());
            winget.run_checked_in(scope)?;
        }

        Ok(())
    }

    /// List the packages which are installed and in one of winget's sources,
    /// whatever installed them.
    ///
    /// They are exported to a file, since `winget list` prints a translated
    /// table which cuts long identifiers.
    #[allow(clippy::disallowed_methods, reason = "the file is shared with winget")]
    pub fn list_installed(&self) -> Result<Vec<Package>, Error> {
        let dir = tempfile::tempdir().context(Message::ReadingExport)?;
        let path = dir.path().join("packages.json");

        let mut winget = self.winget.clone();
        winget.args(["export", "--output"]);
        winget.arg(&path);
        winget.run_checked()?;

        let export = fs::read(&path).context(Message::ReadingExport)?;
        parse_export(&export)
    }
}

/// The parts used of <https://aka.ms/winget-packages.schema.2.0.json>.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Export {
    sources: Vec<ExportSource>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ExportSource {
    packages: Vec<ExportPackage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ExportPackage {
    package_identifier: String,
}

/// The identifiers of the packages in what `winget export` wrote.
fn parse_export(export: &[u8]) -> Result<Vec<Package>, Error> {
    let export = export.strip_prefix(b"\xef\xbb\xbf").unwrap_or(export);
    let export = serde_json::from_slice::<Export>(export).context(Message::ReadingExport)?;

    Ok(export
        .sources
        .into_iter()
        .flat_map(|source| source.packages)
        .map(|package| Package {
            name: package.package_identifier,
        })
        .collect())
}

/// Packages abstraction for WinGet.
#[derive(Debug)]
pub struct PackageManager {
    winget: WinGet,
}

impl PackageManager {
    /// Construct a new winget package manager.
    pub fn new() -> Self {
        Self {
            winget: WinGet::new(),
        }
    }
}

impl super::PackageManager for PackageManager {
    fn primary(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "winget"
    }

    /// Test that we have everything we need.
    fn test(&self) -> Result<bool, Error> {
        self.winget.test()
    }

    fn list_packages(&self) -> Result<Vec<Package>, Error> {
        self.winget.list_installed()
    }

    fn install_packages(&self, scope: &Scope, packages: &[String]) -> Result<(), Error> {
        self.winget.install_packages(scope, packages)
    }
}

#[cfg(test)]
mod tests {
    use super::parse_export;

    // Written after the published schema.
    const EXPORT: &str = r#"{
    "$schema": "https://aka.ms/winget-packages.schema.2.0.json",
    "CreationDate": "2026-12-01T12:00:00.000-00:00",
    "Sources": [
        {
            "Packages": [
                { "PackageIdentifier": "Git.Git" },
                { "PackageIdentifier": "Microsoft.VisualStudioCode", "Scope": "user" }
            ],
            "SourceDetails": {
                "Argument": "https://cdn.winget.microsoft.com/cache",
                "Identifier": "Microsoft.Winget.Source_8wekyb3d8bbwe",
                "Name": "winget",
                "Type": "Microsoft.PreIndexed.Package"
            }
        },
        {
            "Packages": [{ "PackageIdentifier": "9NBLGGH4NNS1" }],
            "SourceDetails": {
                "Argument": "https://storeedgefd.dsx.mp.microsoft.com/v9.0",
                "Identifier": "StoreEdgeFD",
                "Name": "msstore",
                "Type": "Microsoft.Rest"
            }
        }
    ],
    "WinGetVersion": "1.12.0"
}"#;

    fn names(export: &[u8]) -> Vec<String> {
        parse_export(export)
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect()
    }

    #[test]
    fn exported_from_every_source() {
        let expected = ["Git.Git", "Microsoft.VisualStudioCode", "9NBLGGH4NNS1"];
        assert_eq!(names(EXPORT.as_bytes()), expected);
        assert_eq!(names(format!("\u{feff}{EXPORT}").as_bytes()), expected);
    }

    #[test]
    fn nothing_exported() {
        assert!(names(br#"{ "Sources": [] }"#).is_empty());
        assert!(parse_export(b"").is_err());
    }
}
