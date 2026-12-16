//! What goes wrong.

use std::env::VarError;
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
    #[message("reading environment variable `{0}`")]
    ReadingEnvironment(String),
    #[message("asking `{0}`")]
    Prompting(String),
    #[message("unknown directory `qc://{0}`, expected home, bin, data, cache or config")]
    UnknownDirectory(String),
    #[message("no directory for `qc://{0}` on this platform")]
    MissingDirectory(String),
    #[message("base directories are required for `qc://{0}`")]
    MissingBaseDirsFor(String),
    #[message("relative paths do not support protocols")]
    RelativeProtocol,
    #[message("unsupported protocol `{0}`")]
    UnsupportedProtocol(String),
    #[message("missing closing '}}'")]
    UnclosedVariable,
    #[message("empty variable")]
    EmptyVariable,
    #[message("empty environment variable")]
    EmptyEnvironmentVariable,
    #[message("bad index in template")]
    TemplateIndex,
    #[message("parsing jinja template")]
    ParsingJinja,
    #[message("evaluating jinja template")]
    EvaluatingJinja,
    #[message("parsing {0} as TOML")]
    ParsingToml(PathBuf),
    #[message("bad part in specification `{0}`: missing key")]
    MissingSpecificationKey(String),
    #[message("bad part in specification `{part}`: bad type `{kind}`")]
    BadSpecificationType { part: String, kind: String },
    #[message("missing key `{0}` in hierarchy")]
    MissingKey(String),
    #[message("expected mapping as defined by key `{key}` but found {found}")]
    ExpectedMapping { key: String, found: String },
    #[message("loading configuration in {0}")]
    LoadingConfiguration(PathBuf),
    #[message(
        "Found quickcfg.yml but no quickcfg.toml: the configuration is now read as TOML. \
         Run `qc migrate` to convert it, or `qc sync` (or `git pull`) if the repository was \
         converted elsewhere"
    )]
    YamlConfiguration,
    #[message(
        "quickcfg.toml: Hierarchy entry `{0}` names a YAML file, but the hierarchy is now \
         read as TOML. Run `qc migrate` to convert it"
    )]
    YamlHierarchyEntry(String),
    #[message(
        "{0} is not managed by qc, or not yet recorded: files are recorded when qc next \
         writes them"
    )]
    NotManaged(PathBuf),
    #[message("running editor `{0}`")]
    RunningEditor(String),
    #[message("editor `{program}` did not exit normally: {status}")]
    EditorNotExited { program: String, status: ExitStatus },
    #[message("${0} is not valid unicode")]
    NotUnicode(&'static str),
    #[message("invalid ${name}: {value}")]
    InvalidEditor { name: &'static str, value: String },
    #[message("invalid ${name}, no program named: {value}")]
    MissingProgram { name: &'static str, value: String },
    #[message("cannot edit: neither $VISUAL nor $EDITOR is set")]
    MissingEditor,
    #[message("unterminated single quote")]
    UnterminatedSingleQuote,
    #[message("unterminated double quote")]
    UnterminatedDoubleQuote,
    #[message("trailing backslash")]
    TrailingBackslash,
    #[message("quickcfg.yml not found in the configuration root")]
    MissingYamlConfiguration,
    #[message("cannot convert the configuration to TOML, nothing was changed:\n  {0}")]
    CannotConvert(String),
    #[message("failed to remove {path} again: {error}")]
    RemovingWritten { path: PathBuf, error: io::Error },
    #[message("wrote the TOML files, but failed to remove {0}")]
    RemovingReplaced(PathBuf),
    #[message("missing configuration directory: {0}")]
    MissingRoot(PathBuf),
    #[message("writing the paths in conflict")]
    WritingConflicts,
    #[message(
        "{0} path(s) were changed since qc wrote them or were not written by qc, \
         so nothing was applied (use `--force` to overwrite them)"
    )]
    Conflicts(usize),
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
    Var(VarError),
    Jinja(Jinja),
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

/// A jinja error, described together with where in the template it happened.
#[derive(Debug)]
struct Jinja(minijinja::Error);

impl fmt::Display for Jinja {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#}", self.0)
    }
}

impl std::error::Error for Jinja {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        std::error::Error::source(&self.0)
    }
}

impl From<minijinja::Error> for Source {
    fn from(error: minijinja::Error) -> Self {
        Source::Jinja(Jinja(error))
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
