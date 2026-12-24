use super::*;

const LINKS: &str = r#"
[[systems]]
type = "from-db"
id = "links"
system = "link"
key = "links"
"#;

fn setup() -> Fixture {
    let t = Fixture::new();
    t.write(t.root().join(native("one/x")), "x");
    t.write(t.root().join(native("two/y")), "y");
    t
}

/// Entries copying `one` and `two`, the first of which requires the second.
const COPIES: &str = r#"
[[copies]]
id = "one"
requires = ["two"]
from = "one"
to = "out1"

[[copies]]
id = "two"
from = "two"
to = "out2"
"#;

fn copies(fields: &str, rest: &str) -> String {
    format!(
        "[[systems]]\ntype = \"from-db\"\nsystem = \"copy-dir\"\nkey = \"copies\"\n{fields}\n{rest}"
    )
}

/// Copy `one` to `out3`.
fn copy_requiring(id: &str) -> String {
    format!(
        "[[systems]]\ntype = \"copy-dir\"\nrequires = [\"{id}\"]\nfrom = \"one\"\nto = \"out3\"\n"
    )
}

#[test]
fn entries_are_ordered() {
    let t = setup();
    let root = t.root();

    for id in ["one", "all"] {
        let systems = copies("id = \"all\"", &copy_requiring(id));
        let p = t
            .try_plan(&["--plan"], &systems, hierarchy(COPIES))
            .ok()
            .unwrap();
        assert!(p.plan.schedule.unscheduled.is_empty());

        let stage = |path: &str| {
            let unit = p.unit_for(&root.join(native(path)));
            (unit.system, p.stage_of(unit.id))
        };

        let (one, two, last) = (stage("out1/x"), stage("out2/y"), stage("out3/x"));
        assert_eq!([one.0, two.0, last.0], [Some(0), Some(1), Some(2)]);
        assert!(two.1 < one.1 && one.1 < last.1, "{id}");
    }
}

#[test]
fn entries_wait_for_what_from_db_requires() {
    let t = setup();
    let root = t.root();
    let systems = format!(
        "{}\n[[systems]]\ntype = \"copy-dir\"\nid = \"first\"\nfrom = \"one\"\nto = \"out3\"\n",
        copies("requires = [\"first\"]", "")
    );

    let p = t
        .try_plan(&["--plan"], &systems, hierarchy(COPIES))
        .ok()
        .unwrap();

    let stage = |path: &str| p.stage_of(p.unit_for(&root.join(native(path))).id);
    assert!(stage("out3/x") < stage("out2/y"));
    assert_eq!(p.report.systems[0].requires, ["two", "first"]);
    assert_eq!(p.report.systems[1].requires, ["first"]);
}

#[test]
fn without_entries_what_it_requires_is_waited_for() {
    let t = setup();
    let root = t.root();
    let systems = format!(
        "{}\n[[systems]]\ntype = \"copy-dir\"\nid = \"first\"\nfrom = \"two\"\nto = \"out2\"\n",
        copies(
            "id = \"all\"\nrequires = [\"first\"]",
            &copy_requiring("all")
        )
    );

    let p = t.plan(&["--plan"], &systems);
    let stage = |path: &str| p.stage_of(p.unit_for(&root.join(native(path))).id);
    assert!(stage("out2/y") < stage("out3/x"));
}

#[test]
fn circles_through_entries_are_errors() {
    let t = setup();
    let data = "[[copies]]\nrequires = [\"last\"]\nfrom = \"two\"\nto = \"out2\"\n";
    let last = copy_requiring("all").replace("requires", "id = \"last\"\nrequires");
    let systems = copies("id = \"all\"", &last);

    let error = t
        .try_plan(&["--plan"], &systems, hierarchy(data))
        .err()
        .unwrap();
    assert!(error.contains("last -> all -> last"), "{error}");
}

#[test]
fn ids_shared_with_entries_are_errors() {
    let error = setup()
        .try_plan(&["--plan"], &copies("id = \"two\"", ""), hierarchy(COPIES))
        .err()
        .unwrap();
    assert!(error.contains("the id `two`"), "{error}");
}

#[test]
fn nested_only_for() {
    let t = setup();
    let systems = r#"
[[systems]]
type = "from-db"
system = "only-for"
key = "groups"
"#;
    let data = r#"
[[groups]]

[[groups.systems]]
type = "only-for"

[[groups.systems.systems]]
type = "copy-dir"
from = "one"
to = "out1"
"#;

    t.run(systems, hierarchy(data));
    assert!(t.is_file(&t.root().join(native("out1/x"))));
}

#[test]
fn unreadable_entries_are_errors() {
    let error = setup()
        .try_plan(&["--plan"], LINKS, hierarchy("[[links]]\npath = \"a\"\n"))
        .err()
        .unwrap();
    assert!(error.starts_with("links: "), "{error}");
    assert!(error.contains("hierarchy key `links`"), "{error}");
}

/// Files used to be recorded as written by the `from-db` system itself, before
/// the systems it reads were planned on their own.
#[test]
#[cfg(unix)]
fn files_recorded_for_from_db_are_kept() {
    let t = setup();
    let data = || hierarchy("[[links]]\nid = \"a\"\npath = \"a\"\nlink = \"one/x\"\n");
    let a = t.root().join("a");
    let uri = a.to_str().unwrap();
    t.run(LINKS, data());

    let mut stored = t.db.load().unwrap();
    let file = stored.files.get_mut(uri).unwrap();
    assert_eq!(file.system_type, "link");
    file.system_type = String::from("from-db");
    file.system_id = Some(String::from("links"));
    t.db.save(&stored).unwrap();

    assert_eq!(t.try_run(&[], LINKS, data()), Ok(String::new()));
    assert!(t.is_symlink(&a));

    let files = t.files();
    assert_eq!(files[uri].system_type, "link");
    assert_eq!(files[uri].system_id.as_deref(), Some("a"));
}
