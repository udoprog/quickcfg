//! Git integration using gitoxide.

use crate::error::{Cause, Error, Message, Result};
use because::Context as _;
use fanfare::Scope;
use gix::ObjectId;
use gix::attrs::StateRef;
use gix::bstr::{BStr, BString, ByteSlice};
use gix::filter::plumbing as filter;
use gix::index::entry::{Flags, Mode, Stat};
use gix::index::fs::Metadata;
use gix::objs::Find as _;
use gix::progress::Discard;
use gix::refs::transaction::{Change, LogChange, PreviousValue, RefEdit};
use gix::remote::Direction;
use gix::status::UntrackedFiles;
use gix::status::tree_index::TrackRenames;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub struct GitSystem(());

impl GitSystem {
    pub fn new() -> Self {
        GitSystem(())
    }
}

impl super::GitSystem for GitSystem {
    fn clone(&self, url: &str, path: &Path) -> Result<Box<dyn super::Git>> {
        clone(url, path).with_context(|| Message::Cloning {
            remote: url.to_owned(),
            path: path.to_owned(),
        })
    }

    fn open(&self, path: &Path) -> Result<Box<dyn super::Git>> {
        open(path).with_context(|| Message::OpeningRepository(path.to_owned()))
    }
}

fn clone(url: &str, path: &Path) -> Result<Box<dyn super::Git>, Cause> {
    let interrupt = AtomicBool::new(false);
    let mut prepare = gix::prepare_clone(url, path)?;
    let (mut checkout, _) = prepare.fetch_then_checkout(Discard, &interrupt)?;
    let (repo, outcome) = checkout.main_worktree(Discard, &interrupt)?;
    checkout_errors(&outcome)?;
    Ok(Box::new(Gix::new(path, repo)?))
}

fn open(path: &Path) -> Result<Box<dyn super::Git>, Cause> {
    Ok(Box::new(Gix::new(path, gix::open(path)?)?))
}

/// Helper to interact with a git repository.
pub struct Gix {
    path: PathBuf,
    repo: gix::Repository,
    /// The commit last fetched.
    fetched: Cell<Option<ObjectId>>,
}

impl fmt::Debug for Gix {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.debug_struct("Gix").field("path", &self.path).finish()
    }
}

/// How local modifications are treated when moving to another commit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Checkout {
    /// Refuse to overwrite local modifications.
    Safe,
    /// Discard local modifications, like `git reset --hard`.
    Force,
}

impl Gix {
    fn new(path: &Path, mut repo: gix::Repository) -> Result<Self, Cause> {
        // Reflogs need an identity, which git makes up when none is configured.
        repo.committer_or_set_fallback("quickcfg", "quickcfg@localhost")?;

        Ok(Gix {
            path: path.to_owned(),
            repo,
            fetched: Cell::new(None),
        })
    }

    fn fetched(&self) -> Result<ObjectId, Cause> {
        Ok(self.fetched.get().context(Message::NothingFetched)?)
    }

    fn merge_base(&self, a: ObjectId, b: ObjectId) -> Result<Option<ObjectId>, Cause> {
        Ok(self.repo.merge_base(a, b)?.map(|id| id.detach()))
    }

    /// Fetch the single ref described by `refspec` from `remote`.
    fn fetch(&self, remote: gix::Remote<'_>, refspec: &BStr) -> Result<ObjectId, Cause> {
        let mut remote = remote.with_fetch_tags(gix::remote::fetch::Tags::None);
        remote.replace_refspecs(Some(refspec), Direction::Fetch)?;

        let interrupt = AtomicBool::new(false);

        let outcome = remote
            .connect(Direction::Fetch)?
            .prepare_fetch(Discard, Default::default())?
            .receive(Discard, &interrupt)?;

        let fetched = outcome
            .ref_map
            .mappings
            .iter()
            .find_map(|m| m.remote.as_id())
            .map(|id| id.to_owned())
            .with_context(|| Message::MissingRef(refspec.to_string()))?;

        self.fetched.set(Some(fetched));
        Ok(fetched)
    }

    /// Paths which differ from `HEAD`, either in the index or in the working
    /// tree.
    fn modified_paths(&self, untracked: UntrackedFiles) -> Result<HashSet<BString>, Cause> {
        let mut paths = HashSet::new();

        // Both sides of a rename are wanted, so don't pair them up.
        let status = self
            .repo
            .status(Discard)?
            .untracked_files(untracked)
            .index_worktree_rewrites(None)
            .tree_index_track_renames(TrackRenames::Disabled)
            .into_iter(None)?;

        for item in status {
            paths.insert(item?.location().to_owned());
        }

        Ok(paths)
    }

