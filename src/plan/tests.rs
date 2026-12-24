use super::*;
use crate::state::FileKind;
use crate::testing::{FakeHttp, empty_config, native, printed};
use crate::{Config, Db, Dirs};
use clap::Parser;
use fanfare::Meaning;
use fanfare::testing::{Described, DescribedResult, Outcome, Recorder};
use serde::Deserialize;
use std::collections::HashMap;
use std::io;
use std::time::Duration;
#[cfg(unix)]
use terrarium::Permissions;
#[cfg(unix)]
use terrarium::unix::PermissionsExt as _;
use terrarium::{FileType, Memory, SystemTime};

#[derive(Deserialize)]
struct Configured {
    systems: Vec<System>,
}

struct Planned {
    plan: Plan,
    report: Report,
}

/// A configuration root on a filesystem in memory, with the state database in
/// memory beside it.
struct Fixture {
    fs: Memory,
    root: PathBuf,
    db: Db,
    http: FakeHttp,
}

impl Fixture {
    fn new() -> Self {
        let fs = Memory::new();
        let root = fs.current_dir().unwrap().join("qc");
        fs.create_dir_all(&root).unwrap();

        Self {
            fs,
            root,
            db: Db::memory(),
            http: FakeHttp::default(),
        }
    }

    fn root(&self) -> &Path {
        &self.root
    }

    fn fs(&self) -> Filesystem {
        self.fs.clone().into()
    }

    /// The user's directories, under `<root>/home`.
    fn dirs(&self) -> Dirs {
        let home = self.root.join("home");

        Dirs {
            bin: Some(home.join(native(".local/bin"))),
            data: home.join(native(".local/share")),
            cache: home.join(".cache"),
            config: home.join(".config"),
            home,
        }
    }

    fn write(&self, path: impl AsRef<Path>, content: &str) {
        self.fs.put(path, content.as_bytes()).unwrap();
    }

    fn mkdir(&self, path: &Path) {
        self.fs.create_dir_all(path).unwrap();
    }

    fn read(&self, path: impl AsRef<Path>) -> String {
        self.fs.read_to_string(path).unwrap()
    }

    fn file_type(&self, path: &Path) -> Option<FileType> {
        match self.fs.symlink_metadata(path) {
            Ok(meta) => Some(meta.file_type()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => panic!("{}: {e}", path.display()),
        }
    }

    fn exists(&self, path: &Path) -> bool {
        self.file_type(path).is_some()
    }

    fn is_file(&self, path: &Path) -> bool {
        self.file_type(path).is_some_and(|t| t.is_file())
    }

    fn is_dir(&self, path: &Path) -> bool {
        self.file_type(path).is_some_and(|t| t.is_dir())
    }

    #[cfg(unix)]
    fn is_symlink(&self, path: &Path) -> bool {
        self.file_type(path).is_some_and(|t| t.is_symlink())
    }

    fn remove_file(&self, path: &Path) {
        self.fs.remove_file(path).unwrap();
    }

    fn remove_dir_all(&self, path: &Path) {
        self.fs.remove_dir_all(path).unwrap();
    }

    #[cfg(unix)]
    fn symlink(&self, target: &str, path: &Path) {
        self.fs.symlink(target, path).unwrap();
    }

    #[cfg(unix)]
    fn read_link(&self, path: &Path) -> PathBuf {
        self.fs.read_link(path).unwrap()
    }

    #[cfg(unix)]
    fn mode(&self, path: &Path) -> u32 {
        self.fs.metadata(path).unwrap().permissions().mode()
    }

    #[cfg(unix)]
    fn set_mode(&self, path: &Path, mode: u32) {
        let permissions = Permissions::from_mode(mode);
        self.fs.set_permissions(path, permissions).unwrap();
    }

    fn modified(&self, path: &Path) -> SystemTime {
        self.fs.metadata(path).unwrap().modified().unwrap()
    }

    fn sync_mtime(&self, from: &Path, to: &Path) {
        FileSystem::touch(&self.fs(), to, &self.modified(from)).unwrap();
    }

    fn age(&self, path: &Path) {
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        FileSystem::touch(&self.fs(), path, &old).unwrap();
    }

    fn files(&self) -> BTreeMap<String, FileRecord> {
        self.db.load().unwrap().files
    }

    fn plan(&self, args: &[&str], systems: &str) -> Planned {
        self.try_plan(args, systems, Data::new([])).unwrap()
    }

    /// Plan without any recorded state, returning the first system error.
    fn try_plan(&self, args: &[&str], systems: &str, data: Data) -> Result<Planned, String> {
        let config = empty_config();
        let state = State::new(&config, Timestamp::now());
        let plan = self.build(args, systems, &data, &state)?;
        let report = plan.report(&self.fs(), &state).unwrap();
        Ok(Planned { plan, report })
    }

    /// Plan with the state stored in the database.
    fn plan_with(&self, args: &[&str], systems: &str) -> Planned {
        let config = empty_config();
        let state = self
            .db
            .load()
            .unwrap()
            .into_state(&config, Timestamp::now());
        let data = Data::new([]);
        let plan = self.build(args, systems, &data, &state).unwrap();
        let report = plan.report(&self.fs(), &state).unwrap();
        Planned { plan, report }
    }

    fn build(
        &self,
        args: &[&str],
        systems: &str,
        data: &Data,
        state: &State<'_>,
    ) -> Result<Plan, String> {
        self.build_in(&self.dirs(), args, systems, data, state)
    }

    fn build_in(
        &self,
        dirs: &Dirs,
        args: &[&str],
        systems: &str,
        data: &Data,
        state: &State<'_>,
    ) -> Result<Plan, String> {
        let (plan, errors) = self.build_failing(dirs, args, systems, data, state)?;

        match errors.first() {
            Some(e) => Err(format!("{}: {:#}", e.system, e.error)),
            None => Ok(plan),
        }
    }

    /// Plan, returning the systems which failed beside the plan of the rest.
    fn build_failing(
        &self,
        dirs: &Dirs,
        args: &[&str],
        systems: &str,
        data: &Data,
        state: &State<'_>,
    ) -> Result<(Plan, Vec<SystemError>), String> {
        let root = self.root();
        let opts = Opts::try_parse_from(["qc"].iter().chain(args)).unwrap();
        let facts = Facts::new([]);
        let packages = <packages::Provider as Default>::default();
        let allocator = UnitAllocator::default();
        let fs = self.fs();
        let file_system = FileSystem::new(&fs, &root.join(".state"), &allocator);
        let git_system = git::setup().unwrap();
        let systems = toml::from_str::<Configured>(systems).unwrap().systems;

        let recorder = Recorder::new();
        let systems = system::translate(&systems, data, &recorder);

        let result = Plan::build(
            systems,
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
                scope: &recorder,
                select: |_| true,
            },
        );

        let result = result.map_err(|error| format!("{error:#}\n{}", reported(&recorder.end())))?;

        file_system.validate().unwrap();
        Ok(result)
    }

