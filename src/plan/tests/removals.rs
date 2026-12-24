use super::*;

const DOTS: &str = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\n";

fn uri(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Copy `src/a.txt` and `src/sub/b.txt` into `dst`, which qc creates.
fn setup(t: &Fixture) -> (PathBuf, PathBuf) {
    let root = t.root();
    t.write(root.join(native("src/a.txt")), "a\n");
    t.write(root.join(native("src/sub/b.txt")), "b\n");
    t.run(DOTS, Data::new([]));

    let (a, b) = (
        root.join(native("dst/a.txt")),
        root.join(native("dst/sub/b.txt")),
    );
    assert!(t.is_file(&a) && t.is_file(&b));
    (a, b)
}

#[test]
fn removed_at_the_source() {
    let t = Fixture::new();
    let root = t.root();
    let (a, b) = setup(&t);
    let sub = root.join(native("dst/sub"));

    t.remove_dir_all(&root.join(native("src/sub")));

    let p = t.plan_with(&["--plan"], DOTS);
    let change = p.change(&b);
    assert_eq!(change.action, Action::Remove);
    assert_eq!(change.new, None);
    assert_eq!(p.change(&sub).action, Action::Remove);
    assert!(p.report.conflicts.is_empty());

    // The directory goes once what is in it is gone.
    let unit = p.unit_for(&sub);
    assert_eq!(unit.depends_on, [p.unit_for(&b).id]);
    assert!(p.stage_of(unit.id) > p.stage_of(p.unit_for(&b).id));

    let text = p.text();
    assert!(
        text.contains(&format!(
            "removed (written by qc, but no longer by any system)\n  - remove      {b} (2 bytes)\ndiff {b}\n-b\n",
            b = b.display()
        )),
        "{text}"
    );
    assert!(text.contains("; 2 remove, 1 unchanged"), "{text}");

    let json = serde_json::to_value(&p.report).unwrap();
    let removed = json["stages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|s| s["units"].as_array().unwrap())
        .filter(|u| u["change"]["action"] == "remove")
        .map(|u| u["change"]["path"].as_str().unwrap().to_owned())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        removed,
        BTreeSet::from([uri(&b).to_owned(), uri(&sub).to_owned()])
    );

    t.run(DOTS, Data::new([]));
    assert!(!t.exists(&b));
    assert!(!t.exists(&sub));
    assert!(t.is_file(&a));

    let recorded = t.files();
    assert!(!recorded.contains_key(uri(&b)));
    assert!(!recorded.contains_key(uri(&sub)));
    assert!(recorded.contains_key(uri(&a)));

    // Dropping the system removes everything it wrote.
    t.run("systems = []\n", Data::new([]));
    assert!(!t.exists(&root.join("dst")));
    assert!(t.is_file(&root.join(native("src/a.txt"))));
    assert!(t.files().is_empty());
}

#[test]
fn removed_by_hand_is_forgotten() {
    let t = Fixture::new();
    let root = t.root();
    let (_, b) = setup(&t);

    t.remove_file(&b);
    t.remove_file(&root.join(native("src/sub/b.txt")));

    let p = t.plan_with(&["--plan"], DOTS);
    assert!(
        p.report
            .units()
            .all(|u| u.change.as_ref().is_none_or(|c| c.path != b))
    );

    t.run(DOTS, Data::new([]));
    assert!(!t.files().contains_key(uri(&b)));
    // Still copied from `src/sub`, which is empty.
    assert!(t.is_dir(&root.join(native("dst/sub"))));
}

#[test]
fn removing_modified() {
    let t = Fixture::new();
    let root = t.root();
    let (_, b) = setup(&t);

    t.write(&b, "mine\n");
    t.remove_dir_all(&root.join(native("src/sub")));
    t.write(root.join(native("src/c.txt")), "c\n");

    let p = t.plan_with(&["--plan"], DOTS);
    let text = p.text();
    assert!(
        text.contains(&format!(
            "- remove      {} (5 bytes) ! modified (changed since qc wrote it)\n",
            b.display()
        )),
        "{text}"
    );
    assert!(
        text.contains("warning: 1 path(s) marked `!` would be overwritten or removed"),
        "{text}"
    );

    let error = t.try_run(&[], DOTS, Data::new([])).unwrap_err();
    assert!(error.starts_with("1 path(s) were changed"), "{error}");
    assert!(
        error.contains(&format!("! modified    {} (5 bytes)", b.display())),
        "{error}"
    );
    assert!(error.contains("-mine\n"), "{error}");

    // Nothing is applied.
    assert_eq!(t.read(&b), "mine\n");
    assert!(!t.exists(&root.join(native("dst/c.txt"))));
    assert!(t.files().contains_key(uri(&b)));

    let out = t.try_run(&["--force"], DOTS, Data::new([])).unwrap();
    assert!(out.contains("overwriting 1 path(s) (--force)"), "{out}");
    assert!(!t.exists(&b));
    assert!(!t.exists(&root.join(native("dst/sub"))));
    assert!(t.is_file(&root.join(native("dst/c.txt"))));
    assert!(!t.files().contains_key(uri(&b)));
}

#[test]
fn directory_with_other_files_is_kept() {
    let t = Fixture::new();
    let root = t.root();
    let (_, b) = setup(&t);
    let sub = root.join(native("dst/sub"));

    t.write(sub.join("mine.txt"), "mine\n");
    t.remove_dir_all(&root.join(native("src/sub")));

    let p = t.plan_with(&["--plan"], DOTS);
    assert_eq!(p.change(&b).action, Action::Remove);
    assert!(
        p.report
            .units()
            .all(|u| u.change.as_ref().is_none_or(|c| c.path != sub))
    );

    t.run(DOTS, Data::new([]));
    assert!(!t.exists(&b));
    assert_eq!(t.read(sub.join("mine.txt")), "mine\n");

    // What is left there is not qc's.
    let recorded = t.files();
    assert!(!recorded.contains_key(uri(&sub)));
    assert!(!recorded.contains_key(uri(&b)));
}

#[cfg(unix)]
#[test]
fn removed_links() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("dots/a")), "a");
    t.mkdir(&root.join("home"));

    let link = "[[systems]]\ntype = \"link\"\npath = \"home/l\"\nlink = \"dots/a\"\n";
    let l = root.join(native("home/l"));
    t.run(link, Data::new([]));
    assert!(t.is_symlink(&l));

    let p = t.plan_with(&["--plan"], "systems = []\n");
    let text = p.text();
    assert!(
        text.contains(&format!("- remove      {} (-> ../dots/a)\n", l.display())),
        "{text}"
    );

    t.run("systems = []\n", Data::new([]));
    assert!(!t.is_symlink(&l));
    assert!(t.is_file(&root.join(native("dots/a"))));
    assert!(t.files().is_empty());
}

