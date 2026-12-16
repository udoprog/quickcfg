//! What goes wrong.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::process::ExitStatus;

/// What most things return.
pub(crate) type Result<T, E = Error> = core::result::Result<T, E>;

/// Something that went wrong, and what it was caused by.
#[derive(because::Error)]
pub struct Error {
    message: Message,
    source: Option<Box<Source>>,
}

/// Everything an [`Error`] can say.
#[derive(because::Message)]
pub(crate) enum Message {
    #[message("running `{0}`")]
    Running(String),
    #[message("no package manager named `{0}`")]
    UnknownPackageManager(String),
    #[message("no package name in `{0}`")]
    MissingPackageName(String),
    #[message("no package status in `{0}`")]
    MissingPackageStatus(String),
    #[message("no architecture in package name `{0}`")]
    MissingArchitecture(String),
    #[cfg(windows)]
    #[message("listing installed MSI products")]
    ListingProducts,
    #[message("reading metadata of {0}")]
    ReadingMetadata(PathBuf),
    #[message("adding mode to {0}")]
    AddingMode(PathBuf),
    #[cfg(windows)]
    #[message("only .exe files can be executable, not {0}")]
    NotExecutable(PathBuf),
    #[message("copying permissions to {0}")]
    CopyingPermissions(PathBuf),
    #[message("removing {0}")]
    Removing(PathBuf),
    #[message("linking {path} to {link}")]
    Linking { path: PathBuf, link: PathBuf },
    #[cfg(windows)]
    #[message("{0} can't be linked, it is neither a file nor a directory")]
    NotLinkable(PathBuf),
    #[message("checking for a newer release of qc")]
    CheckingRelease,
    #[message("installing qc {0}")]
    InstallingRelease(String),
}

#[derive(Debug, because::Source)]
enum Source {
    Io(io::Error),
    #[source(display)]
    Exit(Exit),
    Update(reinstallme::reinstall::Error),
}

/// How a command exited when it did not succeed, and what it printed.
#[derive(Debug)]
pub(crate) struct Exit {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.status.fmt(f)?;

        for (name, output) in [("stdout", &self.stdout), ("stderr", &self.stderr)] {
            let output = output.trim_end();

            if !output.is_empty() {
                write!(f, "\n{name}:\n{output}")?;
            }
        }

        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    use super::Exit;

    #[test]
    fn exit_shows_what_was_printed() {
        let exit = Exit {
            status: ExitStatus::from_raw(1 << 8),
            stdout: String::new(),
            stderr: String::from("E: Unable to locate package nope\n"),
        };

        assert_eq!(
            exit.to_string(),
            "exit status: 1\nstderr:\nE: Unable to locate package nope"
        );
    }
}