    /// Plan and run every unit stage by stage, with the state stored in the
    /// database.
    fn run(&self, systems: &str, data: Data) {
        self.try_run(&[], systems, data).unwrap();
    }

    /// Plan, check and run, returning what the check wrote, or the error it
    /// stopped with and what it wrote.
    fn try_run(&self, args: &[&str], systems: &str, data: Data) -> Result<String, String> {
        self.try_run_in(&self.dirs(), args, systems, data)
    }

    fn try_run_in(
        &self,
        dirs: &Dirs,
        args: &[&str],
        systems: &str,
        data: Data,
    ) -> Result<String, String> {
        let config = empty_config();
        let mut state = self
            .db
            .load()
            .unwrap()
            .into_state(&config, Timestamp::now());
        let plan = self.build_in(dirs, args, systems, &data, &state)?;
        assert!(plan.schedule.unscheduled.is_empty());

        let check = plan.check(&self.fs(), &state).unwrap();
        let recorder = Recorder::new();
        let result = check.guard(args.contains(&"--force"), &recorder);
        let out = printed(&recorder.end());

        if let Err(error) = result {
            return Err(format!("{error:#}\n{out}"));
        }

        check.record(&mut state);
        self.execute(plan, &config, &mut state, &Recorder::new())
            .unwrap();

        if let Some(state) = state.serialize() {
            self.db.save(&state).unwrap();
        }

        Ok(out)
    }

    /// Compare what is recorded with what is there, as `qc verify` does.
    #[cfg(unix)]
    fn verify(&self) -> Result<(), String> {
        let recorder = Recorder::new();

        let result = crate::verify::run(crate::verify::Verify {
            fs: &self.fs(),
            root: self.root(),
            dirs: Some(&self.dirs()),
            db: &self.db,
            global_excludes: false,
            opts: &Opts::try_parse_from(["qc", "verify"]).unwrap(),
            scope: &recorder,
        });

        result.map_err(|error| format!("{error:#}\n{}", printed(&recorder.end())))
    }

    /// Run every unit of `plan`, reporting to `scope`.
    fn execute(
        &self,
        plan: Plan,
        config: &Config,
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
            fs: &self.fs(),
            pool: &pool,
            config,
            now,
            packages: &packages,
            state,
            db: &self.db,
            git_system: &*git_system,
            http: &self.http,
            scope,
        })
    }
}

/// What was printed, then a `failed` line for each step which failed, with
/// its error and causes.
fn reported(described: &Described) -> String {
    let mut out = printed(described);

    for task in described.tasks() {
        if task.outcome() != Outcome::Failed {
            continue;
        }

        out.push_str("failed ");
        out.push_str(task.name());

        for error in task.error().into_iter().chain(task.causes()) {
            out.push_str(": ");
            out.push_str(error);
        }

        out.push('\n');
    }

    out
}

