use super::{Verify, run};
use crate::state::{FileKind, FileRecord};
use crate::unit::sha256;
use crate::{Db, Dirs, DiskState, Opts, Timestamp};
use clap::Parser;
use fanfare::testing::Recorder;
use std::fs;
use std::path::{Path, PathBuf};

/// A configuration root in a tempdir, with a database in memory.
struct Fixture {
    dir: tempfile::TempDir,
    db: Db,
}

impl Fixture {
    fn new(templates: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::snapshot(&dir.path().join(".state/qc.db")).unwrap();
        let f = Self { dir, db };

        let config = format!(
            "hierarchy = []\n\n[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\n\
             to = \"qc://home\"\ntemplates = {templates}\n"
        );

        f.write("quickcfg.toml", &config);
        f
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    fn dirs(&self) -> Dirs {
        let home = self.path("home");

        Dirs {
            bin: None,
            data: home.join(".local/share"),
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
        let mut out = Vec::new();

        let result = run(
            Verify {
                root: self.dir.path(),
                dirs: Some(&dirs),
                db: &self.db,
                opts: &opts,
                scope: &Recorder::new(),
            },
            &mut out,
        );

        let out = String::from_utf8(out).unwrap();
        let out = anstream::adapter::strip_str(&out).to_string();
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
    let modified = fs::metadata(&source).unwrap().modified().unwrap();
    crate::FileSystem::touch(&a, &modified).unwrap();

    let out = f.problems(1);
    assert!(out.contains(": contents changed\n"), "{out}");
    assert!(out.contains("-edited"), "{out}");
    assert!(out.contains("+one"), "{out}");
    assert_eq!(fs::read_to_string(&a).unwrap(), "edited\n");
    assert!(!f.path(".state").exists());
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
    }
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
}

#[test]
fn kind_changed() {
    let f = Fixture::new("false");
    fs::create_dir_all(f.path("home/a")).unwrap();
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
    use std::os::unix::fs::symlink;

    let f = Fixture::new("false");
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
