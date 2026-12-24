//! Where symlinks lead to, in directories which are missing or symlinks
//! themselves.

use super::*;

fn data() -> Data {
    Data::new(None, [])
}

fn link(path: &str, link: &str) -> String {
    format!("[[systems]]\ntype = \"link\"\npath = \"{path}\"\nlink = \"{link}\"\n")
}

fn link_dir(from: &str, to: &str) -> String {
    format!("[[systems]]\ntype = \"link-dir\"\nfrom = \"{from}\"\nto = \"{to}\"\n")
}

/// `dots/a`, and a `~/.config` on another disk.
fn config_elsewhere() -> Fixture {
    let t = Fixture::new();
    t.write(t.root().join("dots/a"), "a\n");
    t.mkdir(&t.root().join("home"));
    t.mkdir(&t.root().join("disk/deep/er/config"));
    t.symlink("../disk/deep/er/config", &t.dirs().config);
    t
}

#[test]
fn missing_parents_are_created() {
    let t = Fixture::new();
    let home = t.root().join("home");
    let l = home.join("x/y/l");
    t.write(t.root().join("dots/a"), "a\n");
    t.mkdir(&home);

    let systems = link("qc://home/x/y/l", "dots/a");
    t.run(&systems, data());
    assert_eq!(t.read_link(&l), Path::new("../../../dots/a"));
    assert_eq!(t.read(&l), "a\n");
    assert_eq!(
        t.files().into_keys().collect::<Vec<_>>(),
        ["qc://home/x", "qc://home/x/y", "qc://home/x/y/l"]
    );

    // They are removed with it.
    t.run("systems = []\n", data());
    assert!(!t.exists(&home.join("x")));
}

#[test]
fn links_below_a_symlinked_directory_lead_to_their_target() {
    let t = config_elsewhere();
    let config = t.dirs().config;

    let systems = [
        link("qc://config/l", "dots/a"),
        link("qc://config/new/dir/l", "dots/a"),
        link_dir("dots", "qc://config/linked"),
    ]
    .concat();

    t.run(&systems, data());

    for name in ["l", "new/dir/l", "linked/a"] {
        assert_eq!(t.read(config.join(name)), "a\n", "{name}");
    }

    assert_eq!(
        t.read_link(&config.join("l")),
        Path::new("../../../../dots/a")
    );

    // And are up to date from then on.
    let p = t.plan_with(&["--plan"], &systems);
    assert_eq!(p.report.units().count(), 0);
}

#[test]
fn links_which_became_dangling_are_repointed() {
    let t = Fixture::new();
    let config = t.dirs().config;
    let moved = t.root().join("disk/deep/er/config");
    let systems = link("qc://config/l", "dots/a");

    t.write(t.root().join("dots/a"), "a\n");
    t.run(&systems, data());
    assert_eq!(t.read_link(&config.join("l")), Path::new("../../dots/a"));

    t.mkdir(moved.parent().unwrap());
    t.fs.rename(&config, &moved).unwrap();
    t.symlink("../disk/deep/er/config", &config);
    assert!(t.fs.metadata(config.join("l")).is_err());

    t.run(&systems, data());
    assert_eq!(t.read(config.join("l")), "a\n");
}

#[test]
fn links_which_lead_there_are_kept_as_written() {
    let t = config_elsewhere();
    let config = t.dirs().config;
    let target = t.root().join("dots/a");

    // Neither is what would be written, and `qc` made neither.
    let absolute = target.to_str().unwrap();
    let through = "../../../../home/.config/../../../../dots/a";
    t.symlink(absolute, &config.join("a"));
    t.symlink(through, &config.join("b"));

    let systems = [
        link_dir("dots", "qc://config"),
        link("qc://config/b", "dots/a"),
    ]
    .concat();

    t.run(&systems, data());
    assert_eq!(t.read_link(&config.join("a")), target);
    assert_eq!(t.read_link(&config.join("b")), Path::new(through));

    let files = t.files();
    assert_eq!(files["qc://config/a"].checksum, sha256(absolute));
    assert_eq!(files["qc://config/b"].checksum, sha256(through));
}

/// A link to a symlink follows it when that is changed, unlike one to what it
/// leads to now.
#[test]
fn links_past_a_symlink_are_not_the_same() {
    let t = Fixture::new();
    let l = t.root().join("l");
    t.write(t.root().join("v1"), "one\n");
    t.symlink("v1", &t.root().join("current"));
    t.symlink("v1", &l);

    let systems = link("l", "current");
    let error = t.try_run(&[], &systems, data()).unwrap_err();
    assert!(error.contains("(v1 -> current)"), "{error}");

    t.try_run(&["--force"], &systems, data()).unwrap();
    assert_eq!(t.read_link(&l), Path::new("current"));
}