fn sha256(content: &str) -> Option<String> {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(content);
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn hierarchy(toml: &str) -> Data {
    Data::new([toml::from_str(toml).unwrap()])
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

#[test]
fn copy_dir_actions() {
    let t = Fixture::new();
    let root = t.root();
    let (src, dst) = (root.join("src"), root.join("dst"));

    t.write(src.join("new.txt"), "new\n");
    t.write(src.join("changed.txt"), "one\ntwo\n");
    t.write(dst.join("changed.txt"), "one\n");
    t.write(src.join("same.txt"), "same\n");
    t.write(dst.join("same.txt"), "same\n");
    t.sync_mtime(&src.join("same.txt"), &dst.join("same.txt"));
    t.write(src.join("stale.txt"), "stale\n");
    t.write(dst.join("stale.txt"), "stale\n");
    t.age(&dst.join("stale.txt"));
    t.age(&dst.join("changed.txt"));
    t.write(src.join(native("sub/deep.txt")), "deep\n");

    let p = t.plan(
        &["--plan"],
        "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\n",
    );

    assert_eq!(p.change(&dst.join("new.txt")).action, Action::Create);
    assert_eq!(p.change(&dst.join("stale.txt")).action, Action::Touch);
    assert_eq!(p.change(&dst.join("sub")).action, Action::Create);
    assert_eq!(
        p.change(&dst.join(native("sub/deep.txt"))).action,
        Action::Create
    );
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
    let deep = p.unit_for(&dst.join(native("sub/deep.txt")));
    assert_eq!(deep.depends_on, [mkdir.id]);
    assert!(p.stage_of(mkdir.id) < p.stage_of(deep.id));

    assert_eq!(p.report.summary.get(&Action::Create), Some(&3));
    assert_eq!(p.report.summary.get(&Action::Unchanged), Some(&1));

    // Planning changes nothing.
    assert!(!t.exists(&dst.join("new.txt")));
    assert!(!t.exists(&dst.join("sub")));
    assert_eq!(t.read(dst.join("changed.txt")), "one\n");
}

#[test]
fn template_diff() {
    let t = Fixture::new();
    let root = t.root();

    t.write(
        root.join(native("src/t.txt")),
        "a\n{{#if true}}yes{{/if}}\n",
    );
    t.write(root.join(native("dst/t.txt")), "a\nno\n");
    t.age(&root.join(native("dst/t.txt")));

    let p = t.plan(
        &["--plan"],
        "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\ntemplates = true\n",
    );

    let change = p.change(&root.join(native("dst/t.txt")));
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
    let path = root.join(native("dst/t.txt")).display().to_string();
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
    let t = Fixture::new();
    let root = t.root();

    // Rendered even though the destination is as new as the template.
    t.write(root.join(native("src/t.txt")), "{{#if true}}broken\n");
    t.write(root.join(native("dst/t.txt")), "broken\n");
    t.sync_mtime(
        &root.join(native("src/t.txt")),
        &root.join(native("dst/t.txt")),
    );

    let systems =
        "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\ntemplates = true\n";
    let error = t
        .try_plan(&["--plan"], systems, Data::new([]))
        .err()
        .unwrap();
    assert!(error.contains("t.txt"), "{error}");

    t.write(root.join(native("src/t.txt")), "# quickcfg: name\n");
    t.sync_mtime(
        &root.join(native("src/t.txt")),
        &root.join(native("dst/t.txt")),
    );
    let error = t
        .try_plan(&["--plan"], systems, Data::new([]))
        .err()
        .unwrap();
    assert!(error.contains("missing key `name`"), "{error}");
}

#[test]
fn jinja_templates() {
    let t = Fixture::new();
    let root = t.root();

    t.write(
        root.join(native("src/new.txt")),
        "{{ git.email }} {{ env.HOME }}\n{% for h in all.hobbies %}\n- {{ h }}\n{% endfor %}\n",
    );
    t.write(root.join(native("src/same.txt")), "{{ git.email }}\n");
    t.write(root.join(native("dst/same.txt")), "me@example.com\n");
    t.write(root.join(native("src/changed.txt")), "<{{ git.email }}>\n");
    t.write(root.join(native("dst/changed.txt")), "old\n");

    let systems =
        "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\ntemplates = \"jinja\"\n";
    let data = || hierarchy("hobbies = [\"a\", \"b\"]\n\n[git]\nemail = \"me@example.com\"\n");
    let p = t.try_plan(&["--plan"], systems, data()).unwrap();

    let new = p.change(&root.join(native("dst/new.txt")));
    assert_eq!(new.action, Action::Create);
    assert_eq!(
        new.content,
        Some(Content::Text {
            old: None,
            new: "me@example.com /home/me\n- a\n- b\n".into()
        })
    );

    let changed = p.change(&root.join(native("dst/changed.txt")));
    assert_eq!(changed.action, Action::Update);
    assert_eq!(
        changed.content,
        Some(Content::Text {
            old: Some("old\n".into()),
            new: "<me@example.com>\n".into()
        })
    );

    assert_eq!(
        p.report.systems[0].unchanged,
        [root.join(native("dst/same.txt"))]
    );

    t.write(root.join(native("src/same.txt")), "{{ git.emial }}\n");
    let error = t.try_plan(&["--plan"], systems, data()).err().unwrap();
    assert!(error.contains("same.txt"), "{error}");
}

#[test]
fn text_shows_whole_diffs() {
    let t = Fixture::new();
    let root = t.root();

    let long = (0..100).map(|n| format!("{n}\n")).collect::<String>();
    t.write(root.join(native("src/long.txt")), &long);

    let p = t.plan(
        &["--plan"],
        "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\n",
    );

    // fanfare cuts a long diff in a terminal, so it is given all of it.
    let short = p.text();
    assert!(short.contains("+ create"), "{short}");
    assert!(
        short.contains(&format!(
            "diff {}\n+0\n",
            root.join(native("dst/long.txt")).display()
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
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("one/sub/x")), "x");
    t.write(root.join(native("two/y")), "y");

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
    let p = t.plan(&["--plan"], systems);

    let mut dot = Vec::new();
    p.report.write_dot(&mut dot).unwrap();
    let dot = String::from_utf8(dot).unwrap();

    assert!(dot.starts_with("digraph quickcfg {\n"), "{dot}");
    assert!(dot.contains("subgraph cluster_0 {"), "{dot}");
    assert!(dot.contains("subgraph cluster_1 {"), "{dot}");

    let mkdir = p.unit_for(&root.join(native("out1/sub")));
    let x = p.unit_for(&root.join(native("out1/sub/x")));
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
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("dots/a")), "a");
    t.write(root.join(native("dots/b")), "b");
    t.mkdir(&root.join("home"));
    t.symlink("../dots/a", &root.join(native("home/a")));
    t.symlink("wrong", &root.join(native("home/b")));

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
    let p = t.plan(&["--plan", "--force"], systems);

    assert_eq!(p.report.systems[0].unchanged, [root.join(native("home/a"))]);

    let b = p.change(&root.join(native("home/b")));
    assert_eq!(b.action, Action::Relink);
    assert_eq!(b.old.as_ref().unwrap().link, Some(PathBuf::from("wrong")));
    assert_eq!(
        b.new.as_ref().unwrap().link,
        Some(PathBuf::from("../dots/b"))
    );

    let c = p.change(&root.join(native("home/c")));
    assert_eq!(c.action, Action::Link);
    assert_eq!(
        c.new.as_ref().unwrap().link,
        Some(PathBuf::from("../dots/a"))
    );
}

#[test]
fn requires_orders_systems() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("one/x")), "x");
    t.write(root.join(native("two/y")), "y");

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
    let p = t.plan(&["--plan"], systems);

    let x = p.unit_for(&root.join(native("out1/x")));
    let y = p.unit_for(&root.join(native("out2/y")));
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
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/a.txt")), "a\n");
    t.write(root.join(native("src/sub/b.txt")), "b\n");
    t.mkdir(&root.join("home"));

    let systems =
        "[[systems]]\ntype = \"copy-dir\"\nid = \"dots\"\nfrom = \"src\"\nto = \"qc://home/dst\"\n";
    t.run(systems, Data::new([]));

    let files = t.files();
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
    let path = root.join(native("home/dst/a.txt"));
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
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/a.txt")), "one\n");
    t.write(root.join(native("src/b.txt")), "b\n");

    let systems = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"dst\"\n";
    t.run(systems, Data::new([]));

    let before = t.files();
    let a = root.join(native("dst/a.txt"));
    let uri = a.to_str().unwrap();
    assert_eq!(before[uri].checksum, sha256("one\n"));

    // Nothing is written, so nothing is recorded.
    t.run(systems, Data::new([]));
    assert_eq!(t.files(), before);

    t.write(root.join(native("src/a.txt")), "two\n");
    t.age(&a);
    t.run(systems, Data::new([]));

    let after = t.files();
    assert_eq!(after.len(), before.len());
    assert_eq!(after[uri].checksum, sha256("two\n"));
    assert!(after[uri].updated >= before[uri].updated);

    let b = root.join(native("dst/b.txt"));
    let b = b.to_str().unwrap();
    assert_eq!(after[b], before[b]);
}

