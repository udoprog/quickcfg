//! Keeping records in step with files which are already as they should be.

use super::*;

fn data() -> Data {
    Data::new(None, [])
}

/// The checksum recorded for the given path.
fn recorded(t: &Fixture, path: &Path) -> Option<String> {
    let files = t.files();
    let file = files.values().find(|r| Path::new(&r.path) == path);
    file.expect("a record").checksum.clone()
}

/// Give `path` a modification time after everything recorded so far.
fn touch_later(t: &Fixture, path: &Path) {
    let later = SystemTime::now() + Duration::from_secs(60);
    FileSystem::touch(&t.fs(), path, &later).unwrap();
}

#[test]
fn an_edit_taken_into_a_jinja_template_is_recorded() {
    let t = Fixture::new();
    let (src, dst) = (
        t.root().join(native("src/a")),
        t.root().join(native("dst/a")),
    );
    let systems = format!("{COPY}templates = \"jinja\"\n");

    t.write(&src, "{{ \"one\" }}");
    t.run(&systems, data());

    // Edited by hand, and then the same in the template.
    t.write(&dst, "two");
    t.write(&src, "{{ \"two\" }}");
    t.run(&systems, data());
    assert_eq!(recorded(&t, &dst), sha256("two"));

    // So the next change is not a conflict.
    t.write(&src, "{{ \"three\" }}");
    t.run(&systems, data());
    assert_eq!(t.read(&dst), "three");
}

#[cfg(target_os = "linux")]
#[test]
fn an_edit_taken_into_the_path_system_is_recorded() {
    let t = Fixture::new();
    let conf = t.dirs().config.join("environment.d/00-paths.conf");

    let systems = |name: &str| {
        let bin = t.root().join(name);
        t.mkdir(&bin);
        format!(
            "[[systems]]\ntype = \"path\"\npaths = [\"{}\"]\n",
            bin.display()
        )
    };

    t.run(&systems("one"), data());
    let edited = t.read(&conf).replace("/one", "/two");
    t.write(&conf, &edited);

    t.run(&systems("two"), data());
    assert_eq!(recorded(&t, &conf), sha256(&edited));

    t.run(&systems("three"), data());
    assert!(t.read(&conf).contains("/three"));
}

/// A run which is killed after it wrote a file, but before that is stored.
#[test]
fn a_file_written_by_an_interrupted_run_is_recorded() {
    let mut t = Fixture::new();
    let (src, dst) = (
        t.root().join(native("src/a")),
        t.root().join(native("dst/a")),
    );

    t.write(&src, "one\n");
    t.run(COPY, data());
    let before = t.db.load().unwrap();

    t.write(&src, "two\n");
    touch_later(&t, &src);
    t.run(COPY, data());
    t.db = Db::memory();
    t.db.save(&before).unwrap();
    assert_eq!(recorded(&t, &dst), sha256("one\n"));

    t.run(COPY, data());
    assert_eq!(recorded(&t, &dst), sha256("two\n"));

    t.write(&src, "three\n");
    t.run(COPY, data());
    assert_eq!(t.read(&dst), "three\n");
}

/// The modification time alone does not make an edit what was written.
#[test]
fn an_edit_with_the_time_of_the_source_is_not_recorded() {
    let t = Fixture::new();
    let (src, dst) = (
        t.root().join(native("src/a")),
        t.root().join(native("dst/a")),
    );

    t.write(&src, "one\n");
    t.run(COPY, data());
    let before = t.files();

    t.write(&dst, "mine\n");
    touch_later(&t, &src);
    t.sync_mtime(&src, &dst);
    t.run(COPY, data());
    assert_eq!(t.files(), before);
    assert_eq!(t.read(&dst), "mine\n");
}

#[test]
fn the_state_is_stored_after_each_stage() {
    let t = Fixture::new();
    let config = empty_config();
    let mut state = State::new(&config, Timestamp::now());

    t.write(t.root().join(native("src/a")), "a\n");
    let plan = t.build(&[], COPY, &data(), &state).unwrap();

    // The directory is created, and the file in it is not.
    let _ = t.fs.fail(1, usize::MAX);
    t.execute(plan, &config, &data(), &mut state, &Recorder::new())
        .unwrap_err();
    assert!(t.fs.fail(0, 0));

    let paths = t.files().into_values().map(|r| r.path).collect::<Vec<_>>();
    assert_eq!(paths, [t.root().join("dst").to_str().unwrap()]);
}
