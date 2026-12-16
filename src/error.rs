//! What goes wrong.

use std::fmt;
use std::io;
use std::path::{PathBuf, StripPrefixError};
use std::process::ExitStatus;
use std::str::FromStr;
use std::time::SystemTimeError;

use because::Context as _;

/// What most things return.
pub(crate) type Result<T, E = Error> = core::result::Result<T, E>;

/// Parse the `url` of a system.
pub(crate) fn parse_url(url: &str) -> Result<reqwest::Url> {
    reqwest::Url::parse(url)
        .map_err(Source::Url)
        .with_context(|| Message::ParsingUrl(url.to_owned()))
}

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
    #[message("planning system: {0}")]
    PlanningSystem(String),
    #[message("running unit: {0}")]
    RunningUnit(String),
    #[message("lock poisoned")]
    LockPoisoned,
    #[message("multiple systems modify path `{0}` in different ways")]
    ConflictingPath(PathBuf),
    #[message("multiple systems with conflicting path modifications")]
    ConflictingPaths,
    #[message("other system is modifying path, but not as a directory: {0}")]
    NotCreatedAsDirectory(PathBuf),
    #[message("file exists but is not a symlink: {0}")]
    NotASymlink(PathBuf),
    #[message(
        "symlink exists `{path}`, but contains the wrong link `{actual}`, \
         expected: {expected} (use `--force` to override)"
    )]
    WrongLink {
        path: PathBuf,
        actual: PathBuf,
        expected: PathBuf,
    },
    #[message("exists but is not a file: {0}")]
    NotAFile(PathBuf),
    #[message("exists but is not a directory: {0}")]
    NotADirectory(PathBuf),
    #[message("cannot handle the type of file {0}")]
    UnsupportedFileType(PathBuf),
    #[message("missing source: {0}")]
    MissingSource(PathBuf),
    #[message("opening {0}")]
    Opening(PathBuf),
    #[message("reading {0}")]
    Reading(PathBuf),
    #[message("reading link {0}")]
    ReadingLink(PathBuf),
    #[message("creating {0}")]
    Creating(PathBuf),
    #[message("creating directory {0}")]
    CreatingDirectory(PathBuf),
    #[message("writing {0}")]
    Writing(PathBuf),
    #[message("copying {from} to {to}")]
    Copying { from: PathBuf, to: PathBuf },
    #[message("parsing {0} as YAML")]
    ParsingYaml(PathBuf),
    #[message("comparing modification times for {0}")]
    ComparingModified(PathBuf),
    #[message("updating timestamps of {0}")]
    UpdatingTimestamps(PathBuf),
    #[message("computing the checksum of {0}")]
    Checksumming(PathBuf),
    #[message("comparing with the time of the last update")]
    ComparingTimestamps,
    #[message("walking {0}")]
    Walking(PathBuf),
    #[message("finding the path of {path} relative to {base}")]
    Relativizing { path: PathBuf, base: PathBuf },
    #[message("loading the hierarchy for {0}")]
    LoadingHierarchy(PathBuf),
    #[message("loading hierarchy key `{0}`")]
    LoadingKey(String),
    #[message("parsing a `{system}` system from hierarchy key `{key}`")]
    ParsingSystem { system: String, key: String },
    #[message("rendering template {0}")]
    RenderingTemplate(PathBuf),
    #[message("resolving `{0}`")]
    Resolving(String),
    #[message("rendering argument #{0}")]
    RenderingArgument(usize),
    #[message("cannot render argument #{0}")]
    UnrenderableArgument(usize),
    #[message("parsing `url` `{0}`")]
    ParsingUrl(String),
    #[message("target path `{0}` is not supported")]
    UnsupportedPath(String),
    #[message("base directories are required")]
    MissingBaseDirs,
    #[message("path is not valid UTF-8: {0}")]
    NotUtf8(PathBuf),
    #[message("path contains unsupported character {c:?}: {path}")]
    UnsupportedCharacter { c: char, path: String },
    #[message("missing `id`")]
    MissingId,
    #[message("cannot apply only-for systems")]
    ApplyingOnlyFor,
    #[message("downloading {0}")]
    Downloading(String),
    #[message("running `{command}`: exited with status {status}")]
    ExitedWith { command: PathBuf, status: i32 },
    #[message("checking for a working git command")]
    CheckingGit,
    #[message("cloning `{remote}` into {path}")]
    Cloning { remote: String, path: PathBuf },
    #[message("opening git repository {0}")]
    OpeningRepository(PathBuf),
    #[message("checking git repository {0} for updates")]
    CheckingRepository(PathBuf),
    #[message("updating git repository {0}")]
    UpdatingRepository(PathBuf),
}

#[derive(Debug, because::Source)]
enum Source {
    Io(io::Error),
    #[source(display)]
    Exit(Exit),
    Update(reinstallme::reinstall::Error),
    Error(Error),
    Anyhow(Anyhow),
    Yaml(serde_yaml::Error),
    Toml(toml::de::Error),
    #[source(no_from)]
    Url(<reqwest::Url as FromStr>::Err),
    Http(reqwest::Error),
    Walk(ignore::Error),
    StripPrefix(StripPrefixError),
    Template(handlebars::TemplateError),
    Render(handlebars::RenderError),
    Time(SystemTimeError),
}

/// An error from code which still returns anyhow errors, keeping its causes.
#[derive(Debug)]
struct Anyhow(anyhow::Error);

impl fmt::Display for Anyhow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Anyhow {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

impl From<anyhow::Error> for Source {
    fn from(error: anyhow::Error) -> Self {
        Source::Anyhow(Anyhow(error))
    }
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

    use anyhow::anyhow;
    use because::Context as _;

    use super::{Exit, Message};

    #[test]
    fn anyhow_causes_are_kept() {
        let error: Result<(), _> = Err(anyhow!("root").context("middle"));
        let error = error.context(Message::LockPoisoned).unwrap_err();

        assert_eq!(format!("{error:#}"), "lock poisoned: middle: root");
    }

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