#[test]
fn records_templates() {
    let t = Fixture::new();
    let root = t.root();

    t.write(
        root.join(native("hbs/t.txt")),
        "# quickcfg: name\nhi {{name}}\n",
    );
    t.write(root.join(native("jinja/t.txt")), "hi {{ name }}\n");
    t.mkdir(&root.join(native("home/.config")));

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
    t.run(systems, hierarchy("name = \"you\"\n"));
    let recorded = t.files();

    let hbs = &recorded["qc://config/hbs/t.txt"];
    assert_eq!(t.read(&hbs.path), "# quickcfg: name\nhi you\n");
    assert_eq!(hbs.kind, FileKind::File);
    assert_eq!(hbs.checksum, sha256("# quickcfg: name\nhi you\n"));
    assert_eq!(hbs.source.as_deref(), Some("hbs/t.txt"));
    assert_eq!(hbs.system_index, 0);

    let out = root.join(native("out/t.txt"));
    let jinja = &recorded[out.to_str().unwrap()];
    assert_eq!(jinja.path, out.to_str().unwrap());
    assert_eq!(jinja.checksum, sha256("hi you\n"));
    assert_eq!(jinja.source.as_deref(), Some("jinja/t.txt"));
    assert_eq!(jinja.system_index, 1);
    assert_eq!(jinja.system_type, "copy-dir");
}

/// What a Handlebars template renders is compared, whatever the modification
/// times are.
#[test]
fn handlebars_templates_are_compared_by_what_they_render() {
    let t = Fixture::new();
    let root = t.root();
    let from = root.join(native("hbs/t.txt"));

    t.write(&from, "# quickcfg: name\nhi {{name}}\n");
    t.mkdir(&root.join(native("home/.config")));

    let systems = r#"
[[systems]]
type = "copy-dir"
from = "hbs"
to = "qc://config/hbs"
templates = "handlebars"
"#;
    t.run(systems, hierarchy("name = \"you\"\n"));
    let recorded = t.files()["qc://config/hbs/t.txt"].clone();
    let path = Path::new(&recorded.path);

    // Neither a value it does not use nor a modification time matters.
    t.age(path);
    let modified = t.modified(path);
    t.run(systems, hierarchy("name = \"you\"\nother = \"new\"\n"));
    assert_eq!(t.modified(path), modified);

    // An edit is a conflict at once, even with the time of the template.
    t.write(path, "edited\n");
    t.sync_mtime(&from, path);
    let error = t
        .try_run(&[], systems, hierarchy("name = \"you\"\n"))
        .unwrap_err();
    assert!(error.contains("-edited"), "{error}");
    assert_eq!(t.read(path), "edited\n");

    t.try_run(&["--force"], systems, hierarchy("name = \"you\"\n"))
        .unwrap();
    assert_eq!(t.read(path), "# quickcfg: name\nhi you\n");

    // A value it uses is rendered again.
    t.run(systems, hierarchy("name = \"me\"\n"));
    assert_eq!(t.read(path), "# quickcfg: name\nhi me\n");
}

#[cfg(unix)]
#[test]
fn records_links() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("dots/a")), "a");
    t.write(root.join(native("copied/f")), "f");
    t.symlink("f", &root.join(native("copied/l")));
    t.mkdir(&root.join("home"));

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
    t.run(systems, Data::new([]));
    let files = t.files();

    let a = &files["qc://home/a"];
    assert_eq!(a.kind, FileKind::Symlink);
    assert_eq!(a.checksum, sha256("../dots/a"));
    assert_eq!(a.system_type, "link-dir");
    assert_eq!(a.source.as_deref(), Some("dots/a"));

    let c = &files["qc://home/c"];
    assert_eq!(c.path, root.join(native("home/c")).to_str().unwrap());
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
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/a.txt")), "one\n");
    t.run(COPY, Data::new([]));

    let a = root.join(native("dst/a.txt"));
    t.write(root.join(native("src/a.txt")), "two\n");
    t.age(&a);

    assert_eq!(t.try_run(&[], COPY, Data::new([])), Ok(String::new()));
    assert_eq!(t.read(&a), "two\n");
}

#[test]
fn check_modified() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/a.txt")), "one\n");
    t.run(COPY, Data::new([]));

    let a = root.join(native("dst/a.txt"));
    t.write(&a, "mine\n");
    t.write(root.join(native("src/a.txt")), "two\n");
    t.write(root.join(native("src/b.txt")), "b\n");
    t.age(&a);

    let error = t.try_run(&[], COPY, Data::new([])).unwrap_err();
    assert!(error.starts_with("1 path(s) were changed"), "{error}");
    assert!(error.contains("--force"), "{error}");
    assert!(
        error.contains(&format!("! modified    {}", a.display())),
        "{error}"
    );
    assert!(error.contains("-mine\n+two\n"), "{error}");

    // Nothing is applied.
    assert_eq!(t.read(&a), "mine\n");
    assert!(!t.exists(&root.join(native("dst/b.txt"))));

    // Taking the change into the source settles it.
    t.write(root.join(native("src/a.txt")), "mine\n");
    assert!(t.try_run(&[], COPY, Data::new([])).is_ok());
    assert!(t.exists(&root.join(native("dst/b.txt"))));
}

#[test]
fn check_force() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/a.txt")), "one\n");
    t.run(COPY, Data::new([]));

    let a = root.join(native("dst/a.txt"));
    t.write(&a, "mine\n");
    t.write(root.join(native("src/a.txt")), "two\n");
    t.age(&a);

    let out = t.try_run(&["--force"], COPY, Data::new([])).unwrap();
    assert!(out.contains("-mine\n+two\n"), "{out}");
    assert!(out.contains("overwriting 1 path(s) (--force)"), "{out}");
    assert_eq!(t.read(&a), "two\n");

    let uri = a.to_str().unwrap();
    assert_eq!(t.files()[uri].checksum, sha256("two\n"));
}

