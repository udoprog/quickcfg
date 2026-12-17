use super::*;
use crate::state::FileKind;
use crate::testing::printed;
use crate::{Config, Db, Dirs};
use clap::Parser;
use fanfare::Meaning;
use fanfare::testing::{DescribedResult, Outcome, Recorder};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use terrarium::RealFs;

#[derive(Deserialize)]
struct Systems {
    systems: Vec<System>,
}

struct Planned {
    plan: Plan,
    report: Report,
}

fn plan(root: &Path, args: &[&str], systems: &str) -> Planned {
    try_plan(root, args, systems, Data::new(None, [])).unwrap()
}

/// Plan, returning the first system error.
fn try_plan(root: &Path, args: &[&str], systems: &str, data: Data) -> Result<Planned, String> {
    let config = Config::default();
    let state = State::new(&config, Timestamp::now());
    let plan = build(root, args, systems, &data, &state)?;
    let report = plan.report(&RealFs, &data, &state).unwrap();
    Ok(Planned { plan, report })
}

fn build(
    root: &Path,
    args: &[&str],
    systems: &str,
    data: &Data,
    state: &State<'_>,
) -> Result<Plan, String> {
    build_in(root, &dirs(root), args, systems, data, state)
}

fn build_in(
    root: &Path,
    dirs: &Dirs,
    args: &[&str],
    systems: &str,
    data: &Data,
    state: &State<'_>,
) -> Result<Plan, String> {
    let opts = Opts::try_parse_from(["qc"].iter().chain(args)).unwrap();
    let facts = Facts::new([]);
    let packages = <packages::Provider as Default>::default();
    let allocator = UnitAllocator::default();
    let file_system = FileSystem::new(&RealFs, &root.join(".state"), &allocator, data);
    let git_system = git::setup().unwrap();
    let systems = toml::from_str::<Systems>(systems).unwrap().systems;
    let systems = systems.iter().collect::<Vec<_>>();

    let (plan, errors) = Plan::build(
        &systems,
        PlanInput {
            root,
            dirs: Some(dirs),
            facts: &facts,
            data,
            environment: &HashMap::from([("HOME".to_string(), "/home/me".to_string())]),
            packages: &packages,
            allocator: &allocator,
            file_system: &file_system,
            state,
            now: state.now,
            opts: &opts,
            git_system: &*git_system,
            scope: &Recorder::new(),
        },
    )
    .unwrap();

    if let Some(e) = errors.first() {
        return Err(format!("{}: {:#}", e.system, e.error));
    }

    file_system.validate().unwrap();
    Ok(plan)
}

fn config() -> Config {
    Config {
        package_refresh: std::time::Duration::from_secs(3600),
        ..Config::default()
    }
}

/// Plan with the state stored in `db`.
fn plan_with(root: &Path, args: &[&str], systems: &str, db: &Db) -> Planned {
    let config = config();
    let state = db.load().unwrap().into_state(&config, Timestamp::now());
    let data = Data::new(None, []);
    let plan = build(root, args, systems, &data, &state).unwrap();
    let report = plan.report(&RealFs, &data, &state).unwrap();
    Planned { plan, report }
}

/// Plan and run every unit stage by stage, with the state stored in `db`.
fn run(root: &Path, systems: &str, data: Data, db: &Db) {
    try_run(root, &[], systems, data, db).unwrap();
}

/// Plan, check and run, returning what the check wrote, or the error it
/// stopped with and what it wrote.
fn try_run(
    root: &Path,
    args: &[&str],
    systems: &str,
    data: Data,
    db: &Db,
) -> Result<String, String> {
    try_run_in(root, &dirs(root), args, systems, data, db)
}

fn try_run_in(
    root: &Path,
    dirs: &Dirs,
    args: &[&str],
    systems: &str,
    data: Data,
    db: &Db,
) -> Result<String, String> {
    let config = config();
    let mut state = db.load().unwrap().into_state(&config, Timestamp::now());
    let plan = build_in(root, dirs, args, systems, &data, &state).unwrap();
    assert!(plan.schedule.unscheduled.is_empty());

    let check = plan.check(&RealFs, &data, &state).unwrap();
    let recorder = Recorder::new();
    let result = check.guard(args.contains(&"--force"), &recorder);
    let out = printed(&recorder.end());

    if let Err(error) = result {
        return Err(format!("{error:#}\n{out}"));
    }

    check.record(&mut state);
    execute(plan, &config, &data, &mut state, &Recorder::new()).unwrap();

    if let Some(state) = state.serialize() {
        db.save(&state).unwrap();
    }

    Ok(out)
}

