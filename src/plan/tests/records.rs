//! Keeping records in step with files which are already as they should be.

use super::*;

fn data() -> Data {
    Data::new([])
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
    t.execute(plan, &config, &mut state, &Recorder::new())
        .unwrap_err();
    assert!(t.fs.fail(0, 0));

    let dst = t.root().join("dst");
    let files = t.files().into_values().map(|r| r.path);
    assert_eq!(files.collect::<Vec<_>>(), [dst.to_str().unwrap()]);
}

/// Only the permissions are planned then, but what the file has is recorded.
#[cfg(unix)]
#[test]
fn an_edit_taken_into_a_template_with_another_mode_is_recorded() {
    let t = Fixture::new();
    let (src, dst) = (
        t.root().join(native("src/a")),
        t.root().join(native("dst/a")),
    );
    let systems = format!("{COPY}templates = \"jinja\"\n");

    t.write(&src, "{{ \"one\" }}");
    t.run(&systems, data());

    t.write(&dst, "two");
    t.write(&src, "{{ \"two\" }}");
    t.fs.set_mode(&src, 0o600).unwrap();
    t.fs.set_mode(&dst, 0o644).unwrap();

    let p = t.plan_with(&["--plan"], &systems);
    assert_eq!(p.change(&dst).action, Action::Permissions);
    assert!(p.report.systems[0].unchanged.is_empty());

    t.run(&systems, data());
    assert_eq!(recorded(&t, &dst), sha256("two"));

    // So the next change is not a conflict.
    t.write(&src, "{{ \"three\" }}");
    t.run(&systems, data());
    assert_eq!(t.read(&dst), "three");
}

/// A plain copy is only known to have the time of its source, so an edit which
/// has that is still not recorded when the mode differs.
#[cfg(unix)]
#[test]
fn an_edit_with_the_time_of_the_source_and_another_mode_is_not_recorded() {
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
    t.fs.set_mode(&src, 0o600).unwrap();
    t.fs.set_mode(&dst, 0o644).unwrap();
    t.run(COPY, data());
    assert_eq!(t.files(), before);
}

/// A file which was written is replaced with a directory, both by hand and in
/// the configuration.
#[test]
fn a_directory_which_replaced_a_file_is_not_recorded() {
    let t = Fixture::new();
    let (src, dst) = (
        t.root().join(native("src/a")),
        t.root().join(native("dst/a")),
    );

    t.write(t.root().join(native("src/b")), "b\n");
    t.write(&src, "a\n");
    t.run(COPY, data());

    for path in [&src, &dst] {
        t.remove_file(path);
        t.mkdir(path);
    }

    t.run(COPY, data());
    assert!(!t.files().contains_key(dst.to_str().unwrap()));

    // Nor is it removed once it is no longer listed.
    t.remove_dir_all(&src);
    t.run(COPY, data());
    assert!(t.is_dir(&dst));
}

/// Like above, for the directory which is copied to itself.
#[cfg(unix)]
#[test]
fn a_directory_copied_to_which_replaced_a_link_is_not_recorded() {
    // By an absolute path and by one of the user's directories.
    for (to, dst) in [("dst", "dst"), ("home://dst", "home/dst")] {
        let t = Fixture::new();
        let dst = t.root().join(dst);
        let a = dst.join("a");

        t.write(t.root().join("src/a"), "a\n");
        t.mkdir(&t.root().join("dots"));
        t.mkdir(&t.dirs().home);
        t.run(
            &format!("[[systems]]\ntype = \"link\"\npath = \"{to}\"\nlink = \"dots\"\n"),
            data(),
        );

        t.remove_file(&dst);
        t.mkdir(&dst);
        t.run(&COPY.replace("\"dst\"", &format!("\"{to}\"")), data());

        let files = t.files().into_values().map(|r| PathBuf::from(r.path));
        assert_eq!(files.collect::<Vec<_>>(), std::slice::from_ref(&a));

        t.run("systems = []\n", data());
        assert!(!t.exists(&a));
        assert!(t.is_dir(&dst));
    }
}