#[test]
fn check_untracked() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/same.txt")), "same\n");
    t.write(root.join(native("dst/same.txt")), "same\n");
    t.age(&root.join(native("dst/same.txt")));
    t.write(root.join(native("src/other.txt")), "theirs\n");
    t.write(root.join(native("dst/other.txt")), "mine\n");
    t.age(&root.join(native("dst/other.txt")));

    let error = t.try_run(&[], COPY, Data::new([])).unwrap_err();
    let other = root.join(native("dst/other.txt"));
    assert!(
        error.contains(&format!("! untracked   {}", other.display())),
        "{error}"
    );
    assert!(!error.contains("same.txt"), "{error}");
    assert!(t.files().is_empty());

    // Identical files are adopted.
    t.remove_file(&root.join(native("src/other.txt")));
    t.run(COPY, Data::new([]));

    let same = root.join(native("dst/same.txt"));
    let files = t.files();
    assert_eq!(files[same.to_str().unwrap()].checksum, sha256("same\n"));
    assert!(!files.contains_key(other.to_str().unwrap()));
}

#[test]
fn check_missing() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/a.txt")), "one\n");
    t.run(COPY, Data::new([]));

    let a = root.join(native("dst/a.txt"));
    t.remove_file(&a);
    t.write(root.join(native("src/a.txt")), "two\n");

    assert!(t.try_run(&[], COPY, Data::new([])).is_ok());
    assert_eq!(t.read(&a), "two\n");
}

#[test]
fn check_adopts_unchanged() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/a.txt")), "one\n");
    t.write(root.join(native("dst/a.txt")), "one\n");
    let a = root.join(native("dst/a.txt"));
    t.sync_mtime(&root.join(native("src/a.txt")), &a);

    let p = t.plan_with(&["--plan"], COPY);
    assert_eq!(p.report.systems[0].unchanged, std::slice::from_ref(&a));

    t.run(COPY, Data::new([]));
    let recorded = &t.files()[a.to_str().unwrap()];
    assert_eq!(recorded.checksum, sha256("one\n"));
    assert_eq!(recorded.source.as_deref(), Some("src/a.txt"));

    // Once recorded, a later change to the source goes ahead.
    t.write(root.join(native("src/a.txt")), "two\n");
    t.age(&a);
    t.run(COPY, Data::new([]));
    assert_eq!(t.read(&a), "two\n");
}

/// Copies `<from>` into `dst`, recorded under `from` as its id.
fn copy_into_dst(from: &str) -> String {
    format!("[[systems]]\ntype = \"copy-dir\"\nid = \"{from}\"\nfrom = \"{from}\"\nto = \"dst\"\n")
}

#[test]
fn records_follow_renumbered_systems() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("one/sub/a.txt")), "a\n");
    t.write(root.join(native("two/b.txt")), "b\n");

    let one = copy_into_dst("one");
    let two = copy_into_dst("two");
    t.run(&format!("{one}{two}"), Data::new([]));

    let a = root.join(native("dst/sub/a.txt"));
    let sub = root.join(native("dst/sub"));
    let before = t.files();
    assert_eq!(before[a.to_str().unwrap()].system_index, 0);
    assert_eq!(before[sub.to_str().unwrap()].system_index, 0);

    let reordered = format!("{two}{one}");
    let p = t.plan_with(&["--plan"], &reordered);
    assert_eq!(
        p.report.summary.keys().collect::<Vec<_>>(),
        [&Action::Unchanged]
    );
    assert!(p.report.conflicts.is_empty());

    assert_eq!(t.try_run(&[], &reordered, Data::new([])), Ok(String::new()));

    let after = t.files();

    for path in [&a, &sub] {
        let uri = path.to_str().unwrap();
        let expected = FileRecord {
            system_index: 1,
            ..before[uri].clone()
        };
        assert_eq!(after[uri], expected);
    }

    let config = root.join("quickcfg.toml");
    let lookup = crate::edit::Lookup {
        cwd: root,
        root,
        config: &config,
        dirs: None,
    };
    let sources = lookup
        .sources(&t.db.load().unwrap(), &sub, |p| t.is_file(p))
        .unwrap();
    assert_eq!(
        sources.note,
        Some(format!(
            "{} is written by system #1 `one` (copy-dir) without a source file",
            sub.display()
        ))
    );
}

#[test]
fn parent_directories_follow_renumbered_systems() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("one/a.txt")), "a\n");
    t.write(root.join(native("two/b.txt")), "b\n");

    let one = copy_into_dst("one").replace("\"dst\"", "\"dst/deep\"");
    let two = copy_into_dst("two").replace("\"dst\"", "\"other\"");
    t.run(&format!("{one}{two}"), Data::new([]));

    // Created for the copy, which never lists it.
    let dst = root.join("dst");
    let uri = dst.to_str().unwrap();
    let before = t.files()[uri].clone();
    assert_eq!(before.system_index, 0);

    let reordered = format!("{two}{one}");
    t.run(&reordered, Data::new([]));

    let files = t.files();
    let expected = FileRecord {
        system_index: 1,
        ..before
    };
    assert_eq!(files[uri], expected);

    let config = root.join("quickcfg.toml");
    let lookup = crate::edit::Lookup {
        cwd: root,
        root,
        config: &config,
        dirs: None,
    };
    let sources = lookup
        .sources(&t.db.load().unwrap(), &dst, |p| t.is_file(p))
        .unwrap();
    assert_eq!(
        sources.note,
        Some(format!(
            "{} is written by system #1 `one` (copy-dir) without a source file",
            dst.display()
        ))
    );

    t.run(&reordered, Data::new([]));
    assert_eq!(t.files(), files);
}

#[test]
fn shared_parent_directory_stays_with_its_system() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("one/a.txt")), "a\n");
    t.write(root.join(native("two/b.txt")), "b\n");

    // Without ids, so the two are only told apart by their number.
    let copy = |from: &str| {
        format!("[[systems]]\ntype = \"copy-dir\"\nfrom = \"{from}\"\nto = \"dst/{from}\"\n")
    };
    let (one, two) = (copy("one"), copy("two"));
    let both = format!("{one}{two}");
    t.run(&two, Data::new([]));

    let dst = root.join("dst");
    let uri = dst.to_str().unwrap();

    // A system inserted elsewhere renumbers its owner.
    let elsewhere = copy("one").replace("dst/one", "other");
    t.run(&format!("{elsewhere}{two}"), Data::new([]));
    assert_eq!(t.files()[uri].system_index, 1);

    // One which also writes inside of it does not take it over.
    t.run(&both, Data::new([]));
    let files = t.files();
    assert_eq!(files[uri].system_index, 1);

    t.run(&both, Data::new([]));
    assert_eq!(t.files(), files);
}