    /// Move `HEAD` and the working tree to the commit `target`.
    fn checkout(&self, target: ObjectId, mode: Checkout) -> Result<(), Cause> {
        let workdir = self
            .repo
            .workdir()
            .context(Message::MissingWorktree)?
            .to_owned();

        let target_tree = self.repo.find_commit(target)?.tree_id()?.detach();
        let head_tree = self.repo.head_tree_id_or_empty()?.detach();

        let mut index = self.repo.index_from_tree(&target_tree)?;
        let head_index = self.repo.index_from_tree(&head_tree)?;
        let current = self.repo.index_or_empty()?;

        let wanted = entries(&index);
        let at_head = entries(&head_index);
        let modified = self.modified_paths(UntrackedFiles::None)?;

        let mut changed = HashSet::new();

        for (path, entry) in &wanted {
            if at_head.get(path) != Some(entry) {
                changed.insert(path.clone());
            }
        }

        let mut remove = at_head
            .keys()
            .filter(|path| !wanted.contains_key(*path))
            .cloned()
            .collect::<HashSet<_>>();

        match mode {
            Checkout::Safe => {
                let mut conflicts = Vec::new();

                for path in changed.iter().chain(remove.iter()) {
                    // A path new to the working tree must not replace an
                    // untracked file.
                    let untracked =
                        !at_head.contains_key(path) && exists(&workdir, path.as_bstr())?;

                    if modified.contains(path) || untracked {
                        conflicts.push(path.to_string());
                    }
                }

                if !conflicts.is_empty() {
                    conflicts.sort();
                    return Err(Error::from(Message::LocalChanges(conflicts.join(", "))).into());
                }
            }
            Checkout::Force => {
                for path in modified {
                    if wanted.contains_key(&path) {
                        changed.insert(path);
                    } else if current.entry_by_path(path.as_bstr()).is_some() {
                        remove.insert(path);
                    }
                }
            }
        }

        for (entry, path) in index.entries_mut_with_paths() {
            if !changed.contains(path) {
                entry.flags.insert(Flags::SKIP_WORKTREE);
            }
        }

        let mut options = self
            .repo
            .checkout_options(gix::worktree::stack::state::attributes::Source::IdMapping)?;
        options.overwrite_existing = true;

        let objects = self.repo.objects.clone().into_arc()?;

        let outcome = gix::worktree::state::checkout(
            &mut index,
            &workdir,
            objects,
            &Discard,
            &Discard,
            &AtomicBool::new(false),
            options,
        )?;

        checkout_errors(&outcome)?;

        for path in &remove {
            remove_file(&workdir, path.as_bstr())?;
        }

        // Entries left alone keep the file metadata already recorded for them,
        // so later status checks don't have to re-read their contents.
        for (entry, path) in index.entries_mut_with_paths() {
            if !entry.flags.contains(Flags::SKIP_WORKTREE) {
                continue;
            }

            entry.flags.remove(Flags::SKIP_WORKTREE);

            if let Some(old) = current.entry_by_path(path)
                && old.id == entry.id
                && old.mode == entry.mode
            {
                entry.stat = old.stat;
            }
        }

        index.write(Default::default(), Default::default())?;
        drop(current);

        self.repo.edit_reference(RefEdit {
            change: Change::Update {
                log: LogChange {
                    message: "quickcfg: update".into(),
                    ..LogChange::default()
                },
                expected: PreviousValue::Any,
                new: gix::refs::Target::Object(target),
            },
            name: "HEAD".try_into()?,
            deref: true,
        })?;

        Ok(())
    }

    fn try_needs_update(&self, scope: &Scope) -> Result<bool, Cause> {
        let remote = match self.repo.try_find_remote("origin") {
            Some(remote) => remote?,
            None => {
                scope.warning(format_args!(
                    "{}: no `origin` remote, not checking for updates",
                    self.path.display()
                ));
                return Ok(false);
            }
        };

        let head_branch = match self.repo.head_name()? {
            Some(name) => name.as_bstr().to_owned(),
            None => BString::from("HEAD"),
        };

        let fetched = self.fetch(remote, head_branch.as_bstr())?;

        let head = self.repo.head_id()?.detach();

        if fetched != head {
            // check if remote is a base
            return Ok(self.merge_base(fetched, head)? != Some(fetched));
        }

        Ok(false)
    }

    fn try_is_fresh(&self) -> Result<bool, Cause> {
        Ok(!self.repo.is_dirty()?)
    }

    fn try_force_update(&self) -> Result<(), Cause> {
        self.checkout(self.fetched()?, Checkout::Force)
    }

    fn try_update(&self, scope: &Scope) -> Result<bool, Cause> {
        let fetched = self.fetched()?;
        let head = self.repo.head_id()?.detach();

        if head == fetched {
            return Ok(false);
        }

        let base = self.merge_base(head, fetched)?;

        if base == Some(fetched) {
            return Ok(false);
        }

        if base != Some(head) {
            scope
                .warning(format_args!(
                    "{}: local branch has diverged from `origin`, not updating",
                    self.path.display()
                ))
                .hint("use --force to reset it to the remote");
            return Ok(false);
        }

        self.checkout(fetched, Checkout::Safe)?;
        Ok(true)
    }

    fn try_changes(&self) -> Result<Vec<String>, Cause> {
        Ok(self
            .modified_paths(UntrackedFiles::Files)?
            .into_iter()
            .map(|path| path.to_string())
            .collect())
    }

