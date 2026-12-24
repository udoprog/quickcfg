//! Removing recorded paths which now name another file than the one which was
//! written, since something above them was replaced.

use super::*;

const NONE: &str = "systems = []\n";

fn data() -> Data {
    Data::new([])
}

fn copy(from: &str, to: &str) -> String {
    format!("[[systems]]\ntype = \"copy-dir\"\nfrom = \"{from}\"\nto = \"{to}\"\n")
}

/// The user's directories, with a home which is not in the configuration
/// root.
fn dirs(t: &Fixture) -> Dirs {
    let home = t.root().parent().unwrap().join("me");
    t.mkdir(&home);

    Dirs {
        config: home.join(".config"),
        home,
        ..t.dirs()
    }
}

fn run(t: &Fixture, dirs: &Dirs, systems: &str) {
    t.try_run_in(dirs, &[], systems, data()).unwrap();
}

#[cfg(unix)]
fn link(path: &str, link: &str) -> String {
    format!("[[systems]]\ntype = \"link\"\npath = \"{path}\"\nlink = \"{link}\"\n")
}

#[cfg(unix)]
fn symlink(t: &Fixture, target: &Path, path: &Path) {
    t.symlink(target.to_str().unwrap(), path);
}

/// Copy `src` to `~/dst`, then replace `~/dst` by a symlink to `src`.
#[cfg(unix)]
fn linked_to_source(t: &Fixture) -> Dirs {
    let dirs = dirs(t);
    let (src, dst) = (t.root().join("src"), dirs.home.join("dst"));

    t.write(src.join("vimrc"), "set number\n");
    t.write(src.join("sub/b"), "b\n");
    t.mkdir(&src.join("empty"));
    run(t, &dirs, &copy("src", "home://dst"));
    assert!(t.is_file(&dst.join("vimrc")));

    t.remove_dir_all(&dst);
    symlink(t, &src, &dst);
    dirs
}

#[cfg(unix)]
fn assert_sources(t: &Fixture, src: &str) {
    let src = t.root().join(src);
    assert_eq!(t.read(src.join("vimrc")), "set number\n");
    assert_eq!(t.read(src.join("sub/b")), "b\n");
    assert!(t.is_dir(&src.join("empty")));
}

#[cfg(unix)]
#[test]
fn sources_are_kept() {
    let t = Fixture::new();
    let dirs = linked_to_source(&t);

    run(&t, &dirs, NONE);
    assert_sources(&t, "src");
    assert!(t.is_symlink(&dirs.home.join("dst")));
    assert!(t.files().is_empty());
}

#[cfg(unix)]
#[test]
fn sources_are_kept_when_linked_instead() {
    let t = Fixture::new();
    let dirs = linked_to_source(&t);

    let dst = dirs.home.join("dst");

    // The link leads there through another one, so it is replaced.
    symlink(&t, &t.root().join("src"), &dirs.home.join("other"));
    t.remove_file(&dst);
    t.symlink("other", &dst);

    let link = link("home://dst", "src");
    t.try_run_in(&dirs, &["--force"], &link, data()).unwrap();
    assert_eq!(t.read_link(&dst), Path::new("../qc/src"));
    assert_sources(&t, "src");
    assert_eq!(t.files().len(), 1);

    // As it does when it already leads there, however that is written.
    let t = Fixture::new();
    let dirs = linked_to_source(&t);

    run(&t, &dirs, &link);
    assert_sources(&t, "src");
    assert_eq!(t.files().len(), 1);
}

#[cfg(unix)]
#[test]
fn renamed_sources_are_kept() {
    let t = Fixture::new();
    let root = t.root();
    let dirs = linked_to_source(&t);
    let dst = dirs.home.join("dst");

    t.fs.rename(root.join("src"), root.join("dots")).unwrap();
    t.remove_file(&dst);
    symlink(&t, &root.join("dots"), &dst);

    run(&t, &dirs, NONE);
    assert_sources(&t, "dots");
    assert!(t.files().is_empty());
}