#[cfg(target_os = "linux")]
#[test]
fn parent_directories_follow_systems_rewriting_inside() {
    let t = Fixture::new();
    let root = t.root();

    t.mkdir(&root.join("a"));
    t.mkdir(&root.join("b"));
    t.write(root.join("two/b.txt"), "b\n");

    let path =
        |paths: &str| format!("[[systems]]\ntype = \"path\"\nid = \"p\"\npaths = [{paths}]\n");
    let two = copy_into_dst("two");
    t.run(&format!("{}{two}", path("\"a\"")), Data::new([]));

    let parent = t.dirs().config.join("environment.d");
    let uri = t.dirs().uri(&parent).unwrap();
    assert_eq!(t.files()[&uri].system_index, 0);

    // Its only file is written, not listed, on the run which reorders.
    let changed = format!("{two}{}", path("\"a\", \"b\""));
    t.run(&changed, Data::new([]));
    assert_eq!(t.files()[&uri].system_index, 1);
}

#[test]
fn records_follow_moved_sources() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("one/a.txt")), "a\n");
    t.run(COPY.replace("src", "one").as_str(), Data::new([]));

    let a = root.join(native("dst/a.txt"));
    t.write(root.join(native("two/a.txt")), "a\n");
    t.sync_mtime(&a, &root.join(native("two/a.txt")));
    t.run(COPY.replace("src", "two").as_str(), Data::new([]));

    let files = t.files();
    assert_eq!(
        files[a.to_str().unwrap()].source.as_deref(),
        Some("two/a.txt")
    );
}

#[test]
fn shared_directory_stays_with_its_system() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("one/a.txt")), "a\n");
    t.write(root.join(native("two/b.txt")), "b\n");

    let one = copy_into_dst("one");
    let two = copy_into_dst("two");
    t.run(&two, Data::new([]));
    let dst = root.join("dst");
    let uri = dst.to_str().unwrap();

    // Inserting a system which shares the directory renumbers its owner.
    let both = format!("{one}{two}");
    t.run(&both, Data::new([]));
    let files = t.files();
    assert_eq!(files[uri].system_index, 1);
    assert_eq!(files[uri].system_id.as_deref(), Some("two"));

    t.run(&both, Data::new([]));
    assert_eq!(t.files(), files);
}

#[test]
fn existing_directory_is_not_recorded() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/a.txt")), "a\n");
    t.mkdir(&root.join("dst"));

    t.run(COPY, Data::new([]));
    t.run(COPY, Data::new([]));

    let a = root.join(native("dst/a.txt"));
    assert_eq!(
        t.files().into_keys().collect::<Vec<_>>(),
        [a.to_str().unwrap()]
    );
}

#[test]
fn changed_path_keeps_its_record() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("one/a.txt")), "a\n");
    t.write(root.join(native("two/b.txt")), "b\n");

    let one = copy_into_dst("one");
    let two = copy_into_dst("two");
    t.run(&format!("{one}{two}"), Data::new([]));

    // Edited, but still taken as up to date by its modification time.
    let a = root.join(native("dst/a.txt"));
    t.write(&a, "mine\n");
    t.sync_mtime(&root.join(native("one/a.txt")), &a);

    let uri = a.to_str().unwrap();
    let before = t.files()[uri].clone();
    t.run(&format!("{two}{one}"), Data::new([]));
    assert_eq!(t.files()[uri], before);
}

#[test]
fn check_plan_report() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/a.txt")), "one\n");
    t.run(COPY, Data::new([]));

    let a = root.join(native("dst/a.txt"));
    t.write(&a, "mine\n");
    t.write(root.join(native("src/a.txt")), "two\n");
    t.write(root.join(native("src/b.txt")), "b\n");
    t.age(&a);

    let p = t.plan_with(&["--plan"], COPY);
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
    t.remove_file(&a);
    let p = t.plan_with(&["--plan"], COPY);
    let json = serde_json::to_value(&p.report).unwrap();
    assert_eq!(json["conflicts"], serde_json::json!([]));
}

#[cfg(unix)]
#[test]
fn check_links() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("dots/a")), "a");
    t.write(root.join(native("dots/b")), "b");
    t.mkdir(&root.join("home"));

    let link =
        |to: &str| format!("[[systems]]\ntype = \"link\"\npath = \"home/l\"\nlink = \"{to}\"\n");
    let l = root.join(native("home/l"));

    t.run(&link("dots/a"), Data::new([]));
    assert_eq!(t.read_link(&l), Path::new("../dots/a"));

    // Pointed elsewhere by the configuration: relinked without --force.
    let out = t.try_run(&[], &link("dots/b"), Data::new([])).unwrap();
    assert_eq!(out, "");
    assert_eq!(t.read_link(&l), Path::new("../dots/b"));

    // Pointed elsewhere by hand.
    t.remove_file(&l);
    t.symlink("elsewhere", &l);

    let error = t.try_run(&[], &link("dots/a"), Data::new([])).unwrap_err();
    assert!(
        error.contains(&format!(
            "! modified    {} (elsewhere -> ../dots/a)",
            l.display()
        )),
        "{error}"
    );
    assert_eq!(t.read_link(&l), Path::new("elsewhere"));

    t.try_run(&["--force"], &link("dots/a"), Data::new([]))
        .unwrap();
    assert_eq!(t.read_link(&l), Path::new("../dots/a"));

    // A link not made by qc.
    let m = root.join(native("home/m"));
    t.symlink("elsewhere", &m);
    let systems = "[[systems]]\ntype = \"link\"\npath = \"home/m\"\nlink = \"dots/a\"\n";
    let error = t.try_run(&[], systems, Data::new([])).unwrap_err();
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
        let config = root.join(native("home/.config"));
        (
            config.join(native("environment.d/00-paths.conf")),
            config.join(native("plasma-workspace/env/00-paths.sh")),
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
        let t = Fixture::new();
        let root = t.root();

        for d in ["home/.local/bin", "home/.cargo/bin", "opt/bin"] {
            t.mkdir(&root.join(d));
        }

        let p = t.plan(&["--plan"], &systems(root));
        let (conf, sh) = files(root);
        let opt = root.join(native("opt/bin"));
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
        let env_d = p.unit_for(&root.join(native("home/.config/environment.d")));
        assert_eq!(p.unit_for(&conf).depends_on, [env_d.id]);
        assert_eq!(
            p.change(&root.join(native("home/.config/plasma-workspace/env")))
                .action,
            Action::Create
        );

        // Planning changes nothing.
        assert!(!t.exists(&conf));
        assert!(!t.exists(&sh));
    }

    #[test]
    fn missing_directories() {
        let t = Fixture::new();
        let root = t.root();

        t.mkdir(&root.join(native("home/.cargo/bin")));

        let p = t.plan(&["--plan"], &systems(root));
        let (conf, _) = files(root);
        assert_eq!(new_text(&p, &conf), "PATH=$HOME/.cargo/bin:$PATH\n");
    }

    #[test]
    fn no_directories() {
        let t = Fixture::new();
        let root = t.root();
        t.mkdir(&root.join("home"));

        let p = t.plan(&["--plan"], &systems(root));
        assert_eq!(p.report.units().count(), 0);
    }

    #[test]
    fn unchanged_content() {
        let t = Fixture::new();
        let root = t.root();

        t.mkdir(&root.join(native("home/.local/bin")));
        let (conf, sh) = files(root);
        t.write(&conf, "PATH=$HOME/.local/bin:$PATH\n");
        t.write(&sh, "export PATH=\"$HOME/.cargo/bin:$PATH\"\n");

        let p = t.plan(&["--plan"], &systems(root));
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
        let t = Fixture::new();
        let root = t.root();

        t.mkdir(&root.join(native("home/.local/bin")));
        t.run(&systems(root), Data::new([]));

        let recorded = t.files();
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
        let t = Fixture::new();
        let root = t.root();

        t.mkdir(&root.join("a:b"));
        let systems = "[[systems]]\ntype = \"path\"\npaths = ['a:b']\n";
        let error = t
            .try_plan(&["--plan"], systems, Data::new([]))
            .err()
            .unwrap();
        assert!(error.contains("unsupported character ':'"), "{error}");
    }
}

