use super::{AddPath, Os, edit, entry, message, run};
use crate::error::Result;
use crate::git::{Divergence, Git, Upstream};
use fanfare::Scope;
use fanfare::testing::Recorder;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use terrarium::{Filesystem, MemoryFs};

fn add(source: &str, os: Option<Os>, entries: &[&str]) -> (String, Vec<String>, Vec<String>) {
    let entries = entries.iter().map(|e| e.to_string()).collect::<Vec<_>>();
    let edited = edit(source, os, &entries).unwrap();
    (edited.text, edited.added, edited.skipped)
}

#[test]
fn empty_file() {
    let (text, added, skipped) = add("", None, &["qc://home/.cargo/bin"]);

    assert_eq!(
        text,
        "[[systems]]\ntype = \"path\"\npaths = [\"qc://home/.cargo/bin\"]\n"
    );
    assert_eq!(added, ["qc://home/.cargo/bin"]);
    assert!(skipped.is_empty());
}

#[test]
fn new_path_system() {
    let source = r#"# My configuration.
hierarchy = ["db/common.toml"]

# Copy the home directory.
[[systems]]
type = "copy-dir"
from = "home"
to = "qc://home"
"#;

    let (text, ..) = add(source, None, &["qc://home/.cargo/bin", "/opt/bin"]);

    assert_eq!(
        text,
        format!(
            "{source}\n[[systems]]\ntype = \"path\"\npaths = [\"qc://home/.cargo/bin\", \"/opt/bin\"]\n"
        )
    );
}

#[test]
fn existing_path_system() {
    let source = r#"[[systems]]
type = "copy-dir"
from = "home"
to = "qc://home"

# Where programs live.
[[systems]]
type = "path"
paths = [
    "qc://bin", # Local programs.
    "/opt/tools/bin",
]

[[systems]]
type = "install"
"#;

    let (text, added, skipped) = add(source, None, &["qc://home/.cargo/bin"]);

    assert_eq!(
        text,
        source.replace(
            "    \"/opt/tools/bin\",\n",
            "    \"/opt/tools/bin\",\n    \"qc://home/.cargo/bin\",\n"
        )
    );
    assert_eq!(added, ["qc://home/.cargo/bin"]);
    assert!(skipped.is_empty());
}

#[test]
fn duplicates_are_skipped() {
    let source = r#"[[systems]]
type = "path"
paths = ["home://.cargo/bin/", "/opt/bin"]
"#;

    let (text, added, skipped) = add(
        source,
        None,
        &[
            "qc://home/.cargo/bin",
            "/opt/bin",
            "qc://home/go/bin",
            "qc://home/go/bin/",
        ],
    );

    assert_eq!(
        text,
        source.replace("\"/opt/bin\"]", "\"/opt/bin\", \"qc://home/go/bin\"]")
    );
    assert_eq!(added, ["qc://home/go/bin"]);
    assert_eq!(skipped, ["qc://home/.cargo/bin", "/opt/bin"]);

    let (unchanged, added, _) = add(source, None, &["/opt/bin"]);
    assert_eq!(unchanged, source);
    assert!(added.is_empty());
}

#[test]
fn only_path_systems_at_the_top_are_used() {
    let source = r#"[[systems]]
type = "only-for"
os = "linux"

[[systems.systems]]
type = "path"
paths = ["/opt/bin"]
"#;

    let (text, ..) = add(source, None, &["/opt/bin"]);

    assert_eq!(
        text,
        format!("{source}\n[[systems]]\ntype = \"path\"\npaths = [\"/opt/bin\"]\n")
    );
}

#[test]
fn matching_only_for() {
    let source = r#"[[systems]]
type = "only-for"
os = "windows"
systems = []

[[systems]]
type = "only-for"
os = "linux" # Only here.

[[systems.systems]]
type = "install"

[[systems.systems]]
type = "path"
paths = ["/opt/bin"]

[[systems]]
type = "install"
"#;

    let (text, added, _) = add(source, Some(Os::Linux), &["qc://home/.cargo/bin"]);

    assert_eq!(
        text,
        source.replace(
            "paths = [\"/opt/bin\"]",
            "paths = [\"/opt/bin\", \"qc://home/.cargo/bin\"]"
        )
    );
    assert_eq!(added, ["qc://home/.cargo/bin"]);
}

#[test]
fn matching_only_for_without_path_system() {
    let source = r#"[[systems]]
type = "only-for"
os = "linux"

[[systems.systems]]
type = "install"

[[systems]]
type = "install"
"#;

    let (text, ..) = add(source, Some(Os::Linux), &["/opt/bin"]);

    assert_eq!(
        text,
        source.replace(
            "[[systems.systems]]\ntype = \"install\"\n",
            "[[systems.systems]]\ntype = \"install\"\n\n[[systems.systems]]\ntype = \"path\"\npaths = [\"/opt/bin\"]\n"
        )
    );
}

