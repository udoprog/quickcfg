//! A unit of work. Does a single thing and DOES IT WELL.

use crate::{
    FileSystem, Timestamp,
    error::{Error, Message},
    file_system::{self, Place},
    git::GitSystem,
    hierarchy::{Data, HashTable, Table},
    http::Http,
    os, packages,
    packages::PackageManager,
    state::{FileKind, FileRecord, State},
    user_path::{UserPath, user_path_value},
};
use because::Context as _;
use fanfare::Scope;
use std::collections::BTreeSet;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;
use terrarium::{DirBuilder, Filesystem, Kind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dependency {
    /// Someone providing a file.
    /// The file is aliased by FileSystem.
    File(UnitId),
    /// Someone providing a directory.
    /// The file is aliased by FileSystem.
    Dir(UnitId),
    /// Direct dependency on other unit.
    Unit(UnitId),
}

pub type UnitId = usize;

#[derive(Debug, Default)]
pub struct UnitAllocator {
    current: AtomicUsize,
}

impl UnitAllocator {
    /// Create a new system unit.
    pub fn unit(&self, unit: impl Into<Unit>) -> SystemUnit {
        let id = self.allocate();
        SystemUnit::new(id, unit)
    }

    /// Allocate a new unit id.
    pub fn allocate(&self) -> UnitId {
        self.current.fetch_add(1, Ordering::Relaxed)
    }
}

/// All inputs for a system.
pub struct UnitInput<'a, 's> {
    /// The filesystem files are written to.
    pub fs: &'a Filesystem,
    /// Primary package manager.
    pub packages: &'a packages::Provider,
    /// Data loaded from the hierarchy.
    pub data: &'a Data,
    /// Read-only state.
    /// If none, the read state is the mutated state.
    pub read_state: &'a State<'s>,
    /// Unit-local state that can be mutated.
    pub state: &'a mut State<'s>,
    /// Current timestamp.
    pub now: Timestamp,
    /// Current git system.
    pub git_system: &'a dyn GitSystem,
    /// What files are downloaded with.
    pub http: &'a dyn Http,
    /// Where warnings are reported.
    pub scope: &'a Scope,
}

/// What a unit's apply returns: `bool` for one which might leave its file as
/// it was.
trait Outcome {
    fn written(self) -> bool;
}

impl Outcome for () {
    fn written(self) -> bool {
        true
    }
}

impl Outcome for bool {
    fn written(self) -> bool {
        self
    }
}

/// Declare unit enum.
macro_rules! unit {
    ($($name:ident,)*) => {
        /// A single unit of work.
        #[derive(Debug)]
        pub enum Unit {
            System,
            $($name($name),)*
        }

        impl Unit {
            /// The name of the kind of unit.
            pub fn kind(&self) -> &'static str {
                match self {
                    Unit::System => "System",
                    $(Unit::$name(..) => stringify!($name),)*
                }
            }

            /// Apply the unit, returning `false` if it left its file as it
            /// was.
            pub fn apply(&self, input: UnitInput) -> Result<bool, Error> {
                use self::Unit::*;

                match *self {
                    // do nothing.
                    System => Ok(true),
                    // do something.
                    $($name(ref unit) => unit.apply(input).map(Outcome::written),)*
                }
            }
        }

        impl fmt::Display for Unit {
            fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
                use self::Unit::*;

                match *self {
                    System => write!(fmt, "system unit"),
                    $($name(ref unit) => unit.fmt(fmt),)*
                }
            }
        }
    }
}

unit![
    FromDb,
    CopyFile,
    CopyTemplate,
    WriteTemplate,
    WriteFile,
    CopyPermissions,
    Symlink,
    CreateDir,
    Remove,
    Install,
    Download,
    AddMode,
    RunOnce,
    GitClone,
    GitUpdate,
    SetUserPath,
];