mod downloads;
mod from_db;
#[cfg(unix)]
mod links;
mod records;
mod removals;
mod requires;
mod resolved;
mod writes;

#[test]
fn units_are_tasks() {
    let t = Fixture::new();
    let root = t.root();

    t.write(root.join(native("src/a.txt")), "a\n");
    t.write(root.join(native("src/sub/b.txt")), "b\n");
    let dst = root.join(native("home/dst"));
    t.mkdir(&dst);

    let systems = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"qc://home/dst\"\n";

    let config = empty_config();
    let data = Data::new([]);
    let mut state = State::new(&config, Timestamp::now());
    let plan = t.build(&[], systems, &data, &state).unwrap();

    // Taken after planning, so that the directory cannot be created.
    t.write(dst.join("sub"), "in the way\n");

    let recorder = Recorder::new();
    let error = t.execute(plan, &config, &mut state, &recorder).unwrap_err();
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
        src.join(native("sub/b.txt")).display(),
        dst.join(native("sub/b.txt")).display()
    ));

    assert_eq!(
        blocked.outcome(),
        Outcome::Skipped("a unit it depends on failed")
    );

    assert_eq!(t.read(dst.join("a.txt")), "a\n");
}

#[test]
fn failed_write_is_reported_and_keeps_the_source() {
    let t = Fixture::new();
    let root = t.root();
    let (src, dst) = (root.join("src"), root.join(native("home/dst")));

    t.write(src.join(native("sub/b.txt")), "b\n");
    t.mkdir(&dst);

    let systems = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"qc://home/dst\"\n";

    let config = empty_config();
    let data = Data::new([]);
    let mut state = State::new(&config, Timestamp::now());
    let plan = t.build(&[], systems, &data, &state).unwrap();

    // The directory is created, and every change after it fails, as on a full
    // disk.
    let _ = t.fs.fail(1, usize::MAX);

    let recorder = Recorder::new();
    let error = t.execute(plan, &config, &mut state, &recorder).unwrap_err();
    assert_eq!(error.to_string(), "failed to run all units");

    let described = recorder.end();
    let apply = described.group("apply");

    let created = apply.task(format_args!(
        "create directory {}",
        dst.join("sub").display()
    ));
    assert_eq!(created.outcome(), Outcome::Ok);

    let copy = apply.task(format_args!(
        "copy file {} -> {}",
        src.join(native("sub/b.txt")).display(),
        dst.join(native("sub/b.txt")).display()
    ));
    assert_eq!(copy.outcome(), Outcome::Failed);
    assert_eq!(copy.causes(), ["no storage space"]);

    assert!(t.fs.fail(0, 0));
    assert_eq!(t.read(src.join(native("sub/b.txt"))), "b\n");
    assert!(t.is_dir(&dst.join("sub")));

    // Only what was written is recorded.
    let files = state.serialize().unwrap().files;
    let uris = files.keys().map(String::as_str).collect::<Vec<_>>();
    assert_eq!(uris, ["qc://home/dst/sub"]);
}

#[test]
fn unreadable_source_is_reported_and_not_copied() {
    let t = Fixture::new();
    let root = t.root();
    let (src, dst) = (root.join("src"), root.join(native("home/dst")));

    t.write(src.join("a.txt"), "a\n");
    t.mkdir(&dst);

    let systems = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"src\"\nto = \"qc://home/dst\"\n";

    let config = empty_config();
    let data = Data::new([]);
    let mut state = State::new(&config, Timestamp::now());
    let plan = t.build(&[], systems, &data, &state).unwrap();

    let _ =
        t.fs.fail_reads(0, usize::MAX, io::ErrorKind::PermissionDenied);

    let recorder = Recorder::new();
    let error = t.execute(plan, &config, &mut state, &recorder).unwrap_err();
    assert_eq!(error.to_string(), "failed to run all units");

    let described = recorder.end();
    let copy = described.group("apply").task(format_args!(
        "copy file {} -> {}",
        src.join("a.txt").display(),
        dst.join("a.txt").display()
    ));
    assert_eq!(copy.outcome(), Outcome::Failed);
    assert_eq!(copy.causes(), ["permission denied"]);

    assert!(t.fs.fail_reads(0, 0, io::ErrorKind::PermissionDenied));
    assert!(!t.exists(&dst.join("a.txt")));
}

/// Paths written by more than one system fail the plan.
mod shared_paths {
    use super::*;

