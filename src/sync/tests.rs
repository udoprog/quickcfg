use super::*;
use fanfare::Scope;
use fanfare::testing::{self, Recorder};
use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

fn git_stdout(dir: &Path, args: &[&str]) -> String {
    let mut command = git::command(dir);
    command.args(args);
    command.run_stdout().unwrap().trim_end().to_owned()
}

/// Keep the configuration of whoever runs the tests out of them.
fn configure(dir: &Path) {
    for (name, value) in [
        ("user.name", "test"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", "no-hooks"),
    ] {
        git_stdout(dir, &["config", name, value]);
    }
}

fn commit(dir: &Path, path: &str, content: &str) -> String {
    fs::write(dir.join(path), content).unwrap();
    git_stdout(dir, &["add", path]);
    git_stdout(dir, &["commit", "-q", "-m", path]);
    head(dir)
}

fn head(dir: &Path) -> String {
    git_stdout(dir, &["rev-parse", "HEAD"])
}

fn read(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap()
}

/// A bare `origin`, a repository publishing to it and the checkout under test.
struct Repos {
    remote: PathBuf,
    other: PathBuf,
    local: PathBuf,
    _dir: TempDir,
}

impl Repos {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let remote = dir.path().join("remote");
        let other = dir.path().join("other");
        let local = dir.path().join("local");

        git_stdout(
            dir.path(),
            &["init", "-q", "--bare", "-b", "main", "remote"],
        );
        git_stdout(dir.path(), &["init", "-q", "-b", "main", "other"]);
        configure(&other);
        // No line ending conversion, whatever `core.autocrlf` says.
        fs::write(other.join(".gitattributes"), "* -text\n").unwrap();
        git_stdout(&other, &["add", ".gitattributes"]);
        commit(&other, "a.txt", "a\n");

        let repos = Self {
            remote,
            other,
            local,
            _dir: dir,
        };

        repos.publish();

        let url = repos.remote.to_str().unwrap();
        git::setup().unwrap().clone(url, &repos.local).unwrap();
        configure(&repos.local);
        repos
    }

    /// Make `origin` match the publishing repository.
    fn publish(&self) {
        let other = self.other.to_str().unwrap();
        git_stdout(&self.remote, &["fetch", "-q", other, "+main:main"]);
    }

    /// Sync the checkout, returning the outcome and whether it pushed.
    fn sync(&self) -> (Result<Outcome>, bool) {
        self.sync_in(&Recorder::new())
    }

    /// Sync the checkout, reporting to `scope`.
    fn sync_in(&self, scope: &Scope) -> (Result<Outcome>, bool) {
        let git = git::setup().unwrap().open(&self.local).unwrap();
        let pulled = Cell::new(false);
        let pushed = Cell::new(false);

        let outcome = run(
            scope,
            &*git,
            || {
                pulled.set(true);
                Ok(())
            },
            |_, path| {
                assert_eq!(path, self.local);
                pushed.set(true);
                Ok(())
            },
        );

        assert_eq!(pulled.get(), outcome.is_ok());
        (outcome, pushed.get())
    }

    fn tracking(&self) -> String {
        git_stdout(&self.local, &["rev-parse", "refs/remotes/origin/main"])
    }

    fn assert_clean(&self) {
        assert_eq!(git_stdout(&self.local, &["status", "--porcelain"]), "");
        assert_eq!(
            git_stdout(&self.local, &["symbolic-ref", "HEAD"]),
            "refs/heads/main"
        );
    }
}

#[test]
fn up_to_date() {
    let repos = Repos::new();
    let (outcome, pushed) = repos.sync();
    let outcome = outcome.unwrap();

    assert!(!outcome.updated);
    assert!(!outcome.pushed);
    assert!(!pushed);
}

#[test]
fn refuses_uncommitted_changes() {
    let repos = Repos::new();
    let first = head(&repos.local);
    commit(&repos.other, "b.txt", "b\n");
    repos.publish();

    fs::write(repos.local.join("a.txt"), "changed\n").unwrap();
    fs::create_dir(repos.local.join("new")).unwrap();
    fs::write(repos.local.join("new/file.txt"), "new\n").unwrap();
    fs::create_dir(repos.local.join(".state")).unwrap();
    fs::write(repos.local.join(".state/qc.db"), "state").unwrap();

    let (outcome, pushed) = repos.sync();
    let error = outcome.unwrap_err().to_string();

    assert!(error.ends_with(":\n  a.txt\n  new/file.txt"), "{error}");
    assert!(!pushed);
    assert_eq!(head(&repos.local), first);
    assert_eq!(repos.tracking(), first);
}

#[test]
fn ignores_state_and_ignored_files() {
    let repos = Repos::new();
    fs::create_dir(repos.local.join(".state")).unwrap();
    fs::write(repos.local.join(".state/qc.db"), "state").unwrap();
    fs::write(repos.local.join(".git/info/exclude"), "secrets.yml\n").unwrap();
    fs::write(repos.local.join("secrets.yml"), "secret").unwrap();

    repos.sync().0.unwrap();
}