/// A system unit, which is a unit coupled with a set of dependencies.
#[derive(Debug)]
pub struct SystemUnit {
    /// The ID of this unit.
    pub id: UnitId,
    /// Dependencies of this unit.
    pub dependencies: Vec<Dependency>,
    /// Dependencies that this unit provides.
    pub provides: Vec<Dependency>,
    /// Whether the unit needs access to the main thread. For example, for user input.
    pub thread_local: bool,
    /// Index of the system this unit was planned for.
    pub system: Option<usize>,
    /// What to record in the state once the unit has written its file, by
    /// URI. Its checksum and timestamp are filled in then.
    pub record: Option<Box<(String, FileRecord)>>,
    /// The unit of work.
    /// Note: box to make it cheaper to move.
    unit: Box<Unit>,
}

impl fmt::Display for SystemUnit {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(
            fmt,
            "unit({:03}): {} (depends: {:?})",
            self.id, self.unit, self.dependencies
        )
    }
}

impl SystemUnit {
    /// Create a new system unit.
    pub fn new(id: UnitId, unit: impl Into<Unit>) -> Self {
        SystemUnit {
            id,
            dependencies: Vec::new(),
            provides: Vec::new(),
            thread_local: false,
            system: None,
            record: None,
            unit: Box::new(unit.into()),
        }
    }

    /// The unit of work.
    pub fn unit(&self) -> &Unit {
        &self.unit
    }

    /// Apply the unit of work, recording what it wrote.
    pub fn apply(&self, input: UnitInput) -> Result<(), Error> {
        let UnitInput {
            fs,
            packages,
            data,
            read_state,
            state,
            now,
            git_system,
            http,
            scope,
        } = input;

        let written = self.unit.apply(UnitInput {
            fs,
            packages,
            data,
            read_state,
            state: &mut *state,
            now,
            git_system,
            http,
            scope,
        })?;

        if let Some((uri, file)) = self.record.as_deref().filter(|_| written) {
            let path = Path::new(&file.path);

            let checksum = checksum(fs, file.kind, path)
                .with_context(|| Message::Checksumming(path.to_owned()))?;

            let file = FileRecord {
                checksum,
                updated: Timestamp::now(),
                ..file.clone()
            };

            state.record_file(uri.clone(), file);
        }

        Ok(())
    }
}

/// The SHA-256 in hex of the contents of a file or the target of a symlink.
pub(crate) fn checksum(
    fs: &Filesystem,
    kind: FileKind,
    path: &Path,
) -> std::io::Result<Option<String>> {
    let checksum = match kind {
        FileKind::File => sha256(&fs.read(path)?),
        FileKind::Symlink => sha256(fs.read_link(path)?.as_os_str().as_encoded_bytes()),
        FileKind::Directory => return Ok(None),
    };

    Ok(Some(checksum))
}

/// The SHA-256 of `bytes` in hex.
pub(crate) fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;

    let mut out = String::with_capacity(64);

    for b in Sha256::digest(bytes) {
        // Writing to a string cannot fail.
        let _ = write!(out, "{b:02x}");
    }

    out
}

impl Unit {
    /// The path a unit writes, what it writes there and what from.
    pub fn writes(&self) -> Option<(&Path, FileKind, Option<&Path>)> {
        match self {
            Unit::CopyFile(u) => Some((&u.to, FileKind::File, Some(&u.from))),
            Unit::CopyTemplate(u) => Some((&u.to, FileKind::File, Some(&u.from))),
            Unit::WriteTemplate(u) => Some((&u.to, FileKind::File, Some(&u.from))),
            Unit::WriteFile(u) => Some((&u.to, FileKind::File, None)),
            Unit::Symlink(u) => Some((&u.path, FileKind::Symlink, Some(&u.from))),
            Unit::CreateDir(u) => Some((&u.0, FileKind::Directory, None)),
            _ => None,
        }
    }