/// Run every unit of `plan`, reporting to `scope`.
fn execute(
    plan: Plan,
    config: &Config,
    data: &Data,
    state: &mut State<'_>,
    scope: &Scope,
) -> Result<(), Error> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();

    let packages = <packages::Provider as Default>::default();
    let git_system = git::setup().unwrap();
    let now = state.now;

    plan.execute(Execute {
        fs: &RealFs,
        pool: &pool,
        config,
        now,
        data,
        packages: &packages,
        state,
        git_system: &*git_system,
        scope,
    })
}

fn files(db: &Db) -> BTreeMap<String, FileRecord> {
    db.load().unwrap().files
}

fn sha256(content: &str) -> Option<String> {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(content);
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

impl Planned {
    /// The report as it is printed, with its warnings last.
    fn text(&self) -> String {
        let recorder = Recorder::new();
        self.report.print(&recorder);
        printed(&recorder.end())
    }

    fn change(&self, path: &Path) -> &Change {
        self.report
            .units()
            .filter_map(|u| u.change.as_ref())
            .find(|c| c.path == path)
            .unwrap_or_else(|| panic!("no change for {}", path.display()))
    }

    fn unit_for(&self, path: &Path) -> &UnitReport {
        self.report
            .units()
            .find(|u| u.change.as_ref().is_some_and(|c| c.path == path))
            .unwrap()
    }

    fn stage_of(&self, id: UnitId) -> usize {
        self.report
            .stages
            .iter()
            .position(|s| s.units.iter().any(|u| u.id == id))
            .unwrap()
    }
}

/// The user's directories, under `<root>/home`.
fn dirs(root: &Path) -> Dirs {
    let home = root.join("home");

    Dirs {
        bin: Some(home.join(".local/bin")),
        data: home.join(".local/share"),
        cache: home.join(".cache"),
        config: home.join(".config"),
        home,
    }
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }

    fs::write(path, content).unwrap();
}

fn sync_mtime(from: &Path, to: &Path) {
    let modified = fs::metadata(from).unwrap().modified().unwrap();
    FileSystem::touch(&RealFs, to, &modified).unwrap();
}

fn age(path: &Path) {
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    FileSystem::touch(&RealFs, path, &old).unwrap();
}

#[test]
fn copy_dir_actions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (src, dst) = (root.join("src"), root.join("dst"));

    write(&src.join("new.txt"), "new\n");
    write(&src.join("changed.txt"), "one\ntwo\n");
    write(&dst.join("changed.txt"), "one\n");
    write(&src.join("same.txt"), "same\n");
    write(&dst.join("same.txt"), "same\n");
    sync_mtime(&src.join("same.txt"), &dst.join("same.txt"));
    write(&src.join("stale.txt"), "stale\n");
    write(&dst.join("stale.txt"), "stale\n");
    age(&dst.join("stale.txt"));
    age(&dst.join("changed.txt"));
    write(&src.join("sub/deep.txt"), "deep\n");

    let p = plan(
        root,
        &["--plan"],
        "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\n",
    );

    assert_eq!(p.change(&dst.join("new.txt")).action, Action::Create);
    assert_eq!(p.change(&dst.join("stale.txt")).action, Action::Touch);
    assert_eq!(p.change(&dst.join("sub")).action, Action::Create);
    assert_eq!(p.change(&dst.join("sub/deep.txt")).action, Action::Create);
    assert_eq!(p.report.systems[0].unchanged, [dst.join("same.txt")]);

    let changed = p.change(&dst.join("changed.txt"));
    assert_eq!(changed.action, Action::Update);
    assert_eq!(changed.old.as_ref().unwrap().size, Some(4));
    assert_eq!(changed.new.as_ref().unwrap().size, Some(8));
    assert_eq!(
        changed.content,
        Some(Content::Text {
            old: Some("one\n".into()),
            new: "one\ntwo\n".into()
        })
    );

    let mkdir = p.unit_for(&dst.join("sub"));
    let deep = p.unit_for(&dst.join("sub/deep.txt"));
    assert_eq!(deep.depends_on, [mkdir.id]);
    assert!(p.stage_of(mkdir.id) < p.stage_of(deep.id));

    assert_eq!(p.report.summary.get(&Action::Create), Some(&3));
    assert_eq!(p.report.summary.get(&Action::Unchanged), Some(&1));

    // Planning changes nothing.
    assert!(!dst.join("new.txt").exists());
    assert!(!dst.join("sub").exists());
    assert_eq!(
        fs::read_to_string(dst.join("changed.txt")).unwrap(),
        "one\n"
    );
}