#[test]
fn moved_directory() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/a.txt")), "a\n");
    t.mkdir(&root.join(native("home/.config")));
    t.mkdir(&root.join(native("home/xdg")));

    let systems = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"qc://config/app\"\n";

    t.run(systems, Data::new([]));
    let old = root.join(native("home/.config/app/a.txt"));
    assert_eq!(t.files()["qc://config/app/a.txt"].path, uri(&old));

    let moved = Dirs {
        config: root.join(native("home/xdg")),
        ..t.dirs()
    };
    let new = root.join(native("home/xdg/app/a.txt"));

    // Modified at the old path, it stops the move.
    t.write(&old, "mine\n");

    let error = t
        .try_run_in(&moved, &[], systems, Data::new([]))
        .unwrap_err();
    assert!(
        error.contains(&format!("! modified    {}", old.display())),
        "{error}"
    );
    assert!(!t.exists(&new));

    t.try_run_in(&moved, &["--force"], systems, Data::new([]))
        .unwrap();

    assert_eq!(t.read(&new), "a\n");
    assert!(!t.exists(&old));
    assert!(!t.exists(&root.join(native("home/.config/app"))));
    assert!(t.is_dir(&root.join(native("home/.config"))));

    let recorded = t.files();
    assert_eq!(recorded["qc://config/app/a.txt"].path, uri(&new));
    assert_eq!(
        Path::new(&recorded["qc://config/app"].path),
        root.join(native("home/xdg/app"))
    );
    assert_eq!(recorded.len(), 2);
}

/// What the system which failed would have written is not known.
#[test]
fn nothing_is_removed_when_a_system_fails() {
    let t = Fixture::new();
    setup(&t);

    let missing = "[[systems]]\ntype = \"from-db\"\nsystem = \"link\"\nkey = \"links\"\n";
    let fails = DOTS.replace("\"dst\"", "\"qc://missing/dst\"");
    assert_ne!(fails, DOTS);

    let config = empty_config();
    let state = t.db.load().unwrap().into_state(&config, Timestamp::now());

    // Neither one which can't be planned, nor one whose entries can't be read.
    for (systems, data) in [
        (fails.as_str(), Data::new([])),
        (missing, hierarchy("[[links]]\npath = \"a\"\n")),
    ] {
        let (plan, errors) = t
            .build_failing(&t.dirs(), &[], systems, &data, &state)
            .unwrap();

        assert_eq!(errors.len(), 1);
        assert_eq!(plan.units().count(), 0);
        assert!(plan.forget.is_empty());
    }
}