    fn try_commit(&self, paths: &[&str], message: &str) -> Result<(), Cause> {
        let workdir = self.repo.workdir().context(Message::MissingWorktree)?;
        let parent = self.repo.head()?.id().map(|id| id.detach());

        let tree = match parent {
            Some(id) => self.repo.find_commit(id)?.tree_id()?.detach(),
            None => ObjectId::empty_tree(self.repo.object_hash()),
        };

        let mut editor = self.repo.edit_tree(tree)?;
        let mut stored = Vec::with_capacity(paths.len());

        let index = self.repo.index_or_empty()?;
        let mut store = Store::new(&self.repo, &index)?;

        for &path in paths {
            let file = store.add(workdir, path.into())?;

            let mode = file
                .mode
                .to_tree_entry_mode()
                .with_context(|| Message::IllegalPath(path.to_owned()))?;

            editor.upsert(path, mode.kind(), file.id)?;
            stored.push((path, file));
        }

        let tree = editor.write()?.detach();

        // The committer falls back to a made up identity for reflogs, which
        // the commit must not get.
        let author = self.repo.author().context(Message::MissingAuthor)??;
        let committer = self.repo.committer().context(Message::MissingAuthor)??;

        self.repo
            .commit_as(committer, author, "HEAD", message, tree, parent)?;

        // Record the committed files in the index, so that they are not seen
        // as changed.
        let mut index = self.repo.index_or_empty()?.as_ref().clone();

        for (path, file) in stored {
            match index.entry_index_by_path(path.into()) {
                Ok(n) => {
                    let entry = index
                        .entries_mut()
                        .get_mut(n)
                        .context(Message::IllegalPath(path.to_owned()))?;
                    entry.id = file.id;
                    entry.mode = file.mode;
                    entry.stat = file.stat;
                }
                Err(_) => {
                    index.dangerously_push_entry(
                        file.stat,
                        file.id,
                        Flags::empty(),
                        file.mode,
                        path.into(),
                    );
                    index.sort_entries();
                }
            }
        }

        index.write(Default::default(), Default::default())?;
        Ok(())
    }

    fn try_fetch_upstream(&self) -> Result<super::Upstream, Cause> {
        let head = self.repo.head_name()?.context(Message::DetachedHead)?;

        let no_upstream = || Message::MissingUpstream(head.shorten().to_string());

        let merge = self
            .repo
            .branch_remote_ref_name(head.as_ref(), Direction::Fetch)
            .with_context(no_upstream)??;

        let remote = self
            .repo
            .branch_remote_name(head.shorten(), Direction::Fetch)
            .with_context(no_upstream)?;

        let remote = self.repo.find_remote(remote.as_bstr())?;

        let tracking = self
            .repo
            .branch_remote_tracking_ref_name(head.as_ref(), Direction::Fetch)
            .transpose()?;

        let refspec = match &tracking {
            Some(tracking) => format!("+{}:{}", merge.as_bstr(), tracking.as_bstr()),
            None => merge.as_bstr().to_string(),
        };

        let fetched = self.fetch(remote, refspec.as_str().into())?;

        Ok(match tracking {
            Some(tracking) => super::Upstream {
                onto: tracking.as_bstr().to_string(),
                tracking: true,
            },
            None => super::Upstream {
                onto: fetched.to_string(),
                tracking: false,
            },
        })
    }

    fn try_divergence(&self) -> Result<super::Divergence, Cause> {
        let head = self.repo.head_id()?.detach();
        let fetched = self.fetched()?;

        let base = if head == fetched {
            Some(head)
        } else {
            self.merge_base(head, fetched)?
        };

        Ok(super::Divergence {
            head: head.to_string(),
            ahead: base != Some(head),
            behind: base != Some(fetched),
        })
    }
}

impl super::Git for Gix {
    fn path(&self) -> &Path {
        &self.path
    }

    fn needs_update(&self, scope: &Scope) -> Result<bool> {
        self.try_needs_update(scope)
            .with_context(|| Message::CheckingRepository(self.path.clone()))
    }

    fn is_fresh(&self) -> Result<bool> {
        self.try_is_fresh()
            .with_context(|| Message::ReadingStatus(self.path.clone()))
    }

    fn force_update(&self) -> Result<()> {
        self.try_force_update()
            .with_context(|| Message::UpdatingRepository(self.path.clone()))
    }

    fn update(&self, scope: &Scope) -> Result<bool> {
        self.try_update(scope)
            .with_context(|| Message::UpdatingRepository(self.path.clone()))
    }

    fn changes(&self) -> Result<Vec<String>> {
        self.try_changes()
            .with_context(|| Message::CheckingChanges(self.path.clone()))
    }

    fn commit(&self, paths: &[&str], message: &str) -> Result<()> {
        self.try_commit(paths, message)
            .with_context(|| Message::Committing {
                paths: paths.join(", "),
                repo: self.path.clone(),
            })
    }