    /// The path a unit puts something at, if any.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Unit::CopyPermissions(u) => Some(&u.to),
            Unit::Download(u) => Some(&u.path),
            Unit::AddMode(u) => Some(&u.path),
            Unit::GitClone(u) => Some(&u.path),
            Unit::GitUpdate(u) => Some(&u.path),
            unit => unit.writes().map(|(path, ..)| path),
        }
    }
}

/// The configuration for a unit to copy a single file.
#[derive(Debug, Hash)]
pub struct FromDb {
    pub(crate) system: String,
    pub(crate) key: String,
}

impl fmt::Display for FromDb {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(
            fmt,
            "unit `{}` from database key `{}`",
            self.system, self.key
        )
    }
}

impl FromDb {
    fn apply(&self, _: UnitInput) -> Result<(), Error> {
        Ok(())
    }
}

impl From<FromDb> for Unit {
    fn from(value: FromDb) -> Unit {
        Unit::FromDb(value)
    }
}

/// The configuration to create a single directory.
#[derive(Debug)]
pub struct CreateDir(pub PathBuf);

impl fmt::Display for CreateDir {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "create directory {}", self.0.display())
    }
}

impl CreateDir {
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        let CreateDir(dir) = self;
        log::debug!("creating dir: {}", dir.display());
        input
            .fs
            .create_dir_with(dir, &DirBuilder::new())
            .with_context(|| Message::CreatingDirectory(dir.clone()))?;
        Ok(())
    }
}

impl From<CreateDir> for Unit {
    fn from(value: CreateDir) -> Unit {
        Unit::CreateDir(value)
    }
}

/// Remove a file, symlink or empty directory which was written but no longer
/// is, then forget it.
#[derive(Debug)]
pub struct Remove {
    /// The URI it was recorded under.
    pub uri: String,
    /// What was recorded as written.
    pub file: FileRecord,
    /// What the path named when the removal was planned.
    pub(crate) place: Place,
}

impl Remove {
    pub fn path(&self) -> &Path {
        Path::new(&self.file.path)
    }

    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        let fs = input.fs;
        let path = self.path();
        log::debug!("removing {}", path.display());

        let result = match file_system::try_open_meta(fs, path)? {
            None => Ok(()),
            // Something above it may have been replaced by a symlink since, by
            // an earlier unit or by someone else.
            Some(meta) if Place::new(fs, path, &meta)? != self.place => {
                input.scope.warning(format_args!(
                    "not removing {}: replaced since the run was planned",
                    path.display()
                ));
                Ok(())
            }
            Some(..) if self.file.kind == FileKind::Directory => fs.remove_dir(path),
            Some(meta) if meta.kind() == Kind::Dir => {
                return Err(Message::NotAFile(path.to_owned()).into());
            }
            Some(..) => fs.remove_file(path),
        };

        match result {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => {
                input.scope.warning(format_args!(
                    "not removing {}: no longer empty",
                    path.display()
                ));
            }
            result => result.with_context(|| Message::Removing(path.to_owned()))?,
        }

        input
            .state
            .forget_file(self.uri.clone(), self.file.path.clone());
        Ok(())
    }
}

impl fmt::Display for Remove {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "remove {} {}", self.file.kind.as_str(), self.file.path)
    }
}

impl From<Remove> for Unit {
    fn from(value: Remove) -> Unit {
        Unit::Remove(value)
    }
}

/// The configuration for a unit to copy a single file.
#[derive(Debug, Hash)]
pub struct CopyFile {
    /// The source file.
    pub from: PathBuf,
    /// Source file modification time.
    pub from_modified: SystemTime,
    /// The destination file.
    pub to: PathBuf,
    /// If the destination file exists.
    pub to_exists: bool,
}

impl fmt::Display for CopyFile {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(
            fmt,
            "copy file {} -> {}",
            self.from.display(),
            self.to.display()
        )
    }
}

impl CopyFile {
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        let CopyFile {
            ref from,
            ref from_modified,
            ref to,
            ..
        } = *self;