#[test]
fn template_diff() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    write(&root.join("src/t.txt"), "a\n{{#if true}}yes{{/if}}\n");
    write(&root.join("dst/t.txt"), "a\nno\n");
    age(&root.join("dst/t.txt"));

    let p = plan(
        root,
        &["--plan"],
        "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\ntemplates = true\n",
    );

    let change = p.change(&root.join("dst/t.txt"));
    assert_eq!(change.action, Action::Update);
    assert_eq!(
        change.content,
        Some(Content::Text {
            old: Some("a\nno\n".into()),
            new: "a\nyes\n".into()
        })
    );

    // The diff follows the line which names the file.
    let text = p.text();
    let path = root.join("dst/t.txt").display().to_string();
    assert!(
        text.contains(&format!(
            "(not written by qc)\ndiff {path}\n-a\n-no\n+a\n+yes\n"
        )),
        "{text}"
    );

    // What the parts mean decides their colour.
    let recorder = Recorder::new();
    p.report.text().print(&recorder);
    let described = recorder.end();
    let diff = described.diff();
    assert_eq!(diff.path(), path);
    assert_eq!(diff.old_text(), Some("a\nno\n"));
    assert_eq!(diff.new_text(), Some("a\nyes\n"));

    // The lines before the diff name the file.
    let [DescribedResult::List(list), DescribedResult::Diff(_), ..] = &described.results()[..]
    else {
        panic!("a list and then the diff");
    };
    assert!(list.marked(Meaning::Emphasis).contains(&"~ update     "));
    assert!(
        list.marked(Meaning::Path)
            .iter()
            .any(|p| p.ends_with("t.txt"))
    );
}

#[test]
fn templates_checked_when_fresh() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // The destination is as new as the template, so it would not be rendered.
    write(&root.join("src/t.txt"), "{{#if true}}broken\n");
    write(&root.join("dst/t.txt"), "broken\n");
    sync_mtime(&root.join("src/t.txt"), &root.join("dst/t.txt"));

    let systems =
        "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\ntemplates = true\n";
    let error = try_plan(root, &["--plan"], systems, Data::new(None, []))
        .err()
        .unwrap();
    assert!(error.contains("t.txt"), "{error}");

    write(&root.join("src/t.txt"), "# quickcfg: name\n");
    sync_mtime(&root.join("src/t.txt"), &root.join("dst/t.txt"));
    let error = try_plan(root, &["--plan"], systems, Data::new(None, []))
        .err()
        .unwrap();
    assert!(error.contains("missing key `name`"), "{error}");
}

fn hierarchy(toml: &str) -> Data {
    Data::new(None, [toml::from_str(toml).unwrap()])
}

#[test]
fn jinja_templates() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    write(
        &root.join("src/new.txt"),
        "{{ git.email }} {{ env.HOME }}\n{% for h in all.hobbies %}\n- {{ h }}\n{% endfor %}\n",
    );
    write(&root.join("src/same.txt"), "{{ git.email }}\n");
    write(&root.join("dst/same.txt"), "me@example.com\n");
    write(&root.join("src/changed.txt"), "<{{ git.email }}>\n");
    write(&root.join("dst/changed.txt"), "old\n");

    let systems =
        "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\ntemplates = \"jinja\"\n";
    let data = || hierarchy("hobbies = [\"a\", \"b\"]\n\n[git]\nemail = \"me@example.com\"\n");
    let p = try_plan(root, &["--plan"], systems, data()).unwrap();

    let new = p.change(&root.join("dst/new.txt"));
    assert_eq!(new.action, Action::Create);
    assert_eq!(
        new.content,
        Some(Content::Text {
            old: None,
            new: "me@example.com /home/me\n- a\n- b\n".into()
        })
    );

    let changed = p.change(&root.join("dst/changed.txt"));
    assert_eq!(changed.action, Action::Update);
    assert_eq!(
        changed.content,
        Some(Content::Text {
            old: Some("old\n".into()),
            new: "<me@example.com>\n".into()
        })
    );

    assert_eq!(p.report.systems[0].unchanged, [root.join("dst/same.txt")]);

    write(&root.join("src/same.txt"), "{{ git.emial }}\n");
    let error = try_plan(root, &["--plan"], systems, data()).err().unwrap();
    assert!(error.contains("same.txt"), "{error}");
}

#[test]
fn text_shows_whole_diffs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let long = (0..100).map(|n| format!("{n}\n")).collect::<String>();
    write(&root.join("src/long.txt"), &long);

    let p = plan(
        root,
        &["--plan"],
        "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\n",
    );

    // fanfare cuts a long diff in a terminal, so it is given all of it.
    let short = p.text();
    assert!(short.contains("+ create"), "{short}");
    assert!(
        short.contains(&format!(
            "diff {}\n+0\n",
            root.join("dst/long.txt").display()
        )),
        "{short}"
    );
    assert!(short.contains("\n+99\n"), "{short}");

    assert!(
        short.contains("stages\n├─ 1 parallel (1 unit(s))\n"),
        "{short}"
    );
    assert!(
        short.contains("\n└─ 2 parallel (1 unit(s))\n   └─ #1 create "),
        "{short}"
    );
    assert!(
        short.contains("summary: 2 unit(s) in 2 stage(s); 2 create"),
        "{short}"
    );
}