    fn fetch_upstream(&self) -> Result<super::Upstream> {
        self.try_fetch_upstream()
            .with_context(|| Message::FetchingUpstream(self.path.clone()))
    }

    fn divergence(&self) -> Result<super::Divergence> {
        self.try_divergence()
            .with_context(|| Message::ComparingUpstream(self.path.clone()))
    }
}

/// A file of the working tree which was written to the object database.
struct Stored {
    id: ObjectId,
    mode: Mode,
    stat: Stat,
}

/// Writes files of the working tree to the object database, the way `git add`
/// does.
struct Store<'repo> {
    repo: &'repo gix::Repository,
    index: &'repo gix::index::State,
    /// What the file system can represent.
    symlinks: bool,
    executable_bits: bool,
    attributes: gix::AttributeStack<'repo>,
    filters: filter::Pipeline,
}

impl<'repo> Store<'repo> {
    fn new(repo: &'repo gix::Repository, index: &'repo gix::index::State) -> Result<Self, Cause> {
        let mut options = gix::filter::Pipeline::options(repo)?;

        // The contents are otherwise passed on unfiltered when a driver fails.
        for driver in &mut options.drivers {
            driver.required = true;
        }

        let source = gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping;
        let fs = repo.filesystem_options()?;

        Ok(Self {
            repo,
            index,
            symlinks: fs.symlink,
            executable_bits: fs.executable_bit,
            attributes: repo.attributes_only(index, source)?,
            filters: filter::Pipeline::new(repo.command_context()?, repo.object_hash(), options),
        })
    }

    fn add(&mut self, workdir: &Path, path: &BStr) -> Result<Stored, Cause> {
        let file = worktree_path(workdir, path)?;

        // Taken before the contents are read, so that a later change is seen.
        let metadata = Metadata::from_path_no_follow(&file)?;

        if !metadata.is_file() && !metadata.is_symlink() {
            return Err(Error::from(Message::NotAFile(file)).into());
        }

        // What the file system can't represent is only known by the index.
        let tracked = self.index.entry_by_path(path).map(|entry| entry.mode);
        let mode = tracked.unwrap_or(Mode::FILE);

        let mode = mode
            .change_to_match_fs(&metadata, self.symlinks, self.executable_bits)
            .map_or(mode, |change| change.apply(mode));

        let id = if metadata.is_symlink() {
            let target = std::fs::read_link(&file)?;
            let target = gix::path::into_bstr(target)?;
            self.repo.write_blob(target.as_ref())?.detach()
        } else if mode == Mode::SYMLINK {
            self.repo.write_blob(std::fs::read(&file)?)?.detach()
        } else {
            self.filter(&file, path)?
        };

        Ok(Stored {
            id,
            mode,
            stat: Stat::from_fs(&metadata)?,
        })
    }

    /// Write the contents of `file` as filtered by the attributes of `path`.
    fn filter(&mut self, file: &Path, path: &BStr) -> Result<ObjectId, Cause> {
        self.require_driver(path)?;

        let relative = gix::path::from_bstr(path)?;
        let attributes = self.attributes.at_entry(path, Some(Mode::FILE))?;
        let (repo, index) = (self.repo, self.index);

        let filtered = self.filters.convert_to_git(
            std::fs::File::open(file)?,
            &relative,
            &mut |_, out| {
                attributes.matching_attributes(out);
            },
            &mut |buf| {
                let Some(entry) = index.entry_by_path(path) else {
                    return Ok(None);
                };

                Ok(repo.objects.try_find(&entry.id, buf)?.map(|_| ()))
            },
        )?;

        use filter::pipeline::convert::ToGitOutcome;

        let id = match filtered {
            ToGitOutcome::Unchanged(file) => repo.write_blob_stream(file)?,
            ToGitOutcome::Buffer(contents) => repo.write_blob(contents)?,
            ToGitOutcome::Process(output) => repo.write_blob_stream(output)?,
        };

        Ok(id.detach())
    }

    /// Fail if `path` has a `filter` which would not be run.
    ///
    /// Git takes that as having no filter, but it might be there to encrypt
    /// the contents.
    fn require_driver(&mut self, path: &BStr) -> Result<(), Cause> {
        let mut matches = self.attributes.selected_attribute_matches(["filter"]);

        self.attributes
            .at_entry(path, Some(Mode::FILE))?
            .matching_attributes(&mut matches);

        let name = matches
            .iter_selected()
            .find_map(|m| match m.assignment.state {
                StateRef::Value(name) => Some(name.as_bstr().to_owned()),
                _ => None,
            });

        let Some(name) = name else {
            return Ok(());
        };

        let drivers = &self.filters.options_mut().drivers;

        let runs = match drivers.iter().find(|driver| driver.name == name).cloned() {
            Some(driver) if driver.process.is_some() => {
                let process = self.filters.driver_state_mut().maybe_launch_process(
                    &driver,
                    filter::driver::Operation::Clean,
                    path,
                )?;

                match process {
                    Some(filter::driver::Process::MultiFile { client, .. }) => {
                        client.capabilities().contains("clean")
                    }
                    _ => false,
                }
            }
            Some(driver) => driver.clean.is_some(),
            None => false,
        };

        if !runs {
            return Err(format!(
                "`{path}` has the filter `{name}`, but git is not configured to clean files with it"
            )
            .into());
        }

        Ok(())
    }
}

