use super::*;
use crate::{Config, Dirs};
use clap::Parser;
use std::collections::HashMap;

struct Planned {
    plan: Plan,
    report: Report,
}

fn plan(root: &Path, args: &[&str], yaml: &str) -> Planned {
    try_plan(root, args, yaml, Data::new(None, [])).unwrap()
}

/// Plan, returning the first system error.
fn try_plan(root: &Path, args: &[&str], yaml: &str, data: Data) -> Result<Planned, String> {
    let opts = Opts::try_parse_from(["qc"].iter().chain(args)).unwrap();
    let config = Config::default();
    let now = Timestamp::now();
    let state = State::new(&config, now);
    let facts = Facts::new([]);
    let packages = <packages::Provider as Default>::default();
    let allocator = UnitAllocator::default();
    let file_system = FileSystem::new(&opts, &root.join(".state"), &allocator, &data);
    let git_system = git::setup().unwrap();
    let systems = serde_yaml::from_str::<Vec<System>>(yaml).unwrap();
    let systems = systems.iter().collect::<Vec<_>>();
    let dirs = dirs(root);

    let (plan, errors) = Plan::build(
        &systems,
        PlanInput {
            root,
            dirs: Some(&dirs),
            facts: &facts,
            data: &data,
            environment: &HashMap::from([("HOME".to_string(), "/home/me".to_string())]),
            packages: &packages,
            allocator: &allocator,
            file_system: &file_system,
            state: &state,
            now,
            opts: &opts,
            git_system: &*git_system,
        },
    )
    .unwrap();

    if let Some(e) = errors.first() {
        return Err(format!("{}: {:?}", e.system, e.error));
    }

    file_system.validate().unwrap();
    let report = plan.report(&data, &state).unwrap();
    Ok(Planned { plan, report })
}

impl Planned {
    fn text(&self, options: TextOptions) -> String {
        let mut text = Vec::new();
        self.report.write_text(&mut text, &options).unwrap();
        let text = String::from_utf8(text).unwrap();
        anstream::adapter::strip_str(&text).to_string()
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
    FileSystem::touch(to, &modified).unwrap();
}

fn age(path: &Path) {
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    FileSystem::touch(path, &old).unwrap();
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
        "- type: copy-dir\n  from: src\n  to: dst\n",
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
        "- type: copy-dir\n  from: src\n  to: dst\n  templates: true\n",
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

    let text = p.text(TextOptions::default());
    assert!(text.contains("│ -no\n      │ +yes\n"), "{text}");
}

#[test]
fn templates_checked_when_fresh() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // The destination is as new as the template, so it would not be rendered.
    write(&root.join("src/t.txt"), "{{#if true}}broken\n");
    write(&root.join("dst/t.txt"), "broken\n");
    sync_mtime(&root.join("src/t.txt"), &root.join("dst/t.txt"));

    let yaml = "- type: copy-dir\n  from: src\n  to: dst\n  templates: true\n";
    let error = try_plan(root, &["--plan"], yaml, Data::new(None, []))
        .err()
        .unwrap();
    assert!(error.contains("t.txt"), "{error}");

    write(&root.join("src/t.txt"), "# quickcfg: name\n");
    sync_mtime(&root.join("src/t.txt"), &root.join("dst/t.txt"));
    let error = try_plan(root, &["--plan"], yaml, Data::new(None, []))
        .err()
        .unwrap();
    assert!(error.contains("missing key `name`"), "{error}");
}

fn hierarchy(yaml: &str) -> Data {
    Data::new(None, [serde_yaml::from_str(yaml).unwrap()])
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

    let yaml = "- type: copy-dir\n  from: src\n  to: dst\n  templates: jinja\n";
    let data = || hierarchy("git:\n  email: me@example.com\nhobbies: [a, b]\n");
    let p = try_plan(root, &["--plan"], yaml, data()).unwrap();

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
    let error = try_plan(root, &["--plan"], yaml, data()).err().unwrap();
    assert!(error.contains("same.txt"), "{error}");
}

#[test]
fn text_truncates_diffs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let long = (0..100).map(|n| format!("{n}\n")).collect::<String>();
    write(&root.join("src/long.txt"), &long);

    let p = plan(
        root,
        &["--plan"],
        "- type: copy-dir\n  from: src\n  to: dst\n",
    );

    let short = p.text(TextOptions::default());
    assert!(short.contains("+ create"), "{short}");
    assert!(short.contains("│ +38\n"), "{short}");
    assert!(!short.contains("│ +39\n"), "{short}");
    assert!(
        short.contains("61 more line(s), use --full-diff"),
        "{short}"
    );

    let full = p.text(TextOptions { full_diff: true });
    assert!(full.contains("│ +99\n"), "{full}");
    assert!(!full.contains("more line(s)"), "{full}");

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

    let yaml = "\
- type: copy-dir
  id: first
  from: one
  to: out1
- type: copy-dir
  requires: [first]
  from: two
  to: out2
";
    let p = plan(root, &["--plan"], yaml);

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

    let yaml = "- type: link-dir\n  from: dots\n  to: home\n- type: link\n  path: home/c\n  link: dots/a\n";
    let p = plan(root, &["--plan", "--force"], yaml);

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

    let yaml = "\
- type: copy-dir
  id: first
  from: one
  to: out1
- type: copy-dir
  requires: [first]
  from: two
  to: out2
";
    let p = plan(root, &["--plan"], yaml);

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

#[cfg(target_os = "linux")]
mod path {
    use super::*;

    const YAML: &str = "\
- type: path
  paths:
    - qc://bin
    - qc://home/missing
    - qc://home/.cargo/bin
    - '{root}/opt/bin'
";

    fn yaml(root: &Path) -> String {
        YAML.replace("{root}", root.to_str().unwrap())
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

        let p = plan(root, &["--plan"], &yaml(root));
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

        let p = plan(root, &["--plan"], &yaml(root));
        let (conf, _) = files(root);
        assert_eq!(new_text(&p, &conf), "PATH=$HOME/.cargo/bin:$PATH\n");
    }

    #[test]
    fn no_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("home")).unwrap();

        let p = plan(root, &["--plan"], &yaml(root));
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

        let p = plan(root, &["--plan"], &yaml(root));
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
    fn unsupported_characters() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        fs::create_dir_all(root.join("a:b")).unwrap();
        let yaml = "- type: path\n  paths: ['a:b']\n";
        let error = try_plan(root, &["--plan"], yaml, Data::new(None, []))
            .err()
            .unwrap();
        assert!(error.contains("unsupported character ':'"), "{error}");
    }
}