#[test]
fn dot_graph() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    write(&root.join("one/sub/x"), "x");
    write(&root.join("two/y"), "y");

    let systems = r#"
[[systems]]
type = "copy-dir"
id = "first"
from = "one"
to = "out1"

[[systems]]
type = "copy-dir"
requires = ["first"]
from = "two"
to = "out2"
"#;
    let p = plan(root, &["--plan"], systems);

    let mut dot = Vec::new();
    p.report.write_dot(&mut dot).unwrap();
    let dot = String::from_utf8(dot).unwrap();

    assert!(dot.starts_with("digraph quickcfg {\n"), "{dot}");
    assert!(dot.contains("subgraph cluster_0 {"), "{dot}");
    assert!(dot.contains("subgraph cluster_1 {"), "{dot}");

    let mkdir = p.unit_for(&root.join("out1/sub"));
    let x = p.unit_for(&root.join("out1/sub/x"));
    assert!(
        dot.contains(&format!("u{} -> u{};", mkdir.id, x.id)),
        "{dot}"
    );
    assert!(dot.contains("fillcolor=palegreen"), "{dot}");
    assert!(dot.contains("shape=diamond"), "{dot}");
}

#[cfg(unix)]
#[test]
fn link_actions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    write(&root.join("dots/a"), "a");
    write(&root.join("dots/b"), "b");
    fs::create_dir_all(root.join("home")).unwrap();
    std::os::unix::fs::symlink("../dots/a", root.join("home/a")).unwrap();
    std::os::unix::fs::symlink("wrong", root.join("home/b")).unwrap();

    let systems = r#"
[[systems]]
type = "link-dir"
from = "dots"
to = "home"

[[systems]]
type = "link"
path = "home/c"
link = "dots/a"
"#;
    let p = plan(root, &["--plan", "--force"], systems);

    assert_eq!(p.report.systems[0].unchanged, [root.join("home/a")]);

    let b = p.change(&root.join("home/b"));
    assert_eq!(b.action, Action::Relink);
    assert_eq!(b.old.as_ref().unwrap().link, Some(PathBuf::from("wrong")));
    assert_eq!(
        b.new.as_ref().unwrap().link,
        Some(PathBuf::from("../dots/b"))
    );

    let c = p.change(&root.join("home/c"));
    assert_eq!(c.action, Action::Link);
    assert_eq!(
        c.new.as_ref().unwrap().link,
        Some(PathBuf::from("../dots/a"))
    );
}

#[test]
fn requires_orders_systems() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    write(&root.join("one/x"), "x");
    write(&root.join("two/y"), "y");

    let systems = r#"
[[systems]]
type = "copy-dir"
id = "first"
from = "one"
to = "out1"

[[systems]]
type = "copy-dir"
requires = ["first"]
from = "two"
to = "out2"
"#;
    let p = plan(root, &["--plan"], systems);

    let x = p.unit_for(&root.join("out1/x"));
    let y = p.unit_for(&root.join("out2/y"));
    assert_eq!(x.system, Some(0));
    assert_eq!(y.system, Some(1));
    assert!(p.stage_of(x.id) < p.stage_of(y.id));
    assert!(p.plan.schedule.unscheduled.is_empty());

    let json = serde_json::to_value(&p.report).unwrap();
    assert_eq!(json["summary"]["create"], 4);
    assert_eq!(json["systems"][1]["requires"][0], "first");
}

#[test]
fn records_copy_dir() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("src/a.txt"), "a\n");
    write(&root.join("src/sub/b.txt"), "b\n");
    fs::create_dir_all(root.join("home")).unwrap();

    let systems =
        "[[systems]]\ntype = \"copy-dir\"\nid = \"dots\"\nfrom = \"src\"\nto = \"qc://home/dst\"\n";
    run(root, systems, Data::new(None, []), &db);

    let files = files(&db);
    let uris = files.keys().map(String::as_str).collect::<Vec<_>>();
    assert_eq!(
        uris,
        [
            "qc://home/dst",
            "qc://home/dst/a.txt",
            "qc://home/dst/sub",
            "qc://home/dst/sub/b.txt",
        ]
    );

    let a = &files["qc://home/dst/a.txt"];
    let path = root.join("home/dst/a.txt");
    assert_eq!(a.path, path.to_str().unwrap());
    assert_eq!(a.kind, FileKind::File);
    assert_eq!(a.checksum, sha256("a\n"));
    assert_eq!(a.system_index, 0);
    assert_eq!(a.system_id.as_deref(), Some("dots"));
    assert_eq!(a.system_type, "copy-dir");
    assert_eq!(a.source.as_deref(), Some("src/a.txt"));

    let sub = &files["qc://home/dst/sub"];
    assert_eq!(sub.kind, FileKind::Directory);
    assert_eq!(sub.checksum, None);
    assert_eq!(sub.source, None);
}

