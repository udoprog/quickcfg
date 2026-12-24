use super::{Apply, report_failures, run};
use crate::error::{Error, Message, Result};
use crate::git::{Divergence, Git, GitSystem, Upstream};
use crate::testing::{FakeHttp, native, printed};
use crate::{Db, Dirs, DiskState, Opts, Timestamp, packages};
use because::Context as _;
use clap::Parser;
use fanfare::Scope;
use fanfare::testing::{Described, Outcome, Recorder};
use std::fmt;
use std::io;
use std::mem;
use std::path::{Path, PathBuf};
use std::slice;
use std::sync::{Arc, Mutex};
use terrarium::Memory;

const DAY: u64 = 24 * 60 * 60;

/// Copies `home` into the home directory.
const HOME: &str = "hierarchy = []\n\n[[systems]]\ntype = \"copy-dir\"\nfrom = \"home\"\n\
                    to = \"qc://home\"\n";

/// Copies `linux` as well.
const HOME_AND_LINUX: &str = "hierarchy = []\n\n[[systems]]\ntype = \"copy-dir\"\n\
                              from = \"home\"\nto = \"qc://home\"\n\n[[systems]]\n\
                              type = \"copy-dir\"\nfrom = \"linux\"\nto = \"qc://home\"\n";

/// What goes wrong with the configuration repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fail {
    /// It is not a repository.
    Open,
    /// Fetching from `origin`.
    Fetch,
    /// Local changes are in the way of the update.
    Update,
}

/// What `origin` has for the configuration repository.
#[derive(Default)]
struct Origin {
    /// Files of a commit which has not been pulled, `None` if it removes them.
    update: Option<Vec<(&'static str, Option<&'static str>)>>,
    /// How many times it was checked, whether or not that failed.
    checks: usize,
    fail: Option<Fail>,
    /// The local branches have commits which `origin` does not.
    diverged: bool,
    /// The repositories which were reset.
    resets: Vec<PathBuf>,
}

/// The configuration repository, whose files are on a filesystem in memory, or
/// the checkout of a `git-sync` system, which `origin` always has commits for.
#[derive(Clone)]
struct Repo {
    fs: Memory,
    root: PathBuf,
    /// The path it was opened at.
    path: PathBuf,
    origin: Arc<Mutex<Origin>>,
}

impl Repo {
    /// Move to the commit `origin` has.
    fn pull(&self) -> bool {
        let Some(files) = self.origin.lock().unwrap().update.take() else {
            return false;
        };

        for (name, content) in files {
            let path = self.root.join(native(name));

            match content {
                Some(content) => self.fs.put(&path, content.as_bytes()).unwrap(),
                None => self.fs.remove_file(&path).unwrap(),
            }
        }

        true
    }
}

impl fmt::Debug for Repo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Repo").field("root", &self.root).finish()
    }
}

impl GitSystem for Repo {
    fn clone(&self, _: &str, _: &Path) -> Result<Box<dyn Git>> {
        unimplemented!()
    }

    fn open(&self, path: &Path) -> Result<Box<dyn Git>> {
        let repo = Repo {
            path: path.to_owned(),
            ..Clone::clone(self)
        };

        if path != self.root {
            return Ok(Box::new(repo));
        }

        let mut origin = self.origin.lock().unwrap();
        origin.checks += 1;

        if origin.fail == Some(Fail::Open) {
            return Err(Message::OpeningRepository(path.to_owned()).into());
        }

        Ok(Box::new(repo))
    }
}

impl Git for Repo {
    fn path(&self) -> &Path {
        &self.path
    }

    fn needs_update(&self, _: &Scope) -> Result<bool> {
        if self.path != self.root {
            return Ok(true);
        }

        let origin = self.origin.lock().unwrap();

        if origin.fail == Some(Fail::Fetch) {
            return Err(Message::CheckingRepository(self.root.clone()).into());
        }

        Ok(origin.update.is_some())
    }

    fn is_fresh(&self) -> Result<bool> {
        unimplemented!()
    }

    fn force_update(&self) -> Result<()> {
        let path = self.path.clone();
        self.origin.lock().unwrap().resets.push(path);

        if self.path == self.root {
            self.pull();
        }

        Ok(())
    }

    fn update(&self, _: &Scope) -> Result<bool> {
        let origin = self.origin.lock().unwrap();

        if origin.fail == Some(Fail::Update) {
            return Err(Message::LocalChanges("home/a".to_owned()).into());
        }

        if origin.diverged {
            return Ok(false);
        }

        drop(origin);
        Ok(self.path == self.root && self.pull())
    }

    fn changes(&self) -> Result<Vec<String>> {
        unimplemented!()
    }

    fn commit(&self, _: &[&str], _: &str) -> Result<()> {
        unimplemented!()
    }

