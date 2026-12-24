use super::{Verify, run};
use crate::state::{FileKind, FileRecord};
use crate::testing::{native, printed};
use crate::unit::sha256;
use crate::{Db, Dirs, DiskState, Opts, Timestamp};
use clap::Parser;
use fanfare::testing::Recorder;
use std::path::{Path, PathBuf};
use terrarium::Memory;

/// A configuration root on a filesystem in memory, with a database in memory.
struct Fixture {
    fs: Memory,
    root: PathBuf,
    db: Db,
}

impl Fixture {
    fn new(templates: &str) -> Self {
        let fs = Memory::new();
        let root = fs.current_dir().unwrap().join("qc");

        let config = format!(
            "hierarchy = []\n\n[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\n\
             to = \"qc://home\"\ntemplates = {templates}\n"
        );

        Self::with_config(fs, root, &config)
    }

    fn with_config(fs: Memory, root: PathBuf, config: &str) -> Self {
        fs.create_dir_all(&root).unwrap();
        let f = Self {
            fs,
            root,
            db: Db::memory(),
        };

        f.write("quickcfg.toml", config);
        f
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(native(name))
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(name);
        self.fs.put(&path, content.as_ref()).unwrap();
        path
    }

    fn read(&self, path: &Path) -> String {
        self.fs.read_to_string(path).unwrap()
    }

    fn dirs(&self) -> Dirs {
        let home = self.path("home");

        Dirs {
            bin: None,
            data: home.join(native(".local/share")),
            cache: home.join(".cache"),
            config: home.join(".config"),
            home,
        }
    }

    fn record(&self, path: &Path, kind: FileKind, content: &str) {
        let uri = self.dirs().uri(path).unwrap();
        self.record_as(&uri, path, kind, content, 1);
    }

    fn record_as(&self, uri: &str, path: &Path, kind: FileKind, content: &str, updated: u64) {
        let file = FileRecord {
            path: path.to_str().unwrap().to_owned(),
            kind,
            checksum: (kind != FileKind::Directory).then(|| sha256(content.as_bytes())),
            system_index: 0,
            system_id: None,
            system_type: String::from("copy-dir"),
            source: None,
            updated: Timestamp::from_millis(updated).unwrap(),
        };

        let mut state = DiskState::default();
        state.files.insert(uri.to_owned(), file);
        self.db.save(&state).unwrap();
    }

    /// What is printed, and the error which gives the exit status.
    fn verify(&self) -> (String, Result<(), String>) {
        let opts = Opts::try_parse_from(["qc", "verify"]).unwrap();
        let dirs = self.dirs();
        let recorder = Recorder::new();

        let result = run(Verify {
            fs: &self.fs.clone().into(),
            root: &self.root,
            dirs: Some(&dirs),
            db: &self.db,
            global_excludes: false,
            opts: &opts,
            scope: &recorder,
        });

        let out = printed(&recorder.end());
        (out, result.map_err(|e| format!("{e:#}")))
    }

    /// Verify, expecting the given number of problems.
    fn problems(&self, count: usize) -> String {
        let (out, result) = self.verify();
        let error = result.unwrap_err();
        assert!(
            error.starts_with(&format!("found {count} problem(s)")),
            "{error}\n{out}"
        );
        out
    }
}

#[test]
fn nothing_recorded() {
    let f = Fixture::new("false");
    assert_eq!(f.verify(), (String::new(), Ok(())));
}

#[test]
fn unchanged() {
    let f = Fixture::new("false");
    let a = f.write("home/a", "one\n");
    f.record(&a, FileKind::File, "one\n");
    f.record(&f.path("home"), FileKind::Directory, "");

    // The configuration is not needed when nothing has changed.
    f.write("quickcfg.toml", "broken");
    assert_eq!(f.verify(), (String::new(), Ok(())));
}

#[test]
fn missing() {
    let f = Fixture::new("false");
    f.record(&f.path("home/a"), FileKind::File, "one\n");
    f.write("home/file", "");
    f.record(&f.path("home/file/b"), FileKind::File, "two\n");

    let out = f.problems(2);
    let expected = format!("qc://home/a {}: missing\n", f.path("home/a").display());
    assert!(out.starts_with(&expected), "{out}");
    assert!(out.contains("qc://home/file/b "), "{out}");
}

#[test]
fn changed_with_a_diff() {
    let f = Fixture::new("false");
    let source = f.write("src/a", "one\n");
    let a = f.write("home/a", "edited\n");
    f.record(&a, FileKind::File, "one\n");

    // An edit which kept the modification time is still compared.
    let modified = f.fs.metadata(&source).unwrap().modified().unwrap();
    crate::FileSystem::touch(&f.fs.clone().into(), &a, &modified).unwrap();

    let out = f.problems(1);
    assert!(out.contains(": contents changed\n"), "{out}");
    assert!(out.contains("-edited"), "{out}");
    assert!(out.contains("+one"), "{out}");
    assert!(
        out.contains("(- on disk, + what src/a renders now)\n"),
        "{out}"
    );
    assert!(!out.contains("does not know"), "{out}");
    assert_eq!(f.read(&a), "edited\n");
    assert!(f.fs.symlink_metadata(f.path(".state")).is_err());
}

#[test]
fn source_changed_since_it_was_written() {
    let f = Fixture::new("false");
    f.write("src/a", "new\n");
    let a = f.write("home/a", "edited\n");
    f.record(&a, FileKind::File, "old\n");

    let out = f.problems(1);
    assert!(
        out.contains("(- on disk, + what src/a renders now)\n"),
        "{out}"
    );
    assert!(out.contains("qc does not know what it wrote"), "{out}");
    assert!(out.contains("+new"), "{out}");
}