/// A path has one record, whatever is written there and however it is spelled.
#[cfg(unix)]
#[test]
fn what_replaced_a_deleted_link_or_directory_has_its_record() {
    for (to, dst) in [("dst", "dst"), ("home://dst", "home/dst")] {
        let copy = COPY.replace("\"dst\"", &format!("\"{to}\""));
        let link = format!("[[systems]]\ntype = \"link\"\npath = \"{to}\"\nlink = \"dots\"\n");

        let setup = || {
            let t = Fixture::new();
            t.write(t.root().join("src/a"), "a\n");
            t.mkdir(&t.root().join("dots"));
            t.mkdir(&t.dirs().home);
            t
        };

        let recorded = |t: &Fixture| {
            let files = t.files().into_values().map(|r| (r.path, r.kind));
            files.collect::<Vec<_>>()
        };

        let t = setup();
        let dst = t.root().join(dst);
        let path = dst.to_str().unwrap().to_owned();

        t.run(&link, data());
        t.remove_file(&dst);
        t.run(&copy, data());
        let expected = [
            (path.clone(), FileKind::Directory),
            (format!("{path}/a"), FileKind::File),
        ];
        assert_eq!(recorded(&t), expected);
        t.run(&copy, data());
        assert_eq!(recorded(&t), expected);

        t.run("systems = []\n", data());
        assert!(!t.exists(&dst));
        assert!(t.files().is_empty());

        // The other way around.
        let t = setup();
        t.run(&copy, data());
        t.remove_dir_all(&dst);
        t.run(&link, data());
        assert_eq!(recorded(&t), [(path, FileKind::Symlink)]);

        t.run("systems = []\n", data());
        assert!(!t.exists(&dst));
        assert!(t.is_dir(&t.root().join("dots")));
        assert!(t.files().is_empty());
    }
}

/// As an older version records the directory it copies to.
#[cfg(unix)]
#[test]
fn a_record_which_ends_in_a_separator_is_forgotten() {
    let t = Fixture::new();
    let a = t.root().join("dst/a");
    t.write(t.root().join("src/a"), "a\n");
    t.run(COPY, data());
    let files = t.files();

    let mut stored = t.db.load().unwrap();
    let mut dir = files[t.root().join("dst").to_str().unwrap()].clone();
    dir.path.push('/');
    stored.files.insert(dir.path.clone(), dir);
    t.db.save(&stored).unwrap();

    t.run(COPY, data());
    assert_eq!(t.files(), files);
    assert_eq!(t.read(&a), "a\n");
}

/// The link is still what was written there, and is removed once nothing is
/// copied through it.
#[cfg(unix)]
#[test]
fn a_link_which_is_copied_through_stays_recorded() {
    let t = Fixture::new();
    let dst = t.root().join("dst");

    t.write(t.root().join("src/a"), "a\n");
    t.mkdir(&t.root().join("disk"));
    t.run(
        "[[systems]]\ntype = \"link\"\npath = \"dst\"\nlink = \"disk\"\n",
        data(),
    );

    t.run(COPY, data());
    assert!(t.is_symlink(&dst));
    assert_eq!(t.read(t.root().join("disk/a")), "a\n");

    let files = t.files();
    assert_eq!(files[dst.to_str().unwrap()].kind, FileKind::Symlink);

    t.run("systems = []\n", data());
    assert!(!t.exists(&dst));
}

/// Someone replaces a file while the plan which found it up to date is checked.
#[test]
fn what_replaced_a_file_after_planning_is_not_recorded() {
    let t = Fixture::new();
    let (src, dst) = (
        t.root().join(native("src/a")),
        t.root().join(native("dst/a")),
    );

    t.write(&src, "a\n");
    t.write(&dst, "a\n");
    t.sync_mtime(&src, &dst);

    let config = empty_config();
    let state = State::new(&config, Timestamp::now());
    let plan = t.build(&[], COPY, &data(), &state).unwrap();
    let adopted = plan.check(&t.fs(), &state).unwrap().adopt;
    assert_eq!(adopted.len(), 1);

    t.remove_file(&dst);
    t.mkdir(&dst);
    assert!(plan.check(&t.fs(), &state).unwrap().adopt.is_empty());
}