#[test]
fn records_rewrites() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("src/a.txt"), "one\n");
    write(&root.join("src/b.txt"), "b\n");

    let systems = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\n";
    run(root, systems, Data::new(None, []), &db);

    let before = files(&db);
    let a = root.join("dst/a.txt");
    let uri = a.to_str().unwrap();
    assert_eq!(before[uri].checksum, sha256("one\n"));

    // Nothing is written, so nothing is recorded.
    run(root, systems, Data::new(None, []), &db);
    assert_eq!(files(&db), before);

    write(&root.join("src/a.txt"), "two\n");
    age(&a);
    run(root, systems, Data::new(None, []), &db);

    let after = files(&db);
    assert_eq!(after.len(), before.len());
    assert_eq!(after[uri].checksum, sha256("two\n"));
    assert!(after[uri].updated >= before[uri].updated);

    let b = root.join("dst/b.txt");
    let b = b.to_str().unwrap();
    assert_eq!(after[b], before[b]);
}

#[test]
fn records_templates() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("hbs/t.txt"), "# quickcfg: name\nhi {{name}}\n");
    write(&root.join("jinja/t.txt"), "hi {{ name }}\n");
    fs::create_dir_all(root.join("home/.config")).unwrap();

    let systems = r#"
[[systems]]
type = "copy-dir"
from = "hbs"
to = "qc://config/hbs"
templates = "handlebars"

[[systems]]
type = "copy-dir"
from = "jinja"
to = "out"
templates = "jinja"
"#;
    run(root, systems, hierarchy("name = \"you\"\n"), &db);
    let recorded = files(&db);

    let hbs = &recorded["qc://config/hbs/t.txt"];
    assert_eq!(
        fs::read_to_string(&hbs.path).unwrap(),
        "# quickcfg: name\nhi you\n"
    );
    assert_eq!(hbs.kind, FileKind::File);
    assert_eq!(hbs.checksum, sha256("# quickcfg: name\nhi you\n"));
    assert_eq!(hbs.source.as_deref(), Some("hbs/t.txt"));
    assert_eq!(hbs.system_index, 0);

    let out = root.join("out/t.txt");
    let jinja = &recorded[out.to_str().unwrap()];
    assert_eq!(jinja.path, out.to_str().unwrap());
    assert_eq!(jinja.checksum, sha256("hi you\n"));
    assert_eq!(jinja.source.as_deref(), Some("jinja/t.txt"));
    assert_eq!(jinja.system_index, 1);
    assert_eq!(jinja.system_type, "copy-dir");

    // An edit to a rendered template is only touched while the template
    // renders the same, so what was written stays recorded.
    let path = Path::new(&hbs.path);
    age(path);
    run(root, systems, hierarchy("name = \"you\"\n"), &db);
    let hbs = files(&db)["qc://config/hbs/t.txt"].clone();
    assert_eq!(hbs.checksum, sha256("# quickcfg: name\nhi you\n"));

    fs::write(&hbs.path, "edited\n").unwrap();
    age(Path::new(&hbs.path));
    run(root, systems, hierarchy("name = \"you\"\n"), &db);
    assert_eq!(fs::read_to_string(&hbs.path).unwrap(), "edited\n");
    assert_eq!(files(&db)["qc://config/hbs/t.txt"], hbs);
}

#[cfg(unix)]
#[test]
fn records_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("dots/a"), "a");
    write(&root.join("copied/f"), "f");
    std::os::unix::fs::symlink("f", root.join("copied/l")).unwrap();
    fs::create_dir_all(root.join("home")).unwrap();

    let systems = r#"
[[systems]]
type = "link-dir"
from = "dots"
to = "qc://home"

[[systems]]
type = "link"
id = "c"
path = "qc://home/c"
link = "dots/a"

[[systems]]
type = "copy-dir"
from = "copied"
to = "qc://home/copied"
"#;
    run(root, systems, Data::new(None, []), &db);
    let files = files(&db);

    let a = &files["qc://home/a"];
    assert_eq!(a.kind, FileKind::Symlink);
    assert_eq!(a.checksum, sha256("../dots/a"));
    assert_eq!(a.system_type, "link-dir");
    assert_eq!(a.source.as_deref(), Some("dots/a"));

    let c = &files["qc://home/c"];
    assert_eq!(c.path, root.join("home/c").to_str().unwrap());
    assert_eq!(c.checksum, sha256("../dots/a"));
    assert_eq!(c.system_index, 1);
    assert_eq!(c.system_id.as_deref(), Some("c"));
    assert_eq!(c.system_type, "link");
    assert_eq!(c.source.as_deref(), Some("dots/a"));

    let l = &files["qc://home/copied/l"];
    assert_eq!(l.kind, FileKind::Symlink);
    assert_eq!(l.checksum, sha256("f"));
    assert_eq!(l.source.as_deref(), Some("copied/l"));
    assert_eq!(files["qc://home/copied/f"].kind, FileKind::File);
}