#[test]
fn changed_templates_are_rendered() {
    let cases = [
        ("true", "{{#if true}}rendered{{/if}}\n"),
        ("\"jinja\"", "{{ 'rendered' }}\n"),
    ];

    for (templates, source) in cases {
        let f = Fixture::new(templates);
        f.write("src/a", source);
        let a = f.write("home/a", "edited\n");
        f.record(&a, FileKind::File, "rendered\n");

        let out = f.problems(1);
        assert!(out.contains("+rendered"), "{templates}: {out}");
        assert!(out.contains("what src/a renders now"), "{templates}: {out}");
        assert!(!out.contains("does not know"), "{templates}: {out}");
    }
}

#[test]
fn files_of_from_db_entries_are_rendered() {
    // The hierarchy is only read from disk.
    let dir = tempfile::tempdir().unwrap();
    let data = "[[copies]]\nfrom = \"src\"\nto = \"home://\"\ntemplates = \"jinja\"\n";
    std::fs::write(dir.path().join("data.toml"), data).unwrap();

    let config = "hierarchy = [\"data.toml\"]\n\n[[systems]]\ntype = \"from-db\"\n\
                  system = \"copy-dir\"\nkey = \"copies\"\n";
    let f = Fixture::with_config(Memory::new(), dir.path().to_owned(), config);
    f.write("src/a", "{{ 'rendered' }}\n");
    let a = f.write("home/a", "edited\n");
    f.record(&a, FileKind::File, "rendered\n");

    let out = f.problems(1);
    assert!(out.contains("+rendered"), "{out}");
    assert!(out.contains("what src/a renders now"), "{out}");
    assert!(!out.contains("does not know"), "{out}");
}

#[test]
fn binary_contents_have_no_diff() {
    let f = Fixture::new("false");
    f.write("src/a", b"\0one");
    let a = f.write("home/a", b"\0two");
    f.record(&a, FileKind::File, "\0one");

    let out = f.problems(1);
    assert!(out.contains("binary contents differ"), "{out}");
}

#[test]
fn files_are_listed_without_a_configuration_to_compare_with() {
    let f = Fixture::new("false");
    let a = f.write("home/a", "edited\n");
    f.record(&a, FileKind::File, "one\n");

    // A system which cannot be planned only loses its diffs: a link system
    // fails on a regular file.
    let config = "hierarchy = []\n\n[[systems]]\ntype = \"link\"\npath = \"qc://home/a\"\n\
                  link = \"qc://home/b\"\n";
    f.write("quickcfg.toml", config);
    let out = f.problems(1);
    assert!(out.ends_with(": contents changed\n"), "{out}");

    f.write("quickcfg.toml", "broken");
    let (out, result) = f.verify();
    assert!(out.contains(": contents changed\n"), "{out}");
    let error = result.unwrap_err();
    assert!(error.contains("quickcfg.toml"), "{error}");

    f.fs.remove_file(f.path("quickcfg.toml")).unwrap();
    let (out, result) = f.verify();
    assert!(out.contains(": contents changed\n"), "{out}");
    let error = result.unwrap_err();
    assert!(error.contains("missing configuration file"), "{error}");
}

#[test]
fn kind_changed() {
    let f = Fixture::new("false");
    f.fs.create_dir_all(f.path("home/a")).unwrap();
    f.record(&f.path("home/a"), FileKind::File, "one\n");
    let b = f.write("home/b", "");
    f.record(&b, FileKind::Directory, "");

    let out = f.problems(2);
    assert!(out.contains(": no longer a file\n"), "{out}");
    assert!(out.contains(": no longer a directory\n"), "{out}");
}

#[cfg(unix)]
#[test]
fn links() {
    let f = Fixture::new("false");
    let symlink = |target: &str, path: PathBuf| f.fs.symlink(Path::new(target), &path);
    f.write("home/keep", "");
    symlink("there", f.path("home/same")).unwrap();
    f.record(&f.path("home/same"), FileKind::Symlink, "there");
    symlink("elsewhere", f.path("home/other")).unwrap();
    f.record(&f.path("home/other"), FileKind::Symlink, "there");
    let file = f.write("home/file", "there");
    f.record(&file, FileKind::Symlink, "there");

    let out = f.problems(2);
    assert!(
        out.contains(": link target changed, now elsewhere\n"),
        "{out}"
    );
    assert!(out.contains(": no longer a symlink\n"), "{out}");
}

#[test]
fn moved() {
    let f = Fixture::new("false");
    let old = f.write("old-config/a", "one\n");
    f.record_as("qc://config/a", &old, FileKind::File, "one\n", 1);

    let out = f.problems(1);
    let expected = format!(
        "qc://config/a {}: moved, now resolves to {}\n",
        old.display(),
        f.path("home/.config/a").display()
    );
    assert_eq!(out, expected);

    f.record_as("qc://bin/a", &old, FileKind::File, "one\n", 2);
    let out = f.problems(2);
    assert!(out.contains("no longer resolves"), "{out}");
}

#[test]
fn only_the_latest_record_of_a_path_is_compared() {
    let f = Fixture::new("false");
    let a = f.write("home/.config/a", "two\n");
    f.record_as(a.to_str().unwrap(), &a, FileKind::File, "one\n", 1);
    f.record_as("qc://config/a", &a, FileKind::File, "two\n", 2);
    assert_eq!(f.verify(), (String::new(), Ok(())));
}