        log::debug!("{} -> {}", from.display(), to.display());
        file_system::copy(input.fs, from, to).with_context(|| Message::Copying {
            from: from.clone(),
            to: to.clone(),
        })?;
        os::copy_permissions(input.fs, from, to)?;
        // make sure timestamp is in sync.
        FileSystem::touch(input.fs, to, from_modified)
    }
}

impl From<CopyFile> for Unit {
    fn from(value: CopyFile) -> Unit {
        Unit::CopyFile(value)
    }
}

/// The configuration for a unit to copy a single file.
#[derive(Debug, Hash)]
pub struct CopyTemplate {
    /// The source file.
    pub from: PathBuf,
    /// Source file modification time.
    pub from_modified: SystemTime,
    /// The destination file.
    pub to: PathBuf,
    /// If the destination file exists, we assume that its content is the same.
    pub to_exists: bool,
}

impl fmt::Display for CopyTemplate {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(
            fmt,
            "template file {} -> {}",
            self.from.display(),
            self.to.display()
        )
    }
}

impl CopyTemplate {
    /// Construct the ID for this unit.
    pub(crate) fn id(&self) -> String {
        use std::hash::{Hash, Hasher};

        let mut state = fxhash::FxHasher64::default();
        self.hash(&mut state);

        format!("copy-template/{:x}", state.finish())
    }

    /// Read the template source and the hierarchy data it asks for.
    pub(crate) fn load(
        fs: &Filesystem,
        from: &Path,
        data: &Data,
    ) -> Result<(String, Table), Error> {
        let content = fs
            .read_to_string(from)
            .with_context(|| Message::Reading(from.to_owned()))?;

        let data = data
            .load_from_spec(&content)
            .with_context(|| Message::LoadingHierarchy(from.to_owned()))?;

        Ok((content, data))
    }

    /// Render the template source with the given data.
    pub(crate) fn render(from: &Path, content: &str, data: &Table) -> Result<Vec<u8>, Error> {
        use handlebars::{Context, Handlebars, Output, RenderContext, Renderable, Template};
        use std::io::{Cursor, Write};

        let reg = Handlebars::new();

        let mut out = Vec::<u8>::new();

        let rendering = || Message::RenderingTemplate(from.to_owned());

        let mut tpl = Template::compile(content).with_context(rendering)?;
        tpl.name = Some(from.display().to_string());

        let context = Context::wraps(data).with_context(rendering)?;

        tpl.render(
            &reg,
            &context,
            &mut RenderContext::new(None),
            &mut WriteOutput {
                write: Cursor::new(&mut out),
            },
        )
        .with_context(rendering)?;

        return Ok(out);

        struct WriteOutput<W: Write> {
            write: W,
        }

        impl<W: Write> Output for WriteOutput<W> {
            fn write(&mut self, seg: &str) -> Result<(), io::Error> {
                self.write.write_all(seg.as_bytes())
            }
        }
    }

    /// Load and render the template at `from`, failing if it cannot be.
    pub(crate) fn check(fs: &Filesystem, from: &Path, data: &Data) -> Result<(), Error> {
        let (content, values) = Self::load(fs, from, data)?;
        Self::render(from, &content, &values)?;
        Ok(())
    }

    /// Returns `false` if the template would render the same, and the
    /// destination is only touched.
    fn apply(&self, input: UnitInput) -> Result<bool, Error> {
        let CopyTemplate {
            ref from,
            ref from_modified,
            ref to,
            to_exists,
        } = *self;

        let UnitInput {
            fs,
            data,
            read_state,
            state,
            ..
        } = input;

        // Reading the template up front tells us which hierarchy variables it
        // uses, and so whether rendering can be skipped.
        let (content, data) = Self::load(fs, from, data)?;

        let id = self.id();
        let hash = (HashTable(&data), &content);

        if to_exists && read_state.is_hash_fresh(&id, hash) {
            // Nothing about the template would change, only update the modified time of the file.
            log::debug!("touching {}", to.display());
            // permissions might still have drifted, so re-sync them.
            os::copy_permissions(fs, from, to)?;
            FileSystem::touch(fs, to, from_modified)?;
            return Ok(false);
        }

        let out = Self::render(from, &content, &data)?;

        log::debug!("{} -> {} (template)", from.display(), to.display());
        file_system::write(fs, to, &out).with_context(|| Message::Writing(to.clone()))?;
        os::copy_permissions(fs, from, to)?;
        state.touch_hash(&id, hash)?;
        FileSystem::touch(fs, to, from_modified)?;
        Ok(true)
    }
}