    fn fetch_upstream(&self) -> Result<Upstream> {
        unimplemented!()
    }

    fn divergence(&self) -> Result<Divergence> {
        unimplemented!()
    }
}

/// A configuration repository on a filesystem in memory, with the state
/// database in memory beside it.
struct Fixture {
    repo: Repo,
    user: PathBuf,
    db: Db,
}

impl Fixture {
    /// A repository with the given `quickcfg.toml`, and `home/a` and `home/b`.
    fn new(config: &str) -> Self {
        let fs = Memory::new();
        let cwd = fs.current_dir().unwrap();
        let user = cwd.join("user");
        fs.create_dir_all(&user).unwrap();

        let fixture = Self {
            repo: Repo {
                fs,
                root: cwd.join("qc"),
                path: cwd.join("qc"),
                origin: Arc::default(),
            },
            user,
            db: Db::memory(),
        };

        fixture.write("quickcfg.toml", config);
        fixture.write("home/a", "a\n");
        fixture.write("home/b", "b\n");
        fixture
    }

    /// Write a file in the configuration root.
    fn write(&self, name: &str, content: &str) {
        let path = self.repo.root.join(native(name));
        self.repo.fs.put(path, content.as_bytes()).unwrap();
    }

    /// Commit to `origin`, removing files without contents.
    fn publish(&self, files: &[(&'static str, Option<&'static str>)]) {
        self.repo.origin.lock().unwrap().update = Some(files.to_vec());
    }

    /// Make every update from now on fail, or none.
    fn fail(&self, fail: Option<Fail>) {
        self.repo.origin.lock().unwrap().fail = fail;
    }

    /// The repositories which were reset, once each.
    fn resets(&self) -> Vec<PathBuf> {
        mem::take(&mut self.repo.origin.lock().unwrap().resets)
    }

    /// How many times `origin` was checked.
    fn checks(&self) -> usize {
        self.repo.origin.lock().unwrap().checks
    }

    /// The names of what is in the home directory.
    fn user(&self) -> Vec<String> {
        let mut names = self
            .repo
            .fs
            .read_dir(&self.user)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_str().unwrap().to_owned())
            .collect::<Vec<_>>();

        names.sort();
        names
    }

    /// Run `qc`, returning what it reported and the error it failed with.
    fn run(&self, args: &[&str]) -> (Described, Result<(), String>) {
        self.run_at(0, args)
    }

    /// Run `qc` with the clock the given number of days ahead.
    fn run_at(&self, days: u64, args: &[&str]) -> (Described, Result<(), String>) {
        let args = ["qc", "--non-interactive"].iter().chain(args);
        let opts = Opts::try_parse_from(args).unwrap();
        let recorder = Recorder::new();

        let dirs = Dirs {
            bin: None,
            data: self.user.join(native(".local/share")),
            cache: self.user.join(".cache"),
            config: self.user.join(".config"),
            home: self.user.clone(),
        };

        let now = Timestamp::now().as_millis().unwrap() + days * DAY * 1000;

        let result = run(Apply {
            fs: &self.repo.fs.clone().into(),
            root: &self.repo.root,
            dirs: Some(&dirs),
            db: &self.db,
            global_excludes: false,
            now: Timestamp::from_millis(now).unwrap(),
            opts: &opts,
            git_system: &self.repo,
            http: &FakeHttp::default(),
            packages: &|_, _| Ok(<packages::Provider as Default>::default()),
            scope: &recorder,
        });

        (recorder.end(), result.map_err(|e| format!("{e:#}")))
    }

    /// Run `qc`, which must succeed.
    fn ok(&self, args: &[&str]) -> Described {
        let (described, result) = self.run(args);
        result.unwrap();
        described
    }

    /// Run `qc`, which must fail.
    fn fails(&self, args: &[&str]) -> String {
        self.run(args).1.unwrap_err()
    }
}

#[test]
fn a_pulled_configuration_is_the_one_applied() {
    for args in [&[][..], &["--updates-only"]] {
        let f = Fixture::new(HOME);
        f.ok(&[]);
        assert_eq!(f.user(), ["a", "b"]);

        f.publish(&[
            ("quickcfg.toml", Some(HOME_AND_LINUX)),
            ("home/b", None),
            ("linux/b", Some("b\n")),
            ("linux/c", Some("c\n")),
        ]);

        f.run_at(4, args).1.unwrap();
        assert_eq!(f.user(), ["a", "b", "c"], "{args:?}");
    }
}

#[test]
fn updates_only_applies_nothing_without_an_update() {
    let f = Fixture::new(HOME);
    f.ok(&["--updates-only"]);
    assert_eq!(f.checks(), 1);
    assert!(f.user().is_empty());

    // The check is recorded, so that there is none until it is due again.
    f.ok(&["--updates-only"]);
    assert_eq!(f.checks(), 1);
    f.run_at(4, &["--updates-only"]).1.unwrap();
    assert_eq!(f.checks(), 2);
}