#[test]
fn matching_only_for_without_systems() {
    let source = r#"[[systems]]
type = "only-for"
os = "linux"

[[systems]]
type = "install"
"#;

    let (text, ..) = add(source, Some(Os::Linux), &["/opt/bin"]);

    assert_eq!(
        text,
        source.replace(
            "os = \"linux\"\n",
            "os = \"linux\"\n\n[[systems.systems]]\ntype = \"path\"\npaths = [\"/opt/bin\"]\n"
        )
    );
}

#[test]
fn new_only_for() {
    let source = r#"# Configuration.

[[systems]]
type = "only-for"
os = "windows"

[[systems.systems]]
type = "path"
paths = ["/opt/bin"]
"#;

    let (text, added, skipped) = add(source, Some(Os::Unix), &["/opt/bin"]);

    assert_eq!(
        text,
        format!(
            "{source}\n[[systems]]\ntype = \"only-for\"\nos = \"unix\"\n\n[[systems.systems]]\ntype = \"path\"\npaths = [\"/opt/bin\"]\n"
        )
    );
    assert_eq!(added, ["/opt/bin"]);
    assert!(skipped.is_empty());
}

#[test]
fn new_only_for_in_empty_file() {
    let (text, ..) = add("hierarchy = []\n", Some(Os::Macos), &["/opt/bin"]);

    assert_eq!(
        text,
        "hierarchy = []\n\n[[systems]]\ntype = \"only-for\"\nos = \"macos\"\n\n[[systems.systems]]\ntype = \"path\"\npaths = [\"/opt/bin\"]\n"
    );
}

#[test]
fn inline_systems() {
    let source = "systems = [{ type = \"install\" }]\n";

    let (text, ..) = add(source, None, &["/opt/bin"]);

    assert_eq!(
        text,
        "systems = [{ type = \"install\" }, { type = \"path\", paths = [\"/opt/bin\"] }]\n"
    );
}

#[test]
fn systems_which_are_not_a_list() {
    let entries = [String::from("/opt/bin")];
    assert!(edit("systems = 1\n", None, &entries).is_err());
    assert!(edit("[[systems]]\ntype = \"path\"\npaths = 1\n", None, &entries).is_err());
}

#[test]
fn entries() {
    let base = std::env::temp_dir();
    let home = base.join("home");
    let cwd = home.join("work");

    let entry = |dir: &str| entry(Path::new(dir), &cwd, &home).unwrap();

    assert_eq!(entry("~"), "qc://home");
    assert_eq!(entry("~/.cargo/bin"), "qc://home/.cargo/bin");
    assert_eq!(entry("bin"), "qc://home/work/bin");
    assert_eq!(entry("./a/../bin"), "qc://home/work/bin");
    assert_eq!(entry(".."), "qc://home");
    assert_eq!(
        entry(home.join(".cargo/bin").to_str().unwrap()),
        "qc://home/.cargo/bin"
    );

    let outside = base.join("opt");
    assert_eq!(entry(outside.to_str().unwrap()), outside.to_str().unwrap());

    for dir in ["~/$HOME/bin", "~/{os}/bin"] {
        assert!(super::entry(Path::new(dir), &cwd, &home).is_err(), "{dir}");
    }
}

#[test]
fn messages() {
    let added = ["qc://home/.cargo/bin".to_owned(), "/opt/bin".to_owned()];
    assert_eq!(message(&added, None), "Add ~/.cargo/bin, /opt/bin to PATH");
    assert_eq!(
        message(&added[..1], Some(Os::Linux)),
        "Add ~/.cargo/bin to PATH on linux"
    );
}

/// A repository which records what is committed.
#[derive(Debug, Default)]
struct FakeGit {
    changes: Vec<String>,
    commits: Mutex<Vec<(String, String)>>,
}

impl Git for FakeGit {
    fn path(&self) -> &Path {
        Path::new("cfg")
    }

    fn needs_update(&self, _: &Scope) -> Result<bool> {
        unimplemented!()
    }

    fn is_fresh(&self) -> Result<bool> {
        unimplemented!()
    }

    fn force_update(&self) -> Result<()> {
        unimplemented!()
    }

    fn update(&self, _: &Scope) -> Result<bool> {
        unimplemented!()
    }

    fn changes(&self) -> Result<Vec<String>> {
        Ok(self.changes.clone())
    }