impl From<CopyTemplate> for Unit {
    fn from(value: CopyTemplate) -> Unit {
        Unit::CopyTemplate(value)
    }
}

/// A unit to write a template which was rendered while planning.
#[derive(Debug, Hash)]
pub struct WriteTemplate {
    /// The template file.
    pub from: PathBuf,
    /// The destination file.
    pub to: PathBuf,
    /// The rendered contents.
    pub content: Vec<u8>,
}

impl fmt::Display for WriteTemplate {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(
            fmt,
            "template file {} -> {}",
            self.from.display(),
            self.to.display()
        )
    }
}

impl WriteTemplate {
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        log::debug!(
            "{} -> {} (template)",
            self.from.display(),
            self.to.display()
        );
        file_system::write(input.fs, &self.to, &self.content)
            .with_context(|| Message::Writing(self.to.clone()))?;
        os::copy_permissions(input.fs, &self.from, &self.to)
    }
}

impl From<WriteTemplate> for Unit {
    fn from(value: WriteTemplate) -> Unit {
        Unit::WriteTemplate(value)
    }
}

/// Write generated contents to a file.
#[derive(Debug)]
pub struct WriteFile {
    /// The destination file.
    pub to: PathBuf,
    /// The contents to write.
    pub content: Vec<u8>,
}

impl fmt::Display for WriteFile {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "write file {}", self.to.display())
    }
}

impl WriteFile {
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        log::debug!("write {}", self.to.display());
        file_system::write(input.fs, &self.to, &self.content)
            .with_context(|| Message::Writing(self.to.clone()))
    }
}

impl From<WriteFile> for Unit {
    fn from(value: WriteFile) -> Unit {
        Unit::WriteFile(value)
    }
}

/// The configuration for a unit to sync the permissions of a single file.
///
/// This is used when the contents of the destination are already up to date,
/// but its permissions have drifted from the source.
#[derive(Debug, Hash)]
pub struct CopyPermissions {
    /// The source file.
    pub from: PathBuf,
    /// The destination file.
    pub to: PathBuf,
}

impl fmt::Display for CopyPermissions {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(
            fmt,
            "copy permissions {} -> {}",
            self.from.display(),
            self.to.display()
        )
    }
}

impl CopyPermissions {
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        let CopyPermissions { ref from, ref to } = *self;

        log::debug!("{} -> {} (permissions)", from.display(), to.display());
        os::copy_permissions(input.fs, from, to)
    }
}

impl From<CopyPermissions> for Unit {
    fn from(value: CopyPermissions) -> Unit {
        Unit::CopyPermissions(value)
    }
}

/// The configuration for a unit to create a symlink.
#[derive(Debug)]
pub struct Symlink {
    /// What the link stands for: the copied symlink or the file linked to.
    pub from: PathBuf,
    /// `true` if the destination file needs to be removed.
    pub remove: bool,
    /// destination file to create.
    pub path: PathBuf,
    /// link to set up.
    pub link: PathBuf,
}

impl fmt::Display for Symlink {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(
            fmt,
            "link file {} to {}",
            self.path.display(),
            self.link.display()
        )
    }
}

impl Symlink {
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        let Symlink {
            remove,
            ref path,
            ref link,
            ..
        } = *self;

