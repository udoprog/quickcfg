use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use sqll::{Connection, Migrations};
use terrarium::{Filesystem, Memory};

use super::{Db, Legacy, MIGRATIONS, SCHEMA};
use crate::Timestamp;
use crate::state::{DiskState, FileKind, FileRecord, Hashed};

fn at(millis: u64) -> Timestamp {
    Timestamp::from_millis(millis).unwrap()
}

fn state() -> DiskState {
    DiskState {
        last_update: BTreeMap::from([("git".to_owned(), at(1_700_000_000_000))]),
        once: BTreeMap::from([("rustup".to_owned(), at(1_700_000_000_001))]),
        hashes: BTreeMap::from([
            (
                "install/dnf".to_owned(),
                Hashed {
                    hash: 42,
                    updated: at(1_700_000_000_002),
                },
            ),
            (
                "template/.vimrc".to_owned(),
                Hashed {
                    hash: u64::MAX,
                    updated: at(1_700_000_000_003),
                },
            ),
        ]),
        files: BTreeMap::new(),
        forgotten: Default::default(),
        path_entries: None,
    }
}

const STATE_YML: &str = "\
last_update:
  git: 1700000000000
once:
  rustup: 1700000000001
hashes:
  install/dnf:
    hash: 42
    updated: 1700000000002
  template/.vimrc:
    hash: 18446744073709551615
    updated: 1700000000003
";

fn rows(c: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = c.prepare(sql).unwrap();
    let mut out = Vec::new();

    while let Some(row) = stmt.next::<String>().unwrap() {
        out.push(row);
    }

    out
}