    fn commit(&self, path: &str, message: &str) -> Result<()> {
        self.commits
            .lock()
            .unwrap()
            .push((path.to_owned(), message.to_owned()));
        Ok(())
    }

    fn fetch_upstream(&self) -> Result<Upstream> {
        unimplemented!()
    }

    fn divergence(&self) -> Result<Divergence> {
        unimplemented!()
    }
}

struct Fixture {
    fs: MemoryFs,
    git: FakeGit,
    root: PathBuf,
    home: PathBuf,
    scope: Recorder,
}

impl Fixture {
    fn new() -> Self {
        let fs = MemoryFs::new();
        let base = fs.current_dir().unwrap();
        let root = base.join("cfg");
        let home = base.join("home");
        fs.create_dir_all(&root).unwrap();
        fs.create_dir_all(&home).unwrap();
        fs.set_current_dir(&home).unwrap();

        Self {
            fs,
            git: FakeGit::default(),
            root,
            home,
            scope: Recorder::new(),
        }
    }

    fn write(&self, name: &str, text: &str) {
        use std::io::Write as _;
        let mut file = self.fs.create(&self.root.join(name)).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    fn config(&self) -> Option<String> {
        let fs: &dyn Filesystem = &self.fs;
        fs.read_to_string(&self.root.join("quickcfg.toml")).ok()
    }

    fn run(&self, os: Option<Os>, dirs: &[&str]) -> Result<()> {
        let dirs = dirs.iter().map(PathBuf::from).collect::<Vec<_>>();

        run(AddPath {
            fs: &self.fs,
            git: &self.git,
            root: &self.root,
            home: &self.home,
            os,
            dirs: &dirs,
            scope: &self.scope,
        })
    }

    fn commits(&self) -> Vec<(String, String)> {
        self.git.commits.lock().unwrap().clone()
    }
}

#[test]
fn run_writes_and_commits() {
    let f = Fixture::new();
    f.write("quickcfg.toml", "hierarchy = []\n");

    f.run(Some(Os::Linux), &[".cargo/bin", "~/go/bin"]).unwrap();

    assert_eq!(
        f.config().unwrap(),
        "hierarchy = []\n\n[[systems]]\ntype = \"only-for\"\nos = \"linux\"\n\n[[systems.systems]]\ntype = \"path\"\npaths = [\"qc://home/.cargo/bin\", \"qc://home/go/bin\"]\n"
    );

    assert_eq!(
        f.commits(),
        [(
            String::from("quickcfg.toml"),
            String::from("Add ~/.cargo/bin, ~/go/bin to PATH on linux")
        )]
    );
}

#[test]
fn run_creates_the_configuration() {
    let f = Fixture::new();

    f.run(None, &["~/bin"]).unwrap();

    assert_eq!(
        f.config().unwrap(),
        "hierarchy = []\n\n[[systems]]\ntype = \"path\"\npaths = [\"qc://home/bin\"]\n"
    );
    assert_eq!(f.commits().len(), 1);
}

#[test]
fn run_without_changes() {
    let f = Fixture::new();
    let source = "[[systems]]\ntype = \"path\"\npaths = [\"qc://home/bin\"]\n";
    f.write("quickcfg.toml", source);

    f.run(None, &["~/bin"]).unwrap();

    assert_eq!(f.config().unwrap(), source);
    assert!(f.commits().is_empty());

    let described = f.scope.end();
    let notes = described.notes();
    assert!(notes.iter().any(|n| n.contains("~/bin is already listed")));
}

#[test]
fn run_refuses_uncommitted_changes() {
    let mut f = Fixture::new();
    f.git.changes = vec![String::from("quickcfg.toml")];
    f.write("quickcfg.toml", "hierarchy = []\n");

    assert!(f.run(None, &["~/bin"]).is_err());

    assert_eq!(f.config().unwrap(), "hierarchy = []\n");
    assert!(f.commits().is_empty());
}

#[test]
fn run_ignores_other_changes() {
    let mut f = Fixture::new();
    f.git.changes = vec![String::from("home/.bashrc")];

    f.run(None, &["~/bin"]).unwrap();
    assert_eq!(f.commits().len(), 1);
}

#[test]
fn run_refuses_yaml_configuration() {
    let f = Fixture::new();
    f.write("quickcfg.yml", "systems: []\n");

    assert!(f.run(None, &["~/bin"]).is_err());
    assert!(f.config().is_none());
}

#[test]
fn run_refuses_invalid_configuration() {
    let f = Fixture::new();
    f.write("quickcfg.toml", "unknown = 1\n");

    assert!(f.run(None, &["~/bin"]).is_err());
    assert_eq!(f.config().unwrap(), "unknown = 1\n");
    assert!(f.commits().is_empty());
}