    /// The path system, and a copy of hand-written dotfiles with its own
    /// version of the file the path system writes.
    const SYSTEMS: &str = r#"
[[systems]]
type = "path"
paths = ["qc://bin"]

[[systems]]
type = "copy-dir"
id = "dots"
from = "dots"
to = "home"
"#;

    const CONF: &str = "home/.config/environment.d/00-paths.conf";
    const DOTS: &str = "dots/.config/environment.d/00-paths.conf";

    /// What the path system writes.
    const PATHS: &str = "PATH=$HOME/.local/bin:$PATH\n";

    fn setup(copied: &str) -> Fixture {
        let t = Fixture::new();
        let root = t.root();
        t.mkdir(&root.join(native("home/.local/bin")));
        t.write(root.join(native(DOTS)), copied);
        t
    }

    fn try_plan(t: &Fixture, systems: &str) -> Result<Planned, String> {
        t.try_plan(&["--plan"], systems, Data::new([]))
    }

    /// The error for the path system and the copy sharing the file.
    fn shared(root: &Path) -> String {
        format!(
            "1 path(s) are written by more than one system, so what ends up there would depend \
             on which runs last (change the configuration so that one system writes each)\n\
             shared paths (each path must be written by one system only)\n\
             \x20 ! {conf}\n\
             \x20     system #0 (path)\n\
             \x20     system #1 `dots` (copy-dir) from {dots}\n",
            conf = root.join(native(CONF)).display(),
            dots = native(DOTS).display(),
        )
    }

    #[test]
    fn written_by_two_systems() {
        let t = setup("PATH=$HOME/.cargo/bin:$PATH\n");
        let root = t.root();

        assert_eq!(try_plan(&t, SYSTEMS).err().unwrap(), shared(root));

        // Forcing it changes nothing.
        let error = t.try_run(&["--force"], SYSTEMS, Data::new([]));
        assert_eq!(error.unwrap_err(), shared(root));
        assert!(!t.exists(&root.join(native(CONF))));
    }

    #[test]
    fn unchanged_in_one_system() {
        let t = setup("PATH=$HOME/.cargo/bin:$PATH\n");
        let root = t.root();
        let conf = root.join(native(CONF));
        t.write(&conf, "PATH=$HOME/.cargo/bin:$PATH\n");
        t.sync_mtime(&root.join(native(DOTS)), &conf);

        // The copy has nothing to do.
        let copy = "[[systems]]\ntype = \"copy-dir\"\nfrom = \"dots\"\nto = \"home\"\n";
        let p = try_plan(&t, copy).unwrap();
        assert_eq!(p.report.systems[0].unchanged, [conf]);

        assert_eq!(try_plan(&t, SYSTEMS).err().unwrap(), shared(root));
    }

    #[test]
    fn unchanged_in_both_systems() {
        let t = setup(PATHS);
        let root = t.root();
        let conf = root.join(native(CONF));
        t.write(&conf, PATHS);
        t.sync_mtime(&root.join(native(DOTS)), &conf);

        assert_eq!(try_plan(&t, SYSTEMS).err().unwrap(), shared(root));
    }

    /// A file another system writes below can't be both, which fails as soon
    /// as the second system asks for the path.
    #[test]
    fn written_below_a_file() {
        let t = Fixture::new();
        let root = t.root();
        t.write(root.join(native("one/x")), "x\n");
        t.write(root.join(native("two/x/y")), "y\n");

        let systems = r#"
[[systems]]
type = "copy-dir"
from = "one"
to = "home"

[[systems]]
type = "copy-dir"
from = "two"
to = "home"
"#;

        let x = root.join(native("home/x"));
        let error = try_plan(&t, systems).err().unwrap();
        let conflict = format!("multiple systems modify path `{}`", x.display());
        assert!(error.contains(&conflict), "{error}");
    }

    /// A link to a directory is already a directory to write into, so only
    /// the claims catch another system writing through it.
    #[cfg(unix)]
    #[test]
    fn written_below_a_link() {
        let t = Fixture::new();
        let root = t.root();
        t.mkdir(&root.join(native("dots/dir")));
        t.write(root.join(native("copied/f")), "f\n");
        t.mkdir(&root.join("home"));
        t.symlink("../dots/dir", &root.join(native("home/c")));

        let systems = r#"
[[systems]]
type = "link"
path = "home/c"
link = "dots/dir"

[[systems]]
type = "copy-dir"
from = "copied"
to = "home/c"
"#;

        let c = root.join("home/c");

        assert_eq!(
            try_plan(&t, systems).err().unwrap(),
            format!(
                "1 path(s) are written by more than one system, so what ends up there would \
                 depend on which runs last (change the configuration so that one system writes \
                 each)\n\
                 shared paths (each path must be written by one system only)\n\
                 \x20 ! {c}\n\
                 \x20     system #0 (link) from dots/dir\n\
                 \x20     system #1 (copy-dir) wants a directory there\n\
                 \x20     system #1 (copy-dir) writes {c}/f from copied/f\n",
                c = c.display(),
            )
        );
    }

    #[test]
    fn same_directory_with_different_files() {
        let t = Fixture::new();
        let root = t.root();
        t.write(root.join(native("one/.config/a")), "a\n");
        t.write(root.join(native("two/.config/b")), "b\n");

        let systems = r#"
[[systems]]
type = "copy-dir"
from = "one"
to = "home"

[[systems]]
type = "copy-dir"
from = "two"
to = "home"
"#;

        let p = try_plan(&t, systems).unwrap();
        assert_eq!(
            p.change(&root.join(native("home/.config/a"))).action,
            Action::Create
        );
        assert_eq!(
            p.change(&root.join(native("home/.config/b"))).action,
            Action::Create
        );
    }

    #[test]
    fn reported_with_systems_which_failed() {
        let t = setup("PATH=$HOME/.cargo/bin:$PATH\n");
        let root = t.root();
        t.write(root.join(native("templates/t.txt")), "# quickcfg: name\n");

        let systems = format!(
            "{SYSTEMS}\n[[systems]]\ntype = \"copy-dir\"\nfrom = \"templates\"\nto = \"out\"\n\
             templates = true\n"
        );

        let error = try_plan(&t, &systems).err().unwrap();
        assert!(error.starts_with(&shared(root)), "{error}");
        assert!(error.contains("missing key `name`"), "{error}");
    }
}