/// Every table, column, index and constraint, other than how it is written.
fn schema(c: &Connection) -> Vec<String> {
    let mut out = rows(
        c,
        "SELECT json_array(t.name, t.wr, t.strict, c.cid, c.name, c.type, c.\"notnull\", c.dflt_value, c.pk)
         FROM pragma_table_list AS t, pragma_table_xinfo(t.name) AS c
         WHERE t.schema = 'main' AND t.name NOT LIKE 'sqlite_%'
         UNION ALL
         SELECT json_array(t.name, i.name, i.\"unique\", i.origin, i.partial)
         FROM pragma_table_list AS t, pragma_index_list(t.name) AS i
         WHERE t.schema = 'main' AND t.name NOT LIKE 'sqlite_%'
         UNION ALL
         SELECT json_array(type, name, tbl_name) FROM sqlite_schema
         ORDER BY 1",
    );

    // Comments and whitespace aside, for what the pragmas leave out (checks).
    let sql = "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name";

    for text in rows(c, sql) {
        let text = text
            .lines()
            .map(|line| line.split("--").next().unwrap())
            .collect::<String>();
        out.push(text.split_whitespace().collect());
    }

    out
}

#[test]
fn schema_is_what_migrations_lead_to() {
    let fresh = Connection::open_in_memory().unwrap();
    super::migrate(&fresh).unwrap();

    let migrated = Connection::open_in_memory().unwrap();
    Migrations::new()
        .run(&migrated, MIGRATIONS.iter().copied())
        .unwrap();

    assert_eq!(schema(&fresh), schema(&migrated));

    let ids = MIGRATIONS.iter().map(|(id, _)| *id).collect::<Vec<_>>();
    let sql = "SELECT id FROM migrations ORDER BY id";
    assert_eq!(rows(&fresh, sql), ids);
    assert_eq!(rows(&migrated, sql), ids);

    // Running them again is a no-op.
    super::migrate(&fresh).unwrap();
    assert_eq!(schema(&fresh), schema(&migrated));
}

#[test]
fn hashes_of_templates_are_deleted() {
    let id = "2026-12-24-00-template-hashes";
    let c = Connection::open_in_memory().unwrap();
    let before = MIGRATIONS.iter().copied().filter(|(m, _)| *m < id);
    Migrations::new().run(&c, before).unwrap();

    c.execute(
        "INSERT INTO hashes (id, hash, updated)
         VALUES ('copy-template/1f', 1, 1), ('install/dnf', 2, 2)",
    )
    .unwrap();

    super::migrate(&c).unwrap();
    assert_eq!(rows(&c, "SELECT id FROM hashes"), ["install/dnf"]);
}

#[test]
fn separators_at_the_end_are_removed() {
    let id = "2026-12-24-01-trailing-separators";
    let c = Connection::open_in_memory().unwrap();
    let before = MIGRATIONS.iter().copied().filter(|(m, _)| *m < id);
    Migrations::new().run(&c, before).unwrap();

    c.execute(
        r"INSERT INTO files (uri, path, kind, system_index, system_type, updated) VALUES
         ('/a/', '/a/', 'directory', 0, 'copy-dir', 1),
         ('/a/file', '/a/file', 'file', 0, 'copy-dir', 1),
         ('/newer-dir', '/newer-dir', 'symlink', 0, 'link', 1),
         ('/newer-dir/', '/newer-dir/', 'directory', 0, 'copy-dir', 2),
         ('/newer-link', '/newer-link', 'symlink', 0, 'link', 2),
         ('/newer-link/', '/newer-link/', 'directory', 0, 'copy-dir', 1),
         ('/unknown', '/unknown', 'symlink', 0, 'link', 1),
         ('/unknown/', '/unknown/', 'directory', 0, 'copy-dir', 1),
         ('/name\', '/name\', 'directory', 0, 'copy-dir', 1),
         ('/last\', '/last\', 'symlink', 0, 'link', 2),
         ('/last\/', '/last\/', 'directory', 0, 'copy-dir', 1),
         ('/other', '/other', 'symlink', 0, 'link', 1),
         ('/other\', '/other\', 'symlink', 0, 'link', 2),
         ('/other\/', '/other\/', 'directory', 0, 'copy-dir', 1),
         ('C:\b\', 'C:\b\', 'directory', 0, 'copy-dir', 1),
         ('C:\both\', 'C:\both\', 'directory', 0, 'copy-dir', 1),
         ('C:\both/', 'C:\both/', 'directory', 0, 'link-dir', 2),
         ('qc://home/c', '/h/c/', 'directory', 0, 'copy-dir', 1)",
    )
    .unwrap();

    super::migrate(&c).unwrap();

    let sql = "SELECT concat_ws(' ', uri, path, kind) FROM files ORDER BY uri";
    let expected = [
        "/a /a directory",
        "/a/file /a/file file",
        "/last\\ /last\\ symlink",
        "/name\\ /name\\ directory",
        "/newer-dir /newer-dir directory",
        "/newer-link /newer-link symlink",
        "/other /other symlink",
        "/other\\ /other\\ symlink",
        "C:\\b C:\\b directory",
        "C:\\both C:\\both directory",
        "qc://home/c /h/c directory",
    ];
    assert_eq!(rows(&c, sql), expected);
}

#[test]
fn every_migration_is_listed_in_order() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations");
    let mut files = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    files.sort();

    let schema = files.remove(0);
    assert_eq!(
        fs::read_to_string(format!("{dir}/{schema}")).unwrap(),
        SCHEMA
    );

    let ids = MIGRATIONS.iter().map(|(id, _)| format!("{id}.sql"));
    assert_eq!(files, ids.collect::<Vec<_>>());
}

#[test]
fn every_kind_round_trips() {
    let db = Db::snapshot("/nonexistent/qc.db".as_ref()).unwrap();
    assert_eq!(db.load().unwrap(), DiskState::default());

    let state = state();
    db.save(&state).unwrap();
    assert_eq!(db.load().unwrap(), state);

    // Saving again replaces what is stored under the same name.
    let mut newer = DiskState::default();
    newer
        .last_update
        .insert("git".to_owned(), at(1_800_000_000_000));
    db.save(&newer).unwrap();

    let mut expected = state;
    expected.last_update.extend(newer.last_update);
    assert_eq!(db.load().unwrap(), expected);
}

#[test]
fn path_entries_round_trip() {
    let db = Db::snapshot("/nonexistent/qc.db".as_ref()).unwrap();

    let entries = |entries: &[&str]| DiskState {
        path_entries: Some(entries.iter().map(|e| e.to_string()).collect()),
        ..DiskState::default()
    };

    let both = entries(&["%USERPROFILE%\\.cargo\\bin", "C:\\tools"]);
    db.save(&both).unwrap();
    assert_eq!(db.load().unwrap(), both);

    // A state without them leaves them as they are.
    db.save(&DiskState::default()).unwrap();
    assert_eq!(db.load().unwrap(), both);

    // Saving them replaces them all, in their new order.
    let one = entries(&["C:\\tools"]);
    db.save(&one).unwrap();
    assert_eq!(db.load().unwrap(), one);

    db.save(&entries(&[])).unwrap();
    assert_eq!(db.load().unwrap(), DiskState::default());
}

#[test]
fn files_round_trip() {
    let db = Db::snapshot("/nonexistent/qc.db".as_ref()).unwrap();

    let file = FileRecord {
        path: "/h/.vimrc".to_owned(),
        kind: FileKind::File,
        checksum: Some("ab".repeat(32)),
        system_index: 2,
        system_id: Some("dots".to_owned()),
        system_type: "copy-dir".to_owned(),
        source: Some("home/.vimrc".to_owned()),
        updated: at(1_700_000_000_004),
    };

    let dir = FileRecord {
        path: "/opt/a".to_owned(),
        kind: FileKind::Directory,
        checksum: None,
        system_index: 0,
        system_id: None,
        system_type: "path".to_owned(),
        source: None,
        updated: at(1_700_000_000_005),
    };

    let mut state = DiskState::default();
    state
        .files
        .insert("qc://home/.vimrc".to_owned(), file.clone());
    state.files.insert("/opt/a".to_owned(), dir);
    db.save(&state).unwrap();
    assert_eq!(db.load().unwrap(), state);

    // A rewrite replaces the row.
    let link = FileRecord {
        kind: FileKind::Symlink,
        checksum: Some("cd".repeat(32)),
        updated: at(1_700_000_000_006),
        ..file
    };

    let mut newer = DiskState::default();
    newer.files.insert("qc://home/.vimrc".to_owned(), link);
    db.save(&newer).unwrap();
    state.files.extend(newer.files);
    assert_eq!(db.load().unwrap(), state);

    // Unknown kinds are refused by the database.
    let error =
        db.c.execute("UPDATE files SET kind = 'fifo' WHERE uri = '/opt/a'")
            .unwrap_err();
    assert!(error.to_string().contains("CHECK"), "{error}");
}

#[test]
fn forgotten_files_are_deleted() {
    let db = Db::snapshot("/nonexistent/qc.db".as_ref()).unwrap();

    let file = |path: &str| FileRecord {
        path: path.to_owned(),
        kind: FileKind::File,
        checksum: Some("ab".repeat(32)),
        system_index: 0,
        system_id: None,
        system_type: "copy-dir".to_owned(),
        source: None,
        updated: at(1_700_000_000_004),
    };

    let mut state = DiskState::default();
    state
        .files
        .insert("qc://config/a".to_owned(), file("/h/.config/a"));
    state
        .files
        .insert("qc://config/b".to_owned(), file("/h/.config/b"));
    db.save(&state).unwrap();

    // Only deleted while still recorded at the forgotten path.
    let mut forget = DiskState::default();
    forget
        .forgotten
        .insert(("qc://config/a".to_owned(), "/h/.config/a".to_owned()));
    forget
        .forgotten
        .insert(("qc://config/b".to_owned(), "/h/old/b".to_owned()));
    db.save(&forget).unwrap();

    let files = db.load().unwrap().files;
    assert_eq!(files.keys().collect::<Vec<_>>(), ["qc://config/b"]);

    // Moved: the row written at the new path stays.
    let mut moved = DiskState::default();
    moved
        .files
        .insert("qc://config/b".to_owned(), file("/h/xdg/b"));
    moved
        .forgotten
        .insert(("qc://config/b".to_owned(), "/h/.config/b".to_owned()));
    db.save(&moved).unwrap();
    assert_eq!(db.load().unwrap().files["qc://config/b"].path, "/h/xdg/b");
}

#[test]
fn state_yml_is_imported_then_removed() {
    let dir = tempfile::tempdir().unwrap();
    let files = Filesystem::from(Memory::new());
    let yml = Path::new(".state.yml");
    // Hashes of templates are not imported.
    let text = format!("{STATE_YML}  copy-template/1f:\n    hash: 1\n    updated: 1700000000004\n");
    files.write(yml, text).unwrap();

    let path = dir.path().join("qc.db");
    let db = Db::open(&path).unwrap();
    assert!(matches!(
        db.import(&files, yml, false).unwrap(),
        Legacy::Imported
    ));
    assert!(!files.exists(yml));
    drop(db);

    let db = Db::open(&path).unwrap();
    assert_eq!(db.load().unwrap(), state());
    assert!(matches!(
        db.import(&files, yml, false).unwrap(),
        Legacy::Missing
    ));
}

#[test]
fn invalid_state_yml_is_left_alone() {
    let files = Filesystem::from(Memory::new());
    let yml = Path::new(".state.yml");
    files.write(yml, "last_update: [").unwrap();

    let db = Db::memory();
    assert!(matches!(
        db.import(&files, yml, false).unwrap(),
        Legacy::Invalid(..)
    ));
    assert!(files.exists(yml));
    assert_eq!(db.load().unwrap(), DiskState::default());
}

#[test]
fn snapshot_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let files = Filesystem::from(Memory::new());
    let yml = Path::new(".state.yml");
    let path = dir.path().join("qc.db");

    // Without a database, none is created.
    files.write(yml, STATE_YML).unwrap();
    let db = Db::snapshot(&path).unwrap();
    assert!(matches!(
        db.import(&files, yml, true).unwrap(),
        Legacy::Imported
    ));
    assert_eq!(db.load().unwrap(), state());
    drop(db);
    assert!(!path.exists());
    assert_eq!(files.read_to_string(yml).unwrap(), STATE_YML);

    // With one, it is read but not changed.
    let mut stored = DiskState::default();
    stored.once.insert("stored".to_owned(), at(1));
    Db::open(&path).unwrap().save(&stored).unwrap();
    let before = fs::read(&path).unwrap();

    let db = Db::snapshot(&path).unwrap();
    assert_eq!(db.load().unwrap(), stored);
    assert!(matches!(
        db.import(&files, yml, true).unwrap(),
        Legacy::Imported
    ));
    db.save(&state()).unwrap();
    drop(db);

    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(files.read_to_string(yml).unwrap(), STATE_YML);
}

#[test]
fn snapshot_of_an_empty_file_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("qc.db");

    fs::write(&path, "").unwrap();
    let db = Db::snapshot(&path).unwrap();
    assert_eq!(db.load().unwrap(), DiskState::default());
    db.save(&state()).unwrap();
    assert_eq!(db.load().unwrap(), state());
    drop(db);

    assert_eq!(fs::read(&path).unwrap(), b"");
}