#[test]
fn an_update_which_was_not_applied_is_not_skipped() {
    let f = Fixture::new(HOME);
    f.publish(&[("quickcfg.toml", Some("broken"))]);

    let error = f.fails(&["--updates-only"]);
    assert!(error.contains("quickcfg.toml"), "{error}");
    assert!(f.user().is_empty());

    // It is not forgotten, though there is nothing new to pull.
    let error = f.fails(&["--updates-only"]);
    assert!(error.contains("quickcfg.toml"), "{error}");

    f.write("quickcfg.toml", HOME);
    f.ok(&["--updates-only"]);
    assert_eq!(f.user(), ["a", "b"]);

    // It is applied once.
    let checks = f.checks();
    f.write("home/c", "c\n");
    f.ok(&["--updates-only"]);
    f.run_at(4, &["--updates-only"]).1.unwrap();
    assert_eq!(f.user(), ["a", "b"]);
    assert_eq!(f.checks(), checks + 1);
}

#[test]
fn an_update_stopped_by_a_conflict_is_not_skipped() {
    let f = Fixture::new(HOME);
    f.repo.fs.put(f.user.join("c"), b"mine\n").unwrap();
    f.publish(&[("home/c", Some("c\n"))]);

    f.fails(&["--updates-only"]);
    f.fails(&["--updates-only"]);

    f.repo.fs.remove_file(f.user.join("c")).unwrap();
    f.ok(&["--updates-only"]);
    assert_eq!(f.user(), ["a", "b", "c"]);
}

#[test]
fn an_unreadable_configuration_is_fixed_by_an_update() {
    let f = Fixture::new(HOME);
    f.ok(&[]);
    assert_eq!(f.checks(), 1);

    // No check is due, but nothing can be applied without one.
    f.write("quickcfg.toml", "broken");
    f.publish(&[("quickcfg.toml", Some(HOME)), ("home/c", Some("c\n"))]);
    f.ok(&[]);
    assert_eq!(f.user(), ["a", "b", "c"]);

    // Without a fix it is still an error, after which it is checked again.
    f.write("quickcfg.toml", "broken");
    let checks = f.checks();

    for args in [&[][..], &["--updates-only"]] {
        let error = f.fails(args);
        assert!(error.contains("quickcfg.toml"), "{error}");
    }

    assert_eq!(f.checks(), checks + 2);
    assert_eq!(f.user(), ["a", "b", "c"]);

    // Planning never checks.
    f.fails(&["--plan"]);
    assert_eq!(f.checks(), checks + 2);
}

#[test]
fn a_check_in_the_future_is_due() {
    let f = Fixture::new(HOME);
    let later = Timestamp::now().as_millis().unwrap() + 30 * DAY * 1000;
    let mut state = DiskState::default();
    state.last_update.insert(
        super::CHECKED.to_owned(),
        Timestamp::from_millis(later).unwrap(),
    );
    f.db.save(&state).unwrap();

    f.ok(&[]);
    assert_eq!(f.user(), ["a", "b"]);
    assert_eq!(f.checks(), 1);

    // It is replaced by when it was checked.
    f.ok(&[]);
    assert_eq!(f.checks(), 1);
}

#[test]
fn a_missing_configuration_removes_nothing() {
    let f = Fixture::new(HOME);
    f.ok(&[]);

    let path = f.repo.root.join("quickcfg.toml");
    f.repo.fs.remove_file(&path).unwrap();

    for args in [&[][..], &["--plan"], &["--updates-only"]] {
        let error = f.fails(args);
        assert!(error.contains("missing configuration file"), "{error}");
        assert!(error.contains(path.to_str().unwrap()), "{error}");
        assert_eq!(f.user(), ["a", "b"], "{args:?}");
    }

    // An update can bring it back.
    f.publish(&[("quickcfg.toml", Some(HOME)), ("home/c", Some("c\n"))]);
    f.ok(&[]);
    assert_eq!(f.user(), ["a", "b", "c"]);

    // An empty one still removes what was written.
    f.write("quickcfg.toml", "hierarchy = []\nsystems = []\n");
    f.ok(&[]);
    assert!(f.user().is_empty());
}

#[test]
fn a_system_which_fails_removes_nothing() {
    let f = Fixture::new(HOME);
    f.ok(&[]);

    f.write("quickcfg.toml", &HOME.replace("qc://home", "qc://missing"));

    for args in [&[][..], &["--plan"], &["--force"]] {
        f.fails(args);
        assert_eq!(f.user(), ["a", "b"], "{args:?}");
    }
}