        if remove {
            log::debug!("re-linking {} to {}", path.display(), link.display());
            input
                .fs
                .remove_file(path)
                .with_context(|| Message::Removing(path.clone()))?;
        } else {
            log::debug!("linking {} to {}", path.display(), link.display());
        }

        input
            .fs
            .symlink(link, path)
            .with_context(|| Message::Linking {
                path: path.clone(),
                link: link.clone(),
            })?;

        Ok(())
    }
}

impl From<Symlink> for Unit {
    fn from(value: Symlink) -> Unit {
        Unit::Symlink(value)
    }
}

/// Install a number of packages.
#[derive(Debug)]
pub struct Install {
    pub package_manager: Arc<dyn PackageManager>,
    pub all_packages: BTreeSet<String>,
    pub to_install: Vec<String>,
    pub id: String,
    /// If `to_install` was narrowed down by listing the installed packages.
    pub checked: bool,
}

impl fmt::Display for Install {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        if self.to_install.is_empty() {
            return write!(fmt, "install packages");
        }

        let names = self.to_install.join(", ");

        if self.checked {
            write!(fmt, "{}: install packages: {}", self.id, names)
        } else {
            write!(
                fmt,
                "{}: install packages (installed set not checked): {}",
                self.id, names
            )
        }
    }
}

impl Install {
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        let UnitInput { state, scope, .. } = input;

        let Install {
            ref package_manager,
            ref all_packages,
            ref to_install,
            ref id,
            ..
        } = *self;

        if !to_install.is_empty() {
            let names = to_install.join(", ");
            log::debug!("Installing packages for `{}`: {}", id, names);
            package_manager.install_packages(scope, to_install)?;
        }

        state.touch_hash(id, all_packages)?;
        Ok(())
    }
}

impl From<Install> for Unit {
    fn from(value: Install) -> Unit {
        Unit::Install(value)
    }
}

/// Download the given URL to the given path, unless there is a file there.
#[derive(Debug)]
pub struct Download {
    pub url: reqwest::Url,
    pub path: PathBuf,
}

impl fmt::Display for Download {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "download {} to {}", self.url, self.path.display())
    }
}

impl Download {
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        let UnitInput { fs, http, .. } = input;
        let Download { url, path } = self;

        if file_system::is_file(fs, path) {
            return Ok(());
        }

        let mut response = http.get(url)?;
        let downloading = || Message::Downloading(url.to_string());

        if !response.status.is_success() {
            return Err(Error::from(Message::HttpStatus(response.status)))
                .with_context(downloading);
        }

        file_system::replace(fs, path, |file| {
            io::copy(&mut response.body, file).with_context(downloading)?;

            // A file which is there counts as complete from now on, so it has
            // to be, even if the machine loses power.
            file.sync_all()
                .with_context(|| Message::Writing(path.clone()))
        })
    }
}

impl From<Download> for Unit {
    fn from(value: Download) -> Unit {
        Unit::Download(value)
    }
}

/// Mode modifications to apply.
#[repr(u32)]
pub enum Mode {
    Execute = 1,
    Read = 2,
    Write = 4,
}

/// Change the permissions of the given file.
#[derive(Debug)]
pub struct AddMode {
    pub path: PathBuf,
    user: u32,
    group: u32,
    other: u32,
}

impl AddMode {
    /// Create a new add mode unit.
    pub fn new<P>(path: &P) -> Self
    where
        P: ?Sized + AsRef<Path>,
    {
        Self {
            path: path.as_ref().to_owned(),
            user: 0,
            group: 0,
            other: 0,
        }
    }

    /// If the added mode is executable.
    pub fn is_executable(&self) -> bool {
        if self.user & (Mode::Execute as u32) != 0 {
            return true;
        }

        if self.group & (Mode::Execute as u32) != 0 {
            return true;
        }

        if self.other & (Mode::Execute as u32) != 0 {
            return true;
        }

        false
    }