/// The object and mode of every path in an index.
fn entries(index: &gix::index::State) -> HashMap<BString, (ObjectId, Mode)> {
    index
        .entries()
        .iter()
        .map(|e| (e.path(index).to_owned(), (e.id, e.mode)))
        .collect()
}

fn checkout_errors(outcome: &gix::worktree::state::checkout::Outcome) -> Result<(), Cause> {
    let failed = |path: &BString, reason: String| {
        let path = path.to_string();
        Err(Error::from(Message::CheckingOut { path, reason }).into())
    };

    if let Some(error) = outcome.errors.first() {
        return failed(&error.path, error.error.to_string());
    }

    if let Some(collision) = outcome.collisions.first() {
        return failed(&collision.path, collision.error_kind.to_string());
    }

    Ok(())
}

fn worktree_path(workdir: &Path, path: &BStr) -> Result<PathBuf, Cause> {
    let path = path
        .to_path()
        .map_err(|_| Error::from(Message::IllegalPath(path.to_string())))?;
    Ok(workdir.join(path))
}

fn exists(workdir: &Path, path: &BStr) -> Result<bool, Cause> {
    match worktree_path(workdir, path)?.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Remove a file and any directories left empty by it.
fn remove_file(workdir: &Path, path: &BStr) -> Result<(), Cause> {
    let path = worktree_path(workdir, path)?;

    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(e)
                .with_context(|| Message::Removing(path.clone()))
                .map_err(Cause::from);
        }
    }

    let mut parent = path.parent();

    while let Some(dir) = parent {
        if dir == workdir || std::fs::remove_dir(dir).is_err() {
            break;
        }

        parent = dir.parent();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::GitSystem as _;
    use super::*;
    use fanfare::testing::Recorder;
    use gix::object::tree::EntryKind;

    /// A bare repository standing in for `origin`.
    struct Remote {
        repo: gix::Repository,
    }

    impl Remote {
        fn new(dir: &Path) -> Self {
            Self {
                repo: gix::init_bare(dir).unwrap(),
            }
        }

        fn url(&self) -> String {
            self.repo.git_dir().to_str().unwrap().to_owned()
        }

        /// Commit on top of the current branch, writing `files` and removing
        /// `removed`.
        fn commit(&self, files: &[(&str, &str)], removed: &[&str]) -> ObjectId {
            commit(&self.repo, files, removed)
        }
    }

    fn commit(repo: &gix::Repository, files: &[(&str, &str)], removed: &[&str]) -> ObjectId {
        let parent = repo.head_id().ok().map(|id| id.detach());

        let tree = match parent {
            Some(id) => repo.find_commit(id).unwrap().tree_id().unwrap().detach(),
            None => ObjectId::empty_tree(repo.object_hash()),
        };

        let mut editor = repo.edit_tree(tree).unwrap();

        for (path, content) in files {
            let blob = repo.write_blob(content.as_bytes()).unwrap();
            editor.upsert(*path, EntryKind::Blob, blob).unwrap();
        }

        for path in removed {
            editor.remove(*path).unwrap();
        }

        let tree = editor.write().unwrap();

        let signature = gix::actor::Signature {
            name: "test".into(),
            email: "test@example.com".into(),
            time: gix::date::Time::new(1_700_000_000, 0),
        };

        let mut time = gix::date::parse::TimeBuf::default();
        let signature = signature.to_ref(&mut time);

        repo.commit_as(signature, signature, "HEAD", "commit", tree, parent)
            .unwrap()
            .detach()
    }

    fn head(path: &Path) -> ObjectId {
        gix::open(path).unwrap().head_id().unwrap().detach()
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn clone_checks_out_head() {
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::new(&dir.path().join("remote"));
        let first = remote.commit(&[("a.txt", "a"), ("dir/b.txt", "b")], &[]);

        let local = dir.path().join("local");
        let git = GitSystem::new().clone(&remote.url(), &local).unwrap();

        assert_eq!(head(&local), first);
        assert_eq!(read(&local.join("a.txt")), "a");
        assert_eq!(read(&local.join("dir/b.txt")), "b");
        assert!(git.is_fresh().unwrap());
    }

    #[test]
    fn up_to_date() {
        let scope = Recorder::new();
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::new(&dir.path().join("remote"));
        remote.commit(&[("a.txt", "a")], &[]);

        let local = dir.path().join("local");
        GitSystem::new().clone(&remote.url(), &local).unwrap();

        let git = GitSystem::new().open(&local).unwrap();
        assert!(!git.needs_update(&scope).unwrap());
        assert!(!git.update(&scope).unwrap());
    }

    #[test]
    fn fast_forward() {
        let scope = Recorder::new();
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::new(&dir.path().join("remote"));
        remote.commit(
            &[("a.txt", "a"), ("gone/c.txt", "c"), ("same.txt", "s")],
            &[],
        );

        let local = dir.path().join("local");
        GitSystem::new().clone(&remote.url(), &local).unwrap();

        // An unrelated local modification survives the update.
        std::fs::write(local.join("same.txt"), "local").unwrap();

        let second = remote.commit(&[("a.txt", "a2"), ("new/b.txt", "b")], &["gone"]);

        let git = GitSystem::new().open(&local).unwrap();
        assert!(git.needs_update(&scope).unwrap());
        assert!(git.update(&scope).unwrap());

        assert_eq!(head(&local), second);
        assert_eq!(read(&local.join("a.txt")), "a2");
        assert_eq!(read(&local.join("new/b.txt")), "b");
        assert_eq!(read(&local.join("same.txt")), "local");
        assert!(!local.join("gone").exists());

        std::fs::write(local.join("same.txt"), "s").unwrap();
        let git = GitSystem::new().open(&local).unwrap();
        assert!(git.is_fresh().unwrap());
        assert!(!git.needs_update(&scope).unwrap());
    }

    #[test]
    fn update_refuses_to_overwrite_local_changes() {
        let scope = Recorder::new();
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::new(&dir.path().join("remote"));
        let first = remote.commit(&[("a.txt", "a")], &[]);

        let local = dir.path().join("local");
        GitSystem::new().clone(&remote.url(), &local).unwrap();
        std::fs::write(local.join("a.txt"), "local").unwrap();

        let second = remote.commit(&[("a.txt", "a2")], &[]);

        let git = GitSystem::new().open(&local).unwrap();
        assert!(!git.is_fresh().unwrap());
        assert!(git.needs_update(&scope).unwrap());
        assert!(git.update(&scope).is_err());
        assert_eq!(head(&local), first);
        assert_eq!(read(&local.join("a.txt")), "local");

        git.force_update().unwrap();
        assert_eq!(head(&local), second);
        assert_eq!(read(&local.join("a.txt")), "a2");
        assert!(git.is_fresh().unwrap());
    }

    #[test]
    fn local_commits_are_not_updated() {
        let scope = Recorder::new();
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::new(&dir.path().join("remote"));
        remote.commit(&[("a.txt", "a")], &[]);

        let local = dir.path().join("local");
        GitSystem::new().clone(&remote.url(), &local).unwrap();

        // Ahead of the remote.
        let ahead = commit(&gix::open(&local).unwrap(), &[], &[]);
        let git = GitSystem::new().open(&local).unwrap();
        assert!(!git.needs_update(&scope).unwrap());

        // Diverged from the remote.
        remote.commit(&[("b.txt", "b")], &[]);
        let git = GitSystem::new().open(&local).unwrap();
        assert!(git.needs_update(&scope).unwrap());
        assert!(!git.update(&scope).unwrap());
        assert_eq!(head(&local), ahead);

        let described = scope.end();
        let warnings = described.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].message().contains("diverged"));
        assert_eq!(
            warnings[0].hints(),
            ["use --force to reset it to the remote"]
        );
    }

    /// Give the repository at `path` an author.
    fn identity(path: &Path) {
        use std::io::Write as _;

        let mut config = std::fs::OpenOptions::new()
            .append(true)
            .open(path.join(".git/config"))
            .unwrap();

        config
            .write_all(b"[user]\n\tname = Test\n\temail = test@example.com\n")
            .unwrap();
    }

    #[test]
    fn commit_only_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::new(&dir.path().join("remote"));
        let first = remote.commit(&[("quickcfg.toml", "a"), ("other.txt", "o")], &[]);

        let local = dir.path().join("local");
        GitSystem::new().clone(&remote.url(), &local).unwrap();
        identity(&local);

        std::fs::write(local.join("quickcfg.toml"), "b").unwrap();
        std::fs::write(local.join("other.txt"), "changed").unwrap();
        std::fs::write(local.join("new.toml"), "n").unwrap();

        let git = GitSystem::new().open(&local).unwrap();
        git.commit(&["quickcfg.toml"], "Add ~/bin to PATH").unwrap();

        let repo = gix::open(&local).unwrap();
        let head = repo.head_commit().unwrap();
        assert_eq!(
            head.parent_ids().map(|id| id.detach()).collect::<Vec<_>>(),
            [first]
        );
        assert_eq!(head.message_raw().unwrap(), "Add ~/bin to PATH");
        assert_eq!(head.author().unwrap().name, "Test");

        let blob = |path: &str| {
            let tree = head.tree().unwrap();
            let entry = tree.lookup_entry_by_path(path).unwrap().unwrap();
            String::from_utf8(entry.object().unwrap().data.clone()).unwrap()
        };

        assert_eq!(blob("quickcfg.toml"), "b");
        assert_eq!(blob("other.txt"), "o");

        let mut changes = git.changes().unwrap();
        changes.sort();
        assert_eq!(changes, ["new.toml", "other.txt"]);

        // A file which was not tracked before.
        git.commit(&["new.toml"], "Add new.toml").unwrap();
        assert_eq!(git.changes().unwrap(), ["other.txt"]);

        let repo = gix::open(&local).unwrap();
        let tree = repo.head_commit().unwrap().tree().unwrap();
        assert!(tree.lookup_entry_by_path("new.toml").unwrap().is_some());
    }

    #[test]
    fn commit_several_paths() {
        let dir = tempfile::tempdir().unwrap();
        let remote = Remote::new(&dir.path().join("remote"));
        let first = remote.commit(&[("quickcfg.toml", "a"), ("other.txt", "o")], &[]);

        let local = dir.path().join("local");
        GitSystem::new().clone(&remote.url(), &local).unwrap();
        identity(&local);

        std::fs::create_dir(local.join("home")).unwrap();
        std::fs::write(local.join("quickcfg.toml"), "b").unwrap();
        std::fs::write(local.join("home/.bashrc"), "n").unwrap();
        std::fs::write(local.join("other.txt"), "changed").unwrap();

        let git = GitSystem::new().open(&local).unwrap();
        git.commit(&["home/.bashrc", "quickcfg.toml"], "Edit")
            .unwrap();

        let repo = gix::open(&local).unwrap();
        let head = repo.head_commit().unwrap();
        assert_eq!(
            head.parent_ids().map(|id| id.detach()).collect::<Vec<_>>(),
            [first]
        );

        let blob = |path: &str| {
            let tree = head.tree().unwrap();
            let entry = tree.lookup_entry_by_path(path).unwrap().unwrap();
            String::from_utf8(entry.object().unwrap().data.clone()).unwrap()
        };

        assert_eq!(blob("quickcfg.toml"), "b");
        assert_eq!(blob("home/.bashrc"), "n");
        assert_eq!(blob("other.txt"), "o");
        assert_eq!(git.changes().unwrap(), ["other.txt"]);
    }

    /// A clone, with an author, of a repository with `files`.
    fn cloned(dir: &Path, files: &[(&str, &str)]) -> (PathBuf, Box<dyn super::super::Git>) {
        let remote = Remote::new(&dir.join("remote"));
        remote.commit(files, &[]);

        let local = dir.join("local");
        GitSystem::new().clone(&remote.url(), &local).unwrap();
        identity(&local);

        let git = GitSystem::new().open(&local).unwrap();
        (local, git)
    }

    /// The mode and contents of `path` in the commit at `HEAD`.
    fn committed(local: &Path, path: &str) -> (EntryKind, String) {
        let repo = gix::open(local).unwrap();
        let tree = repo.head_commit().unwrap().tree().unwrap();
        let entry = tree.lookup_entry_by_path(path).unwrap().unwrap();
        let data = entry.object().unwrap().data.clone();
        (entry.mode().kind(), String::from_utf8(data).unwrap())
    }

    fn configure(local: &Path, config: &str) {
        let path = local.join(".git/config");
        let config = read(&path) + config;
        std::fs::write(path, config).unwrap();
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn commit_keeps_the_mode() {
        let dir = tempfile::tempdir().unwrap();
        let (local, git) = cloned(dir.path(), &[("plain", "a"), ("tool", "a")]);

        set_mode(&local.join("tool"), 0o755);
        std::fs::write(local.join("new-tool"), "n").unwrap();
        set_mode(&local.join("new-tool"), 0o755);
        std::os::unix::fs::symlink("tool", local.join("link")).unwrap();
        git.commit(&["tool", "new-tool", "link"], "Add").unwrap();

        assert_eq!(
            committed(&local, "tool"),
            (EntryKind::BlobExecutable, "a".into())
        );
        assert_eq!(
            committed(&local, "new-tool"),
            (EntryKind::BlobExecutable, "n".into())
        );
        assert_eq!(committed(&local, "link"), (EntryKind::Link, "tool".into()));
        assert!(git.changes().unwrap().is_empty());

        // Once tracked, the mode stays through an edit.
        std::fs::write(local.join("tool"), "b").unwrap();
        std::fs::write(local.join("plain"), "b").unwrap();
        git.commit(&["plain", "tool"], "Edit").unwrap();

        assert_eq!(committed(&local, "plain"), (EntryKind::Blob, "b".into()));
        assert_eq!(
            committed(&local, "tool"),
            (EntryKind::BlobExecutable, "b".into())
        );
        assert!(git.changes().unwrap().is_empty());
    }

    /// Where the file system doesn't have executable bits, only the index knows
    /// about them.
    #[test]
    #[cfg(unix)]
    fn commit_keeps_the_mode_without_executable_bits() {
        let dir = tempfile::tempdir().unwrap();
        let (local, git) = cloned(dir.path(), &[("tool", "a")]);
        set_mode(&local.join("tool"), 0o755);
        git.commit(&["tool"], "Add").unwrap();

        configure(&local, "[core]\n\tfilemode = false\n");
        set_mode(&local.join("tool"), 0o644);
        std::fs::write(local.join("tool"), "b").unwrap();

        let git = GitSystem::new().open(&local).unwrap();
        git.commit(&["tool"], "Edit").unwrap();

        assert_eq!(
            committed(&local, "tool"),
            (EntryKind::BlobExecutable, "b".into())
        );
        assert!(git.changes().unwrap().is_empty());
    }

    #[test]
    fn commit_normalizes_line_endings() {
        let dir = tempfile::tempdir().unwrap();
        let (local, git) = cloned(
            dir.path(),
            &[(".gitattributes", "*.txt eol=crlf\n"), ("a.txt", "a\n")],
        );

        assert_eq!(read(&local.join("a.txt")), "a\r\n");
        std::fs::write(local.join("a.txt"), "a\r\nb\r\n").unwrap();
        std::fs::write(local.join("new.txt"), "n\r\n").unwrap();
        std::fs::write(local.join("other"), "o\r\n").unwrap();
        git.commit(&["a.txt", "other", "new.txt"], "Edit").unwrap();

        assert_eq!(committed(&local, "a.txt").1, "a\nb\n");
        assert_eq!(committed(&local, "new.txt").1, "n\n");
        assert_eq!(committed(&local, "other").1, "o\r\n");
        assert!(git.changes().unwrap().is_empty());
    }

    #[test]
    fn commit_normalizes_line_endings_with_autocrlf() {
        let dir = tempfile::tempdir().unwrap();
        let (local, _) = cloned(dir.path(), &[("a.txt", "a\n"), ("crlf.txt", "a\r\n")]);
        configure(&local, "[core]\n\tautocrlf = true\n");

        std::fs::write(local.join("a.txt"), "b\r\n").unwrap();
        std::fs::write(local.join("crlf.txt"), "b\r\n").unwrap();

        let git = GitSystem::new().open(&local).unwrap();
        git.commit(&["a.txt", "crlf.txt"], "Edit").unwrap();

        assert_eq!(committed(&local, "a.txt").1, "b\n");
        // Like git, leave a file alone which was committed with CRLF.
        assert_eq!(committed(&local, "crlf.txt").1, "b\r\n");
        assert!(git.changes().unwrap().is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn commit_runs_the_filter() {
        let dir = tempfile::tempdir().unwrap();
        let (local, _) = cloned(
            dir.path(),
            &[(".gitattributes", "secret filter=crypt\n"), ("plain", "")],
        );
        configure(&local, "[filter \"crypt\"]\n\tclean = base64\n");
        std::fs::write(local.join("secret"), "hunter2").unwrap();
        std::fs::write(local.join("plain"), "p").unwrap();

        let git = GitSystem::new().open(&local).unwrap();
        git.commit(&["secret", "plain"], "Edit").unwrap();

        assert_eq!(committed(&local, "secret").1, "aHVudGVyMg==\n");
        assert_eq!(committed(&local, "plain").1, "p");
        assert!(git.changes().unwrap().is_empty());
    }

    /// The contents may be secret, so they are never committed unfiltered.
    #[test]
    fn commit_refuses_without_the_filter() {
        let missing = "quickcfg-test-no-such-filter";

        let mut configs = vec![
            // Not configured at all.
            String::new(),
            "[filter \"crypt\"]\n\tsmudge = cat\n".to_owned(),
            format!("[filter \"crypt\"]\n\tclean = {missing}\n"),
            format!("[filter \"crypt\"]\n\tprocess = {missing}\n"),
        ];

        if cfg!(unix) {
            configs.push("[filter \"crypt\"]\n\tclean = false\n".to_owned());
            configs.push("[filter \"crypt\"]\n\tclean = false\n\trequired = false\n".to_owned());
            configs.push("[filter \"crypt\"]\n\tprocess = false\n".to_owned());
        }

        for config in configs {
            let dir = tempfile::tempdir().unwrap();
            let (local, _) = cloned(
                dir.path(),
                &[(".gitattributes", "secret filter=crypt\n"), ("plain", "")],
            );
            configure(&local, &config);
            std::fs::write(local.join("secret"), "hunter2").unwrap();
            std::fs::write(local.join("plain"), "p").unwrap();

            let before = head(&local);
            let git = GitSystem::new().open(&local).unwrap();
            assert!(
                git.commit(&["plain", "secret"], "Edit").is_err(),
                "{config}"
            );
            assert_eq!(head(&local), before, "{config}");

            let repo = gix::open(&local).unwrap();
            let blob =
                gix::objs::compute_hash(repo.object_hash(), gix::objs::Kind::Blob, b"hunter2")
                    .unwrap();
            assert!(!repo.has_object(blob), "{config}");
        }
    }

    #[test]
    fn no_origin() {
        let scope = Recorder::new();
        let dir = tempfile::tempdir().unwrap();
        let repo = gix::init(dir.path()).unwrap();
        commit(&repo, &[("a.txt", "a")], &[]);

        let git = GitSystem::new().open(dir.path()).unwrap();
        assert!(!git.needs_update(&scope).unwrap());

        let described = scope.end();
        let warnings = described.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].message().contains("no `origin` remote"));
    }
}