#[cfg(unix)]
#[test]
fn sources_are_kept_inside_of_the_root() {
    let t = Fixture::new();
    let root = t.root();
    let dst = root.join("dst");

    t.write(root.join("src/a"), "a\n");
    t.run(&copy("src", "dst"), data());
    t.remove_dir_all(&dst);
    t.symlink("src", &dst);

    t.run(NONE, data());
    assert_eq!(t.read(root.join("src/a")), "a\n");
    assert!(t.files().is_empty());
}

#[cfg(unix)]
#[test]
fn below_a_written_link_is_kept() {
    let t = Fixture::new();
    let dirs = dirs(&t);
    let home = &dirs.home;

    t.write(t.root().join("src/a"), "a\n");
    t.write(home.join("one/keep"), "");
    t.write(home.join("two/x/a"), "a\n");
    symlink(&t, &home.join("one"), &home.join("l"));
    symlink(&t, &home.join("l"), &home.join("h"));

    // Written to `one/x/a`, through both links.
    run(&t, &dirs, &copy("src", "home://h/x"));
    assert!(t.is_file(&home.join("one/x/a")));

    // Pointing `l` to `two` makes the recorded path name another file.
    let systems = link("home://l", "home://two");
    t.try_run_in(&dirs, &["--force"], &systems, data()).unwrap();
    assert_eq!(t.read_link(&home.join("l")), Path::new("two"));
    assert_eq!(t.read(home.join("two/x/a")), "a\n");
    assert_eq!(
        t.files().into_keys().collect::<Vec<_>>(),
        ["qc://home/l".to_owned()]
    );
}

/// The link is there before it is planned, so nothing changes during the run.
#[cfg(unix)]
#[test]
fn below_an_unchanged_link_is_kept() {
    let t = Fixture::new();
    let dirs = dirs(&t);
    let home = &dirs.home;

    t.write(t.root().join("src/a"), "a\n");
    t.write(home.join("two/x/a"), "a\n");
    run(&t, &dirs, &copy("src", "home://l/x"));

    t.remove_dir_all(&home.join("l"));
    t.symlink("two", &home.join("l"));

    run(&t, &dirs, &link("home://l", "home://two"));
    assert_eq!(t.read(home.join("two/x/a")), "a\n");
    assert_eq!(
        t.files().into_keys().collect::<Vec<_>>(),
        ["qc://home/l".to_owned()]
    );
}

/// `~/link` is a symlink to `~/disk`.
#[cfg(unix)]
#[test]
fn renamed_to_the_same_directory() {
    for (old, new) in [("link", "disk"), ("disk", "link")] {
        let t = Fixture::new();
        let dirs = dirs(&t);
        let src = t.root().join("src");
        let disk = dirs.home.join("disk");

        t.mkdir(&disk);
        t.symlink("disk", &dirs.home.join("link"));
        t.write(src.join("a"), "a\n");
        t.write(src.join("gone"), "gone\n");
        t.write(src.join("sub/b"), "b\n");
        run(&t, &dirs, &copy("src", &format!("home://{old}/x")));

        t.remove_file(&src.join("gone"));
        t.remove_file(&src.join("sub/b"));
        t.write(src.join("sub/c"), "c\n");
        run(&t, &dirs, &copy("src", &format!("home://{new}/x")));

        assert_eq!(t.read(disk.join("x/a")), "a\n");
        assert_eq!(t.read(disk.join("x/sub/c")), "c\n");
        // No longer written by either name.
        assert!(!t.exists(&disk.join("x/gone")));
        assert!(!t.exists(&disk.join("x/sub/b")));

        let files = t.files();
        assert!(files.contains_key(&format!("qc://home/{new}/x/a")));
        assert!(
            files
                .keys()
                .all(|uri| uri.starts_with(&format!("qc://home/{new}/"))),
            "{files:?}"
        );
    }
}

#[test]
fn renamed_in_case_only() {
    let t = Fixture::new();
    t.fs.case_sensitive(false);
    let dirs = dirs(&t);

    t.write(t.root().join(native("src/sub/a")), "a\n");
    run(&t, &dirs, &copy("src", "home://Dst"));
    run(&t, &dirs, &copy("src", "home://dst"));

    let a = dirs.home.join(native("dst/sub/a"));
    assert_eq!(t.read(&a), "a\n");

    // Every record is by the new name.
    let files = t.files();
    assert_eq!(Path::new(&files["qc://home/dst/sub/a"].path), a);
    assert!(
        files.keys().all(|uri| uri.starts_with("qc://home/dst")),
        "{files:?}"
    );
}