    /// Modify user mode.
    pub fn user(mut self, mode: Mode) -> Self {
        self.user |= mode as u32;
        self
    }

    /// Modify group mode.
    pub fn group(mut self, mode: Mode) -> Self {
        self.group |= mode as u32;
        self
    }

    /// Modify other mode.
    pub fn other(mut self, mode: Mode) -> Self {
        self.other |= mode as u32;
        self
    }
}

impl AddMode {
    /// Convert into a unix mode.
    pub fn unix_mode(&self) -> u32 {
        let AddMode {
            user, group, other, ..
        } = *self;

        (user << (3 * 2)) + (group << 3) + other
    }
}

impl fmt::Display for AddMode {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(
            fmt,
            "add mode {:o} to {}",
            self.unix_mode(),
            self.path.display()
        )
    }
}

impl AddMode {
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        os::add_mode(input.fs, self)
    }
}

impl From<AddMode> for Unit {
    fn from(value: AddMode) -> Unit {
        Unit::AddMode(value)
    }
}

/// Run the given executable once.
#[derive(Debug)]
pub struct RunOnce {
    /// ID to mark once run.
    pub id: String,
    /// Path to run.
    pub path: PathBuf,
    /// Run using a shell.
    pub shell: bool,
    /// Run as root or super user.
    pub root: bool,
    /// Arguments to add when running the command.
    pub args: Vec<String>,
}

impl fmt::Display for RunOnce {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "run `{}` once as `{}`", self.path.display(), self.id)
    }
}

impl RunOnce {
    /// Construct a new RunOnce.
    pub fn new(id: String, path: PathBuf) -> RunOnce {
        RunOnce {
            id,
            path,
            shell: false,
            root: false,
            args: Vec::new(),
        }
    }

    /// Apply the unit.
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        use crate::command::Command;

        let UnitInput { state, scope, .. } = input;

        let RunOnce {
            ref id,
            ref path,
            shell,
            root,
            ref args,
        } = *self;

        let status = run_command(scope, path, root, shell, args)?;

        if status != 0 {
            return Err(Message::ExitedWith {
                command: path.clone(),
                status,
            }
            .into());
        }

        state.touch_once(id);
        return Ok(());

        #[cfg(windows)]
        fn run_command(
            scope: &Scope,
            path: &Path,
            root: bool,
            _shell: bool,
            args: &[String],
        ) -> Result<i32, Error> {
            let mut cmd = Command::new(path);
            cmd.args(args);

            if root {
                return cmd
                    .runas()
                    .with_context(|| Message::Running(path.display().to_string()));
            }

            let status = cmd
                .status_in(scope)
                .with_context(|| Message::Running(path.display().to_string()))?;

            exit_code(path, status)
        }

        #[cfg(not(windows))]
        fn run_command(
            scope: &Scope,
            path: &Path,
            root: bool,
            shell: bool,
            args: &[String],
        ) -> Result<i32, Error> {
            let mut cmd = if root {
                let mut cmd = Command::new("sudo");
                cmd.args(["-p", "[sudo] password for %u to run downloaded exe: ", "--"]);

                if shell {
                    cmd.arg("/bin/sh");
                    cmd.arg("--");
                    cmd.arg(path);
                } else {
                    cmd.arg(path);
                }

                cmd
            } else if shell {
                let mut cmd = Command::new("/bin/sh");
                cmd.arg(path);
                cmd
            } else {
                Command::new(path)
            };

            cmd.args(args);

            let status = cmd
                .status_in(scope)
                .with_context(|| Message::Running(path.display().to_string()))?;

            exit_code(path, status)
        }

        fn exit_code(path: &Path, status: std::process::ExitStatus) -> Result<i32, Error> {
            status.code().ok_or_else(|| {
                Error::from(Message::ExitedWithoutCode {
                    command: path.to_owned(),
                    status,
                })
            })
        }
    }
}

