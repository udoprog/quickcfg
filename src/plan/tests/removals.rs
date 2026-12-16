use super::*;

const DOTS: &str = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\n";

fn uri(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Copy `src/a.txt` and `src/sub/b.txt` into `dst`, which qc creates.
fn setup(root: &Path, db: &Db) -> (PathBuf, PathBuf) {
    write(&root.join("src/a.txt"), "a\n");
    write(&root.join("src/sub/b.txt"), "b\n");
    run(root, DOTS, Data::new(None, []), db);

    let (a, b) = (root.join("dst/a.txt"), root.join("dst/sub/b.txt"));
    assert!(a.is_file() && b.is_file());
    (a, b)
}

#[test]
fn removed_at_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();
    let (a, b) = setup(root, &db);
    let sub = root.join("dst/sub");

    fs::remove_dir_all(root.join("src/sub")).unwrap();

    let p = plan_with(root, &["--plan"], DOTS, &db);
    let change = p.change(&b);
    assert_eq!(change.action, Action::Remove);
    assert_eq!(change.new, None);
    assert_eq!(p.change(&sub).action, Action::Remove);
    assert!(p.report.conflicts.is_empty());

    // The directory goes once what is in it is gone.
    let unit = p.unit_for(&sub);
    assert_eq!(unit.depends_on, [p.unit_for(&b).id]);
    assert!(p.stage_of(unit.id) > p.stage_of(p.unit_for(&b).id));

    let text = p.text(TextOptions::default());
    assert!(
        text.contains(&format!(
            "removed (written by qc, but no longer by any system)\n  - remove      {} (2 bytes)\n      │ @@ -1 +0,0 @@\n      │ -b\n",
            b.display()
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

    run(root, DOTS, Data::new(None, []), &db);
    assert!(!b.exists());
    assert!(!sub.exists());
    assert!(a.is_file());

    let recorded = files(&db);
    assert!(!recorded.contains_key(uri(&b)));
    assert!(!recorded.contains_key(uri(&sub)));
    assert!(recorded.contains_key(uri(&a)));

    // Dropping the system removes everything it wrote.
    run(root, "systems = []\n", Data::new(None, []), &db);
    assert!(!root.join("dst").exists());
    assert!(root.join("src/a.txt").is_file());
    assert!(files(&db).is_empty());
}

#[test]
fn removed_by_hand_is_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();
    let (_, b) = setup(root, &db);

    fs::remove_file(&b).unwrap();
    fs::remove_file(root.join("src/sub/b.txt")).unwrap();

    let p = plan_with(root, &["--plan"], DOTS, &db);
    assert!(
        p.report
            .units()
            .all(|u| u.change.as_ref().is_none_or(|c| c.path != b))
    );

    run(root, DOTS, Data::new(None, []), &db);
    assert!(!files(&db).contains_key(uri(&b)));
    // Still copied from `src/sub`, which is empty.
    assert!(root.join("dst/sub").is_dir());
}

#[test]
fn removing_modified() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();
    let (_, b) = setup(root, &db);

    write(&b, "mine\n");
    fs::remove_dir_all(root.join("src/sub")).unwrap();
    write(&root.join("src/c.txt"), "c\n");

    let p = plan_with(root, &["--plan"], DOTS, &db);
    let text = p.text(TextOptions::default());
    assert!(
        text.contains(&format!(
            "- remove      {} (5 bytes) ! modified (changed since qc wrote it)\n",
            b.display()
        )),
        "{text}"
    );
    assert!(
        text.contains("conflict: 1 path(s) marked `!` would be overwritten or removed"),
        "{text}"
    );

    let error = try_run(root, &[], DOTS, Data::new(None, []), &db).unwrap_err();
    assert!(error.starts_with("1 path(s) were changed"), "{error}");
    assert!(
        error.contains(&format!("! modified    {} (5 bytes)", b.display())),
        "{error}"
    );
    assert!(error.contains("│ -mine\n"), "{error}");

    // Nothing is applied.
    assert_eq!(fs::read_to_string(&b).unwrap(), "mine\n");
    assert!(!root.join("dst/c.txt").exists());
    assert!(files(&db).contains_key(uri(&b)));

    let out = try_run(root, &["--force"], DOTS, Data::new(None, []), &db).unwrap();
    assert!(out.contains("overwriting 1 path(s) (--force)"), "{out}");
    assert!(!b.exists());
    assert!(!root.join("dst/sub").exists());
    assert!(root.join("dst/c.txt").is_file());
    assert!(!files(&db).contains_key(uri(&b)));
}

#[test]
fn directory_with_other_files_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();
    let (_, b) = setup(root, &db);
    let sub = root.join("dst/sub");

    write(&sub.join("mine.txt"), "mine\n");
    fs::remove_dir_all(root.join("src/sub")).unwrap();

    let p = plan_with(root, &["--plan"], DOTS, &db);
    assert_eq!(p.change(&b).action, Action::Remove);
    assert!(
        p.report
            .units()
            .all(|u| u.change.as_ref().is_none_or(|c| c.path != sub))
    );

    run(root, DOTS, Data::new(None, []), &db);
    assert!(!b.exists());
    assert_eq!(fs::read_to_string(sub.join("mine.txt")).unwrap(), "mine\n");

    // What is left there is not qc's.
    let recorded = files(&db);
    assert!(!recorded.contains_key(uri(&sub)));
    assert!(!recorded.contains_key(uri(&b)));
}