#[test]
fn a_failed_check_applies_what_is_there() {
    for fail in [Fail::Open, Fail::Fetch] {
        let f = Fixture::new(HOME);
        f.fail(Some(fail));

        let warned = |described: Described| {
            let out = printed(&described);
            assert!(out.contains("warning: not updating the config"), "{out}");
            assert!(out.contains(f.repo.root.to_str().unwrap()), "{out}");
        };

        warned(f.ok(&["--updates-only"]));
        assert!(f.user().is_empty(), "{fail:?}");

        warned(f.ok(&[]));
        assert_eq!(f.user(), ["a", "b"], "{fail:?}");

        // It is not recorded, so the next run checks again.
        assert_eq!(f.checks(), 2, "{fail:?}");
        f.fail(None);
        f.ok(&[]);
        f.ok(&[]);
        assert_eq!(f.checks(), 3, "{fail:?}");
    }
}

#[test]
fn an_update_pulled_earlier_is_applied_after_a_failed_check() {
    let f = Fixture::new(HOME);
    f.publish(&[("quickcfg.toml", Some("broken"))]);
    f.fails(&["--updates-only"]);

    f.write("quickcfg.toml", HOME);
    f.fail(Some(Fail::Fetch));
    f.ok(&["--updates-only"]);
    assert_eq!(f.user(), ["a", "b"]);

    // The failed check is still due.
    let checks = f.checks();
    f.ok(&["--updates-only"]);
    assert_eq!(f.checks(), checks + 1);
}

#[test]
fn a_refused_update_applies_nothing() {
    let f = Fixture::new(HOME);
    f.publish(&[("home/c", Some("c\n"))]);
    f.fail(Some(Fail::Update));

    for checks in 1..3 {
        let error = f.fails(&[]);
        assert!(error.contains("local changes"), "{error}");
        assert!(f.user().is_empty());
        assert_eq!(f.checks(), checks);
    }
}

#[test]
fn only_reset_repos_resets_repositories() {
    const CONFIG: &str = "hierarchy = []\n\n[[systems]]\ntype = \"copy-dir\"\n\
                          from = \"home\"\nto = \"qc://home\"\n\n[[systems]]\n\
                          type = \"git-sync\"\nid = \"repo\"\npath = \"qc://home/repo\"\n\
                          remote = \"https://example.com/repo.git\"\n";

    let f = Fixture::new(CONFIG);
    let checkout = f.user.join("repo");
    f.repo.fs.create_dir_all(&checkout).unwrap();
    f.repo.fs.put(f.user.join("a"), b"mine\n").unwrap();
    f.repo.origin.lock().unwrap().diverged = true;
    f.publish(&[("home/c", Some("c\n"))]);

    // Overwrites the file which was changed, and leaves the local commits.
    let error = f.fails(&[]);
    assert!(error.contains("--force"), "{error}");
    f.run_at(4, &["--force"]).1.unwrap();
    assert_eq!(f.user(), ["a", "b", "repo"]);
    assert_eq!(f.repo.fs.read_to_string(f.user.join("a")).unwrap(), "a\n");
    assert!(f.resets().is_empty());

    // Files changed outside of qc are left, and so nothing is applied.
    f.repo.fs.put(f.user.join("a"), b"mine\n").unwrap();
    f.publish(&[("home/a", Some("a2\n"))]);
    f.fails(&["--reset-repos"]);
    assert_eq!(
        f.repo.fs.read_to_string(f.user.join("a")).unwrap(),
        "mine\n"
    );
    assert_eq!(f.resets(), slice::from_ref(&f.repo.root));

    // Neither is due, but the hint to use it must not lead nowhere.
    f.repo.fs.put(f.user.join("a"), b"a2\n").unwrap();
    f.publish(&[("home/c", Some("c\n"))]);
    f.ok(&["--reset-repos"]);
    assert_eq!(f.user(), ["a", "b", "c", "repo"]);
    assert_eq!(f.resets(), [f.repo.root.clone(), checkout]);
}

#[test]
fn failures_are_steps_with_their_causes() {
    let recorder = Recorder::new();

    let failures = [
        (
            "a",
            Err::<(), _>(io::Error::other("busy"))
                .context(Message::Removing("/a".into()))
                .unwrap_err(),
        ),
        ("b", Error::from(Message::FailedUnits)),
    ];

    report_failures(&recorder, failures);
    let described = recorder.end();

    let a = described.task("a");
    assert_eq!(a.outcome(), Outcome::Failed);
    assert_eq!(a.error(), Some("removing /a"));
    assert_eq!(a.causes(), ["busy"]);

    let b = described.task("b");
    assert_eq!(b.outcome(), Outcome::Failed);
    assert_eq!(b.error(), Some("failed to run all units"));
    assert!(b.causes().is_empty());
}