impl From<RunOnce> for Unit {
    fn from(value: RunOnce) -> Unit {
        Unit::RunOnce(value)
    }
}

/// Run the given executable once.
#[derive(Debug)]
pub struct GitClone {
    /// The ID of the thing being cloned.
    pub id: String,
    /// Remote to clone.
    pub remote: String,
    /// Git repository.
    pub path: PathBuf,
}

impl fmt::Display for GitClone {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(
            fmt,
            "git clone `{}` to `{}`",
            self.remote,
            self.path.display()
        )
    }
}

impl GitClone {
    /// Apply the unit.
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        let UnitInput {
            state, git_system, ..
        } = input;

        let GitClone {
            ref id,
            ref remote,
            ref path,
        } = *self;

        log::debug!("Cloning `{}` into `{}`", remote, path.display());
        GitSystem::clone(git_system, remote, path)?;
        state.touch(id);
        Ok(())
    }
}

impl From<GitClone> for Unit {
    fn from(value: GitClone) -> Unit {
        Unit::GitClone(value)
    }
}

/// Run the given executable once.
#[derive(Debug)]
pub struct GitUpdate {
    /// The ID of the thing being cloned.
    pub id: String,
    /// Git repository.
    pub path: PathBuf,
    /// Reset it to what is fetched, discarding local commits and changes.
    pub reset: bool,
}

impl fmt::Display for GitUpdate {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "git update: {}", self.path.display())
    }
}

impl GitUpdate {
    /// Apply the unit.
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        let UnitInput {
            state,
            git_system,
            scope,
            ..
        } = input;

        let GitUpdate {
            ref id,
            ref path,
            reset,
        } = *self;

        let git = git_system.open(path)?;

        if git.needs_update(scope)? {
            if reset {
                log::debug!("Resetting `{}`", git.path().display());
                git.force_update()?;
            } else {
                log::debug!("Updating `{}`", git.path().display());
                git.update(scope)?;
            }
        }

        state.touch(id);
        Ok(())
    }
}

impl From<GitUpdate> for Unit {
    fn from(value: GitUpdate) -> Unit {
        Unit::GitUpdate(value)
    }
}

/// Set the user's `Path` on Windows, and record the entries quickcfg put in it.
#[derive(Debug)]
pub struct SetUserPath {
    /// Where the value is written.
    pub user_path: Arc<dyn UserPath>,
    /// The value it had when planned.
    pub old: Option<String>,
    /// The value planned from `old`, which is only shown: what is written is
    /// computed from the value there is by then.
    pub new: String,
    /// The entries which quickcfg puts there, in order.
    pub entries: Vec<String>,
    /// The entries recorded as put there by an earlier run.
    pub recorded: Vec<String>,
}

impl fmt::Display for SetUserPath {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "set user Path to `{}`", self.new)?;

        if let Some(old) = &self.old {
            write!(fmt, " (was `{old}`)")?;
        }

        Ok(())
    }
}

impl SetUserPath {
    /// Apply the unit.
    fn apply(&self, input: UnitInput) -> Result<(), Error> {
        let UnitInput { state, scope, .. } = input;

        // Something run since planning, such as an installer, may have changed
        // the value.
        let current = self.user_path.get().context(Message::ReadingUserPath)?;
        let new = user_path_value(current.as_deref(), &self.entries, &self.recorded);

        if let Some(new) = &new {
            log::debug!("setting user Path to {new}");
            self.user_path.set(new).context(Message::WritingUserPath)?;
        }

        state.record_path_entries(self.entries.clone());

        if new.is_none() {
            return Ok(());
        }

        if let Err(error) = self.user_path.broadcast() {
            scope.warning(format_args!(
                "the user Path was changed, but telling running programs failed: {error}; \
                 programs started from now on may only see it after logging in again"
            ));
        }

        Ok(())
    }
}

impl From<SetUserPath> for Unit {
    fn from(value: SetUserPath) -> Unit {
        Unit::SetUserPath(value)
    }
}