#[test]
fn fast_forwards() {
    let repos = Repos::new();
    let second = commit(&repos.other, "b.txt", "b\n");
    repos.publish();

    let (outcome, pushed) = repos.sync();
    let outcome = outcome.unwrap();

    assert!(outcome.updated);
    assert!(!outcome.pushed);
    assert!(!pushed);
    assert_eq!(head(&repos.local), second);
    assert_eq!(repos.tracking(), second);
    assert_eq!(read(repos.local.join("b.txt")), "b\n");
    repos.assert_clean();
}

#[test]
fn pushes_local_commits() {
    let repos = Repos::new();
    let local = commit(&repos.local, "b.txt", "b\n");

    let (outcome, pushed) = repos.sync();
    let outcome = outcome.unwrap();

    assert!(!outcome.updated);
    assert!(outcome.pushed);
    assert!(pushed);
    assert_eq!(head(&repos.local), local);
}

#[test]
fn rebases_local_commits() {
    let repos = Repos::new();
    commit(&repos.local, "local.txt", "local\n");
    let upstream = commit(&repos.other, "upstream.txt", "upstream\n");
    repos.publish();

    let (outcome, pushed) = repos.sync();
    let outcome = outcome.unwrap();

    assert!(outcome.updated);
    assert!(pushed);
    assert_eq!(git_stdout(&repos.local, &["rev-parse", "HEAD^"]), upstream);
    assert_eq!(repos.tracking(), upstream);
    assert_eq!(read(repos.local.join("local.txt")), "local\n");
    assert_eq!(read(repos.local.join("upstream.txt")), "upstream\n");
    repos.assert_clean();
}

#[test]
fn each_part_is_a_step() {
    let repos = Repos::new();
    commit(&repos.local, "local.txt", "local\n");
    commit(&repos.other, "upstream.txt", "upstream\n");
    repos.publish();

    let recorder = Recorder::new();
    repos.sync_in(&recorder).0.unwrap();
    let described = recorder.end();

    let steps = described
        .tasks()
        .iter()
        .map(|task| (task.name(), task.outcome()))
        .collect::<Vec<_>>();

    assert_eq!(
        steps,
        [
            ("fetching", testing::Outcome::Ok),
            ("rebasing", testing::Outcome::Ok),
            ("pushing", testing::Outcome::Ok),
        ]
    );

    let recorder = Recorder::new();
    Repos::new().sync_in(&recorder).0.unwrap();
    let described = recorder.end();
    assert_eq!(described.task("fetching").outcome(), testing::Outcome::Ok);
    assert_eq!(described.tasks().len(), 1);
}

#[test]
fn keeps_local_merges() {
    let repos = Repos::new();
    let local = &repos.local;
    git_stdout(local, &["switch", "-q", "-c", "side"]);
    commit(local, "side.txt", "side\n");
    git_stdout(local, &["switch", "-q", "main"]);
    commit(local, "main.txt", "main\n");
    git_stdout(local, &["merge", "-q", "--no-edit", "side"]);
    let merge = head(local);

    repos.sync().0.unwrap();
    assert_eq!(head(local), merge);

    let upstream = commit(&repos.other, "upstream.txt", "upstream\n");
    repos.publish();
    repos.sync().0.unwrap();

    assert_eq!(git_stdout(local, &["rev-parse", "HEAD^1^"]), upstream);
    git_stdout(local, &["rev-parse", "--verify", "HEAD^2"]);
    repos.assert_clean();
}

#[test]
fn aborts_on_conflict() {
    let repos = Repos::new();
    let local = commit(&repos.local, "a.txt", "local\n");
    commit(&repos.other, "a.txt", "upstream\n");
    repos.publish();

    let (outcome, pushed) = repos.sync();
    let error = outcome.unwrap_err().to_string();

    assert!(error.ends_with("Conflicting files:\n  a.txt"), "{error}");
    assert!(!pushed);
    assert_eq!(head(&repos.local), local);
    assert_eq!(read(repos.local.join("a.txt")), "local\n");
    assert!(!repos.local.join(".git/rebase-merge").exists());
    repos.assert_clean();
}

/// Commits removed from the upstream must not be pushed back to it.
#[test]
fn drops_commits_removed_upstream() {
    let repos = Repos::new();
    let first = head(&repos.local);
    commit(&repos.other, "removed.txt", "removed\n");
    repos.publish();
    repos.sync().0.unwrap();

    git_stdout(&repos.other, &["reset", "-q", "--hard", &first]);
    repos.publish();

    let (outcome, pushed) = repos.sync();
    let outcome = outcome.unwrap();

    assert!(outcome.updated);
    assert!(!pushed);
    assert_eq!(head(&repos.local), first);
    assert!(!repos.local.join("removed.txt").exists());
    repos.assert_clean();
}

#[test]
fn requires_an_upstream() {
    let repos = Repos::new();
    git_stdout(&repos.local, &["switch", "-q", "-c", "topic"]);
    let error = format!("{:#}", repos.sync().0.unwrap_err());
    assert!(error.contains("`topic` has no upstream branch"), "{error}");

    git_stdout(&repos.local, &["switch", "-q", "--detach"]);
    let error = format!("{:#}", repos.sync().0.unwrap_err());
    assert!(error.contains("HEAD is detached"), "{error}");
}
