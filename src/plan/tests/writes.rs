//! Writing files and symlinks: what is there while it happens, and after it
//! failed.

use super::*;
use std::sync::Arc;

/// Run `systems` without any conflicts, storing the state even if a unit
/// fails, like `qc` does.
fn apply(t: &Fixture, systems: &str) -> Result<(), String> {
    let config = empty_config();
    let data = Data::new(None, []);
    let mut state = t.db.load().unwrap().into_state(&config, Timestamp::now());
    let plan = t.build(&[], systems, &data, &state).unwrap();

    let check = plan.check(&t.fs(), &data, &state).unwrap();
    assert!(check.conflicts.is_empty(), "{:?}", check.conflicts);
    check.record(&mut state);

    let recorder = Recorder::new();
    let result = t.execute(plan, &config, &data, &mut state, &recorder);

    if let Some(state) = state.serialize() {
        t.db.save(&state).unwrap();
    }

    result.map_err(|_| reported(&recorder.end()))
}

fn names(t: &Fixture, dir: &Path) -> Vec<PathBuf> {
    let entries = t.fs.read_dir(dir).unwrap();
    entries.map(|e| e.unwrap().path()).collect()
}

/// `src/a`, copied when it was `one` and then changed to `two`.
fn changed() -> (Fixture, PathBuf) {
    let t = Fixture::new();
    let src = t.root().join(native("src/a"));
    let dst = t.root().join(native("dst/a"));

    t.write(&src, "one\n");
    t.run(COPY, Data::new(None, []));
    t.write(&src, "two\n");
    t.age(&dst);
    (t, dst)
}

/// As on a disk which is full for a moment, at every change in turn.
#[test]
fn failed_write_keeps_the_destination() {
    let mut failures = 0;

    loop {
        let (t, dst) = changed();

        let _ = t.fs.fail(failures, 1);
        let result = apply(&t, COPY);
        let failed = t.fs.fail(0, 0);

        let Err(error) = result else {
            assert!(!failed);
            assert_eq!(t.read(&dst), "two\n");
            break;
        };

        assert!(error.contains("no storage space"), "{error}");
        assert_eq!(t.read(&dst), "one\n");
        assert_eq!(names(&t, &t.root().join("dst")), [dst.clone()]);

        // Nor does it look changed by someone else.
        apply(&t, COPY).unwrap();
        assert_eq!(t.read(&dst), "two\n");
        failures += 1;
    }

    // Creating, writing, and moving it at the least.
    assert!(failures >= 3, "{failures}");
}

#[cfg(unix)]
#[test]
fn failed_relink_keeps_the_symlink() {
    let link = |to: &str| format!("[[systems]]\ntype = \"link\"\npath = \"l\"\nlink = \"{to}\"\n");
    let mut failures = 0;

    loop {
        let t = Fixture::new();
        let l = t.root().join("l");
        t.run(&link("a"), Data::new(None, []));

        let _ = t.fs.fail(failures, 1);
        let result = apply(&t, &link("b"));
        let _ = t.fs.fail(0, 0);

        if result.is_ok() {
            assert_eq!(t.read_link(&l), Path::new("b"));
            break;
        }

        assert_eq!(t.read_link(&l), Path::new("a"));
        assert!(!t.exists(&file_system::temporary_path(&l)));
        failures += 1;
    }

    assert!(failures >= 2, "{failures}");
}

#[cfg(unix)]
#[test]
fn nobody_else_can_read_what_is_being_written() {
    use terrarium::unix::MetadataExt as _;

    for mode in [0o600, 0o444, 0o755] {
        let (t, dst) = changed();
        let temporary = file_system::temporary_path(&dst);
        t.fs.set_mode(t.root().join("src/a"), mode).unwrap();

        // Once it has been created.
        let seen = Arc::new(Mutex::new(None));
        let see = seen.clone();
        t.fs.later(1, move |fs| {
            *see.lock().unwrap() = fs.metadata(&temporary).ok().map(|m| m.mode());
        });

        apply(&t, COPY).unwrap();
        assert_eq!(*seen.lock().unwrap(), Some(0o600));
        assert_eq!(t.fs.metadata(&dst).unwrap().mode(), mode);
    }
}

/// Another run which writes the same file at the same time takes the one
/// being written for one left by a run which was killed.
#[test]
fn what_another_run_is_writing_is_not_moved_into_place() {
    let (t, dst) = changed();
    let temporary = file_system::temporary_path(&dst);
    let path = temporary.clone();

    t.fs.later(1, move |fs| {
        fs.remove_file(&path).unwrap();
        fs.put(&path, b"tw").unwrap();
    });

    let error = apply(&t, COPY).unwrap_err();
    assert!(error.contains("another run is writing"), "{error}");
    assert_eq!(t.read(&dst), "one\n");
    assert_eq!(t.read(&temporary), "tw");

    // If that one is then killed, the next run goes ahead.
    apply(&t, COPY).unwrap();
    assert_eq!(t.read(&dst), "two\n");
    assert!(!t.exists(&temporary));
}

/// The generated files of the `path` system have no source to copy the
/// permissions of.
#[cfg(target_os = "linux")]
#[test]
fn generated_files_keep_their_permissions() {
    use terrarium::unix::MetadataExt as _;

    let t = Fixture::new();
    let bin = |name: &str| {
        t.mkdir(&t.root().join(name));
        let root = t.root().display();
        format!("[[systems]]\ntype = \"path\"\npaths = [\"{root}/{name}\"]\n")
    };

    let conf = t.dirs().config.join("environment.d/00-paths.conf");

    apply(&t, &bin("one")).unwrap();
    assert_eq!(t.fs.metadata(&conf).unwrap().mode(), 0o644);

    t.fs.set_mode(&conf, 0o640).unwrap();
    apply(&t, &bin("two")).unwrap();
    assert!(t.read(&conf).contains("/two"));
    assert_eq!(t.fs.metadata(&conf).unwrap().mode(), 0o640);
}
