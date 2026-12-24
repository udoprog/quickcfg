//! What goes wrong.

use std::env::VarError;
use std::fmt;
use std::io;
use std::num::TryFromIntError;
use std::path::{PathBuf, StripPrefixError};
use std::process::ExitStatus;
use std::str::FromStr;
use std::time::SystemTimeError;

use because::Context as _;

/// What most things return.
pub(crate) type Result<T, E = Error> = core::result::Result<T, E>;

/// A failure of any type, for code which fails in too many ways to name each
/// of them before a message says what it was doing.
pub(crate) type Cause = Box<dyn std::error::Error + Send + Sync>;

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
pub enum Message {
    #[message("running `{0}`")]
    Running(String),
    #[message("no package manager named `{0}`")]
    UnknownPackageManager(String),
    #[message("no package name in `{0}`")]
    MissingPackageName(String),
    #[message("no architecture for package `{0}`")]
    MissingArchitecture(String),
    #[message("reading what winget exported")]
    ReadingExport,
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
    #[message("checking for a newer release of qc")]
    CheckingRelease,
    #[message("installing qc {0}")]
    InstallingRelease(String),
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
    #[message("reading directory {0}")]
    ReadingDirectory(PathBuf),
    #[message("writing {0}")]
    Writing(PathBuf),
    #[message("another run is writing {0} at the same time")]
    WrittenByAnother(PathBuf),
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
    #[message("reading the user's `Path`")]
    ReadingUserPath,
    #[message("writing the user's `Path`")]
    WritingUserPath,
    #[message("missing `id`")]
    MissingId,
    #[message("cannot apply {0} systems")]
    NotExpanded(&'static str),
    #[message("hierarchy key `{0}` is read again by a `from-db` system in it")]
    ReadsItself(String),
    #[message("downloading {0}")]
    Downloading(String),
    #[message("the server responded with {0}")]
    HttpStatus(reqwest::StatusCode),
    #[message("running `{command}`: exited with status {status}")]
    ExitedWith { command: PathBuf, status: i32 },
    #[message("running `{command}`: {status}")]
    ExitedWithoutCode {
        command: PathBuf,
        status: ExitStatus,
    },
    #[message("cloning `{remote}` into {path}")]
    Cloning { remote: String, path: PathBuf },
    #[message("opening git repository {0}")]
    OpeningRepository(PathBuf),
    #[message("checking git repository {0} for updates")]
    CheckingRepository(PathBuf),
    #[message("updating git repository {0}")]
    UpdatingRepository(PathBuf),
    #[message("reading the status of git repository {0}")]
    ReadingStatus(PathBuf),
    #[message("checking for uncommitted changes in {0}")]
    CheckingChanges(PathBuf),
    #[message("checking which files git ignores in {0}")]
    CheckingIgnored(PathBuf),
    #[message("fetching the upstream of {0}")]
    FetchingUpstream(PathBuf),
    #[message("comparing {0} with its upstream")]
    ComparingUpstream(PathBuf),
    #[message("rebasing {0} onto its upstream")]
    Rebasing(PathBuf),
    #[message("a rebase is already in progress in {0}")]
    RebaseInProgress(PathBuf),
    #[message("aborting the rebase, run `git rebase --abort`")]
    AbortingRebase,
    #[message("remote has nothing matching `{0}`")]
    MissingRef(String),
    #[message("nothing has been fetched from `origin`")]
    NothingFetched,
    #[message("repository has no working tree")]
    MissingWorktree,
    #[message("local changes would be overwritten: {0}")]
    LocalChanges(String),
    #[message("failed to check out `{path}`: {reason}")]
    CheckingOut { path: String, reason: String },
    #[message("illegal path in repository: {0}")]
    IllegalPath(String),
    #[message("HEAD is detached, check out the branch to synchronize")]
    DetachedHead,
    #[message("`{0}` has no upstream branch, set one with `git branch --set-upstream-to`")]
    MissingUpstream(String),
    #[message("uncommitted changes in {path}, commit or remove them first:\n  {changes}")]
    UncommittedChanges { path: PathBuf, changes: String },
    #[message(
        "local commits conflict with upstream, the rebase has been aborted. \
         Conflicting files:\n  {0}"
    )]
    RebaseConflict(String),
    #[message("pushing local commits")]
    Pushing,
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
    #[message("missing configuration file: {0}")]
    MissingConfiguration(PathBuf),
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
    #[message(
        "{0} path(s) were changed since qc wrote them or were not written by qc, \
         so nothing was applied (use `--force` to overwrite or remove them)"
    )]
    Conflicts(usize),
    #[message(
        "{0} path(s) are written by more than one system, so what ends up there would depend \
         on which runs last (change the configuration so that one system writes each)"
    )]
    SharedPaths(usize),
    #[message("more than one system has the id `{id}`:\n  {systems}")]
    DuplicateId { id: String, systems: String },
    #[message("systems require each other in a circle, so none of them can go first: {0}")]
    RequiresCircle(String),
    #[message("found {0} problem(s) with the files qc has written")]
    Differs(usize),
    #[message("opening state database {0}")]
    OpeningDatabase(PathBuf),
    #[message("migrating state database {0}")]
    MigratingDatabase(PathBuf),
    #[message("reading state database {0}")]
    ReadingDatabase(PathBuf),
    #[message("loading the stored state")]
    LoadingState,
    #[message("storing the state")]
    SavingState,
    #[message("stored file `{uri}` has unknown kind `{kind}`")]
    UnknownFileKind { uri: String, kind: String },
    #[message("stored timestamp out of range: {0}")]
    TimestampOutOfRange(i64),
    #[message("converting a timestamp to milliseconds")]
    ConvertingTimestamp,
    #[message("`qc edit` cannot be combined with --init, --paths, --self-update or --plan")]
    EditOptions,
    #[message(
        "`qc sync` cannot be combined with --init, --paths, --self-update, --plan, --force, \
         --reset-repos or --updates-only"
    )]
    SyncOptions,
    #[message(
        "`qc verify` cannot be combined with --init, --paths, --self-update, --plan, --force, \
         --reset-repos or --updates-only"
    )]
    VerifyOptions,
    #[message(
        "`qc path add` cannot be combined with --init, --paths, --self-update, --plan, --force, \
         --reset-repos or --updates-only"
    )]
    PathOptions,
    #[message("{0} has uncommitted changes, commit or discard them first")]
    UncommittedConfiguration(PathBuf),
    #[message("`{0}` cannot be added to PATH, since it would be read as a path template")]
    PathTemplate(String),
    #[message("editing {0}")]
    Editing(PathBuf),
    #[message("`{0}` in quickcfg.toml is not a list")]
    NotAList(String),
    #[message("expected a table in quickcfg.toml")]
    NotATable,
    #[message("committing {paths} in {repo}")]
    Committing { paths: String, repo: PathBuf },
    #[message("no git author is configured, set `user.name` and `user.email`")]
    MissingAuthor,
    #[message("--init cannot be used with --plan")]
    InitWithPlan,
    #[message("getting the current directory")]
    CurrentDirectory,
    #[message("making {0} absolute")]
    MakingAbsolute(PathBuf),
    #[message("constructing the thread pool")]
    ConstructingThreadPool,
    #[message("loading facts")]
    LoadingFacts,
    #[message("writing the plan")]
    WritingPlan,
    #[message("failed to run all systems")]
    FailedSystems,
    #[message("failed to run all units")]
    FailedUnits,
    #[message("could not schedule all units")]
    Unscheduled,
}

#[derive(Debug, because::Source)]
enum Source {
    Io(io::Error),
    #[source(display)]
    Exit(Exit),
    Update(reinstallme::reinstall::Error),
    Error(Error),
    Boxed(Boxed),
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
    TryFromInt(TryFromIntError),
    ThreadPool(rayon::ThreadPoolBuildError),
    Json(serde_json::Error),
    Sqll(sqll::Error),
}

/// A [`Cause`] as an error of its own, keeping what caused it.
#[derive(Debug)]
struct Boxed(Cause);

impl fmt::Display for Boxed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Boxed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

impl From<Cause> for Source {
    fn from(cause: Cause) -> Self {
        Source::Boxed(Boxed(cause))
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

    use because::Context as _;

    use super::{Cause, Error, Exit, Message};

    #[test]
    fn boxed_causes_are_kept() {
        let inner: Result<(), _> = Err(std::io::Error::other("root"));
        let cause = Cause::from(inner.context(Message::LockPoisoned).unwrap_err());
        let error: Result<(), Error> = Err(cause).context(Message::LoadingState);

        assert_eq!(
            format!("{:#}", error.unwrap_err()),
            "loading the stored state: lock poisoned: root"
        );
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
