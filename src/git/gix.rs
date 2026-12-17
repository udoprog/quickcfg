//! Git integration using gitoxide.

use crate::error::{Cause, Error, Message, Result};
use because::Context as _;
use fanfare::Scope;
use gix::ObjectId;
use gix::bstr::{BStr, BString, ByteSlice};
use gix::index::entry::{Flags, Mode};
use gix::object::tree::EntryKind;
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
        let mut blobs = Vec::with_capacity(paths.len());

        for &path in paths {
            let file = worktree_path(workdir, path.into())?;
            let blob = self.repo.write_blob(std::fs::read(&file)?)?.detach();
            editor.upsert(path, EntryKind::Blob, blob)?;
            blobs.push((path, file, blob));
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

        for (path, file, blob) in blobs {
            let metadata = gix::index::fs::Metadata::from_path_no_follow(&file)?;
            let stat = gix::index::entry::Stat::from_fs(&metadata)?;

            match index.entry_index_by_path(path.into()) {
                Ok(n) => {
                    let entry = index
                        .entries_mut()
                        .get_mut(n)
                        .context(Message::IllegalPath(path.to_owned()))?;
                    entry.id = blob;
                    entry.stat = stat;
                }
                Err(_) => {
                    index.dangerously_push_entry(
                        stat,
                        blob,
                        Flags::empty(),
                        Mode::FILE,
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