const COPY: &str = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\n";

#[test]
fn check_recorded_and_unmodified() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("src/a.txt"), "one\n");
    run(root, COPY, Data::new(None, []), &db);

    let a = root.join("dst/a.txt");
    write(&root.join("src/a.txt"), "two\n");
    age(&a);

    assert_eq!(
        try_run(root, &[], COPY, Data::new(None, []), &db),
        Ok(String::new())
    );
    assert_eq!(fs::read_to_string(&a).unwrap(), "two\n");
}

#[test]
fn check_modified() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("src/a.txt"), "one\n");
    run(root, COPY, Data::new(None, []), &db);

    let a = root.join("dst/a.txt");
    write(&a, "mine\n");
    write(&root.join("src/a.txt"), "two\n");
    write(&root.join("src/b.txt"), "b\n");
    age(&a);

    let error = try_run(root, &[], COPY, Data::new(None, []), &db).unwrap_err();
    assert!(error.starts_with("1 path(s) were changed"), "{error}");
    assert!(error.contains("--force"), "{error}");
    assert!(
        error.contains(&format!("! modified    {}", a.display())),
        "{error}"
    );
    assert!(error.contains("-mine\n+two\n"), "{error}");

    // Nothing is applied.
    assert_eq!(fs::read_to_string(&a).unwrap(), "mine\n");
    assert!(!root.join("dst/b.txt").exists());

    // Taking the change into the source settles it.
    write(&root.join("src/a.txt"), "mine\n");
    assert!(try_run(root, &[], COPY, Data::new(None, []), &db).is_ok());
    assert!(root.join("dst/b.txt").exists());
}

#[test]
fn check_force() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("src/a.txt"), "one\n");
    run(root, COPY, Data::new(None, []), &db);

    let a = root.join("dst/a.txt");
    write(&a, "mine\n");
    write(&root.join("src/a.txt"), "two\n");
    age(&a);

    let out = try_run(root, &["--force"], COPY, Data::new(None, []), &db).unwrap();
    assert!(out.contains("-mine\n+two\n"), "{out}");
    assert!(out.contains("overwriting 1 path(s) (--force)"), "{out}");
    assert_eq!(fs::read_to_string(&a).unwrap(), "two\n");

    let uri = a.to_str().unwrap();
    assert_eq!(files(&db)[uri].checksum, sha256("two\n"));
}

#[test]
fn check_untracked() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("src/same.txt"), "same\n");
    write(&root.join("dst/same.txt"), "same\n");
    age(&root.join("dst/same.txt"));
    write(&root.join("src/other.txt"), "theirs\n");
    write(&root.join("dst/other.txt"), "mine\n");
    age(&root.join("dst/other.txt"));

    let error = try_run(root, &[], COPY, Data::new(None, []), &db).unwrap_err();
    let other = root.join("dst/other.txt");
    assert!(
        error.contains(&format!("! untracked   {}", other.display())),
        "{error}"
    );
    assert!(!error.contains("same.txt"), "{error}");
    assert!(files(&db).is_empty());

    // Identical files are adopted.
    fs::remove_file(root.join("src/other.txt")).unwrap();
    run(root, COPY, Data::new(None, []), &db);

    let same = root.join("dst/same.txt");
    let files = files(&db);
    assert_eq!(files[same.to_str().unwrap()].checksum, sha256("same\n"));
    assert!(!files.contains_key(other.to_str().unwrap()));
}

#[test]
fn check_missing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("src/a.txt"), "one\n");
    run(root, COPY, Data::new(None, []), &db);

    let a = root.join("dst/a.txt");
    fs::remove_file(&a).unwrap();
    write(&root.join("src/a.txt"), "two\n");

    assert!(try_run(root, &[], COPY, Data::new(None, []), &db).is_ok());
    assert_eq!(fs::read_to_string(&a).unwrap(), "two\n");
}

#[test]
fn check_adopts_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("src/a.txt"), "one\n");
    write(&root.join("dst/a.txt"), "one\n");
    let a = root.join("dst/a.txt");
    sync_mtime(&root.join("src/a.txt"), &a);

    let p = plan_with(root, &["--plan"], COPY, &db);
    assert_eq!(p.report.systems[0].unchanged, std::slice::from_ref(&a));

    run(root, COPY, Data::new(None, []), &db);
    let recorded = &files(&db)[a.to_str().unwrap()];
    assert_eq!(recorded.checksum, sha256("one\n"));
    assert_eq!(recorded.source.as_deref(), Some("src/a.txt"));

    // Once recorded, a later change to the source goes ahead.
    write(&root.join("src/a.txt"), "two\n");
    age(&a);
    run(root, COPY, Data::new(None, []), &db);
    assert_eq!(fs::read_to_string(&a).unwrap(), "two\n");
}