#[cfg(unix)]
#[test]
fn removed_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("dots/a"), "a");
    fs::create_dir_all(root.join("home")).unwrap();

    let link = "[[systems]]\ntype = \"link\"\npath = \"home/l\"\nlink = \"dots/a\"\n";
    let l = root.join("home/l");
    run(root, link, Data::new(None, []), &db);
    assert!(l.is_symlink());

    let p = plan_with(root, &["--plan"], "systems = []\n", &db);
    let text = p.text(TextOptions::default());
    assert!(
        text.contains(&format!("- remove      {} (-> ../dots/a)\n", l.display())),
        "{text}"
    );

    run(root, "systems = []\n", Data::new(None, []), &db);
    assert!(!l.is_symlink());
    assert!(root.join("dots/a").is_file());
    assert!(files(&db).is_empty());
}

#[test]
fn moved_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("src/a.txt"), "a\n");
    fs::create_dir_all(root.join("home/.config")).unwrap();
    fs::create_dir_all(root.join("home/xdg")).unwrap();

    let systems = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"qc://config/app\"\n";

    run(root, systems, Data::new(None, []), &db);
    let old = root.join("home/.config/app/a.txt");
    assert_eq!(files(&db)["qc://config/app/a.txt"].path, uri(&old));

    let moved = Dirs {
        config: root.join("home/xdg"),
        ..dirs(root)
    };
    let new = root.join("home/xdg/app/a.txt");

    // Modified at the old path, it stops the move.
    write(&old, "mine\n");

    let error = try_run_in(root, &moved, &[], systems, Data::new(None, []), &db).unwrap_err();
    assert!(
        error.contains(&format!("! modified    {}", old.display())),
        "{error}"
    );
    assert!(!new.exists());

    try_run_in(
        root,
        &moved,
        &["--force"],
        systems,
        Data::new(None, []),
        &db,
    )
    .unwrap();

    assert_eq!(fs::read_to_string(&new).unwrap(), "a\n");
    assert!(!old.exists());
    assert!(!root.join("home/.config/app").exists());
    assert!(root.join("home/.config").is_dir());

    let recorded = files(&db);
    assert_eq!(recorded["qc://config/app/a.txt"].path, uri(&new));
    assert_eq!(
        Path::new(&recorded["qc://config/app"].path),
        root.join("home/xdg/app")
    );
    assert_eq!(recorded.len(), 2);
}