#[test]
fn below_a_file_is_forgotten() {
    let t = Fixture::new();
    let dirs = dirs(&t);
    let sub = dirs.home.join(native("dst/sub"));

    t.write(t.root().join(native("src/a")), "a\n");
    t.write(t.root().join(native("src/sub/deep/b")), "b\n");
    run(&t, &dirs, &copy("src", "home://dst"));

    t.remove_dir_all(&sub);
    t.write(&sub, "mine\n");

    run(&t, &dirs, NONE);
    assert_eq!(t.read(&sub), "mine\n");
    assert!(!t.exists(&dirs.home.join(native("dst/a"))));
    assert!(t.files().is_empty());
}

#[cfg(unix)]
#[test]
fn removed_through_a_link() {
    let t = Fixture::new();
    let dirs = dirs(&t);
    let disk = dirs.home.join("disk");

    t.mkdir(&disk);
    t.symlink("disk", &dirs.config);
    t.write(t.root().join("src/app/a"), "a\n");
    run(&t, &dirs, &copy("src/app", "qc://config/app"));
    assert!(t.is_file(&disk.join("app/a")));

    run(&t, &dirs, NONE);
    assert!(!t.exists(&disk.join("app")));
    assert!(t.is_symlink(&dirs.config));
    assert!(t.files().is_empty());
}

/// The directory copied to is recorded with a separator at its end, which
/// makes the system follow a symlink there.
#[cfg(unix)]
#[test]
fn moved_elsewhere_and_linked_is_forgotten() {
    let t = Fixture::new();
    let dirs = dirs(&t);
    let (dst, moved) = (dirs.home.join("dst"), dirs.home.join("moved"));

    t.write(t.root().join("src/a"), "a\n");
    run(&t, &dirs, &copy("src", "home://dst"));
    t.fs.rename(&dst, &moved).unwrap();
    t.symlink("moved", &dst);

    run(&t, &dirs, NONE);
    assert!(!t.exists(&moved.join("a")));
    assert!(t.is_symlink(&dst));
    assert!(t.is_dir(&moved));
    assert!(t.files().is_empty());
}

/// Such as by a tool which finds duplicate files.
#[test]
fn hard_linked_to_its_source_is_removed() {
    let t = Fixture::new();
    let dirs = dirs(&t);
    let (src, dst) = (
        t.root().join(native("src/a")),
        dirs.home.join(native("dst/a")),
    );

    t.write(&src, "a\n");
    run(&t, &dirs, &copy("src", "home://dst"));
    t.remove_file(&dst);
    t.fs.hard_link(&src, &dst).unwrap();

    run(&t, &dirs, NONE);
    assert!(!t.exists(&dst));
    assert_eq!(t.read(&src), "a\n");
}

/// What is removed is what was there when it was planned.
#[cfg(unix)]
#[test]
fn replaced_after_planning_is_kept() {
    let t = Fixture::new();
    let root = t.root();
    let dst = root.join("dst");

    t.write(root.join("src/a"), "a\n");
    t.write(root.join("src/sub/b"), "b\n");
    t.run(&copy("src", "dst"), data());

    let config = empty_config();
    let mut state = t.db.load().unwrap().into_state(&config, Timestamp::now());
    let plan = t.build(&[], NONE, &data(), &state).unwrap();

    t.remove_dir_all(&dst);
    t.symlink("src", &dst);

    let recorder = Recorder::new();
    t.execute(plan, &config, &mut state, &recorder).unwrap();

    assert_eq!(t.read(root.join("src/a")), "a\n");
    assert_eq!(t.read(root.join("src/sub/b")), "b\n");
    assert!(t.is_symlink(&dst));
    assert!(state.files.is_empty());

    let out = printed(&recorder.end());
    assert!(
        out.contains(&format!(
            "not removing {}: replaced since the run was planned",
            dst.join("a").display()
        )),
        "{out}"
    );
}