#[test]
fn check_plan_report() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("src/a.txt"), "one\n");
    run(root, COPY, Data::new(None, []), &db);

    let a = root.join("dst/a.txt");
    write(&a, "mine\n");
    write(&root.join("src/a.txt"), "two\n");
    write(&root.join("src/b.txt"), "b\n");
    age(&a);

    let p = plan_with(root, &["--plan"], COPY, &db);
    let unit = p.unit_for(&a).id;

    let json = serde_json::to_value(&p.report).unwrap();
    assert_eq!(
        json["conflicts"],
        serde_json::json!([{
            "unit": unit,
            "path": a,
            "reason": "modified",
        }])
    );

    let text = p.text();
    assert!(
        text.contains(&format!(
            "~ update      {} (5 -> 4 bytes) ! modified (changed since qc wrote it)\n",
            a.display()
        )),
        "{text}"
    );
    assert!(
        text.contains("warning: 1 path(s) marked `!` would be overwritten"),
        "{text}"
    );

    // A plan without conflicts has an empty list.
    fs::remove_file(&a).unwrap();
    let p = plan_with(root, &["--plan"], COPY, &db);
    let json = serde_json::to_value(&p.report).unwrap();
    assert_eq!(json["conflicts"], serde_json::json!([]));
}

#[cfg(unix)]
#[test]
fn check_links() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

    write(&root.join("dots/a"), "a");
    write(&root.join("dots/b"), "b");
    fs::create_dir_all(root.join("home")).unwrap();

    let link =
        |to: &str| format!("[[systems]]\ntype = \"link\"\npath = \"home/l\"\nlink = \"{to}\"\n");
    let l = root.join("home/l");

    run(root, &link("dots/a"), Data::new(None, []), &db);
    assert_eq!(fs::read_link(&l).unwrap(), Path::new("../dots/a"));

    // Pointed elsewhere by the configuration: relinked without --force.
    let out = try_run(root, &[], &link("dots/b"), Data::new(None, []), &db).unwrap();
    assert_eq!(out, "");
    assert_eq!(fs::read_link(&l).unwrap(), Path::new("../dots/b"));

    // Pointed elsewhere by hand.
    fs::remove_file(&l).unwrap();
    symlink("elsewhere", &l).unwrap();

    let error = try_run(root, &[], &link("dots/a"), Data::new(None, []), &db).unwrap_err();
    assert!(
        error.contains(&format!(
            "! modified    {} (elsewhere -> ../dots/a)",
            l.display()
        )),
        "{error}"
    );
    assert_eq!(fs::read_link(&l).unwrap(), Path::new("elsewhere"));

    try_run(
        root,
        &["--force"],
        &link("dots/a"),
        Data::new(None, []),
        &db,
    )
    .unwrap();
    assert_eq!(fs::read_link(&l).unwrap(), Path::new("../dots/a"));

    // A link not made by qc.
    let m = root.join("home/m");
    symlink("elsewhere", &m).unwrap();
    let systems = "[[systems]]\ntype = \"link\"\npath = \"home/m\"\nlink = \"dots/a\"\n";
    let error = try_run(root, &[], systems, Data::new(None, []), &db).unwrap_err();
    assert!(
        error.contains(&format!("! untracked   {}", m.display())),
        "{error}"
    );
}

#[cfg(target_os = "linux")]
mod path {
    use super::*;

    const SYSTEMS: &str = r#"
[[systems]]
type = "path"
paths = [
    "qc://bin",
    "qc://home/missing",
    "qc://home/.cargo/bin",
    '{root}/opt/bin',
]
"#;

    fn systems(root: &Path) -> String {
        SYSTEMS.replace("{root}", root.to_str().unwrap())
    }

    fn files(root: &Path) -> (PathBuf, PathBuf) {
        let config = root.join("home/.config");
        (
            config.join("environment.d/00-paths.conf"),
            config.join("plasma-workspace/env/00-paths.sh"),
        )
    }

    fn new_text(p: &Planned, path: &Path) -> String {
        match &p.change(path).content {
            Some(Content::Text { new, .. }) => new.clone(),
            content => panic!("{content:?}"),
        }
    }

    #[test]
    fn existing_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        for d in ["home/.local/bin", "home/.cargo/bin", "opt/bin"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }

        let p = plan(root, &["--plan"], &systems(root));
        let (conf, sh) = files(root);
        let opt = root.join("opt/bin");
        let opt = opt.display();

        assert_eq!(p.change(&conf).action, Action::Create);
        assert_eq!(
            new_text(&p, &conf),
            format!("PATH=$HOME/.local/bin:$HOME/.cargo/bin:{opt}:$PATH\n")
        );

        assert_eq!(p.change(&sh).action, Action::Create);
        assert_eq!(
            new_text(&p, &sh),
            format!("export PATH=\"$HOME/.local/bin:$HOME/.cargo/bin:{opt}:$PATH\"\n")
        );

        // The parent directories are created before the files are written.
        let env_d = p.unit_for(&root.join("home/.config/environment.d"));
        assert_eq!(p.unit_for(&conf).depends_on, [env_d.id]);
        assert_eq!(
            p.change(&root.join("home/.config/plasma-workspace/env"))
                .action,
            Action::Create
        );

        // Planning changes nothing.
        assert!(!conf.exists());
        assert!(!sh.exists());
    }

    #[test]
    fn missing_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        fs::create_dir_all(root.join("home/.cargo/bin")).unwrap();

        let p = plan(root, &["--plan"], &systems(root));
        let (conf, _) = files(root);
        assert_eq!(new_text(&p, &conf), "PATH=$HOME/.cargo/bin:$PATH\n");
    }

    #[test]
    fn no_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("home")).unwrap();

        let p = plan(root, &["--plan"], &systems(root));
        assert_eq!(p.report.units().count(), 0);
    }

    #[test]
    fn unchanged_content() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        fs::create_dir_all(root.join("home/.local/bin")).unwrap();
        let (conf, sh) = files(root);
        write(&conf, "PATH=$HOME/.local/bin:$PATH\n");
        write(&sh, "export PATH=\"$HOME/.cargo/bin:$PATH\"\n");

        let p = plan(root, &["--plan"], &systems(root));
        assert_eq!(p.report.systems[0].unchanged, [conf]);

        let sh = p.change(&sh);
        assert_eq!(sh.action, Action::Update);
        assert_eq!(
            sh.content,
            Some(Content::Text {
                old: Some("export PATH=\"$HOME/.cargo/bin:$PATH\"\n".into()),
                new: "export PATH=\"$HOME/.local/bin:$PATH\"\n".into(),
            })
        );
        assert_eq!(p.report.units().filter(|u| u.change.is_some()).count(), 1);
    }

    #[test]
    fn records() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let db = Db::snapshot(&root.join(".state/qc.db")).unwrap();

        fs::create_dir_all(root.join("home/.local/bin")).unwrap();
        run(root, &systems(root), Data::new(None, []), &db);

        let recorded = super::files(&db);
        let conf = &recorded["qc://config/environment.d/00-paths.conf"];
        assert_eq!(conf.kind, FileKind::File);
        assert_eq!(conf.checksum, sha256("PATH=$HOME/.local/bin:$PATH\n"));
        assert_eq!(conf.system_type, "path");
        assert_eq!(conf.source, None);

        let sh = &recorded["qc://config/plasma-workspace/env/00-paths.sh"];
        assert_eq!(sh.path, files(root).1.to_str().unwrap());

        let env = &recorded["qc://config/plasma-workspace/env"];
        assert_eq!(env.kind, FileKind::Directory);
    }

    #[test]
    fn unsupported_characters() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        fs::create_dir_all(root.join("a:b")).unwrap();
        let systems = "[[systems]]\ntype = \"path\"\npaths = ['a:b']\n";
        let error = try_plan(root, &["--plan"], systems, Data::new(None, []))
            .err()
            .unwrap();
        assert!(error.contains("unsupported character ':'"), "{error}");
    }
}

mod removals;

#[test]
fn units_are_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    write(&root.join("src/a.txt"), "a\n");
    write(&root.join("src/sub/b.txt"), "b\n");
    let dst = root.join("home/dst");
    fs::create_dir_all(&dst).unwrap();

    let systems = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"qc://home/dst\"\n";

    let config = config();
    let data = Data::new(None, []);
    let mut state = State::new(&config, Timestamp::now());
    let plan = build(root, &[], systems, &data, &state).unwrap();

    // Taken after planning, so that the directory cannot be created.
    write(&dst.join("sub"), "in the way\n");

    let recorder = Recorder::new();
    let error = execute(plan, &config, &data, &mut state, &recorder).unwrap_err();
    assert_eq!(error.to_string(), "failed to run all units");

    let described = recorder.end();
    let apply = described.group("apply");
    let src = root.join("src");

    let copied = apply.task(format_args!(
        "copy file {} -> {}",
        src.join("a.txt").display(),
        dst.join("a.txt").display()
    ));

    assert_eq!(copied.outcome(), Outcome::Ok);

    let created = apply.task(format_args!(
        "create directory {}",
        dst.join("sub").display()
    ));
    assert_eq!(created.outcome(), Outcome::Failed);

    let blocked = apply.task(format_args!(
        "copy file {} -> {}",
        src.join("sub/b.txt").display(),
        dst.join("sub/b.txt").display()
    ));

    assert_eq!(
        blocked.outcome(),
        Outcome::Skipped("a unit it depends on failed")
    );

    assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "a\n");
}
