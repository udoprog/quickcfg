use super::walk;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::path::Path;
use terrarium::{Filesystem, Kind, MemoryFs};

fn put(fs: &MemoryFs, path: &str, contents: &str) {
    fs.put(path, contents.as_bytes()).unwrap();
}

fn dir(fs: &MemoryFs, path: &str) {
    fs.create_dir_all(Path::new(path)).unwrap();
}

/// The paths a walk of `root` lists, relative to it.
fn walked(fs: &MemoryFs, root: &str, global: &Gitignore) -> Vec<String> {
    let root = Path::new(root);

    walk(fs, root, global)
        .unwrap()
        .into_iter()
        .map(|e| {
            let path = e.path.strip_prefix(root).unwrap();
            path.to_string_lossy().replace('\\', "/")
        })
        .collect()
}

#[test]
fn nested_gitignore() {
    let fs = MemoryFs::new();
    dir(&fs, "/repo/.git");
    put(&fs, "/repo/.gitignore", "secret\n");
    put(&fs, "/repo/dots/.gitignore", "*.local\n!keep.local\n");
    put(&fs, "/repo/dots/a", "");
    put(&fs, "/repo/dots/secret", "");
    put(&fs, "/repo/dots/x.local", "");
    put(&fs, "/repo/dots/keep.local", "");
    put(&fs, "/repo/dots/sub/secret", "");
    put(&fs, "/repo/dots/sub/b.local", "");
    put(&fs, "/repo/dots/sub/c", "");

    assert_eq!(
        walked(&fs, "/repo/dots", &Gitignore::empty()),
        ["", ".gitignore", "a", "keep.local", "sub", "sub/c"]
    );
}

#[test]
fn ignored_directory_is_not_entered() {
    let fs = MemoryFs::new();
    dir(&fs, "/repo/.git");
    put(&fs, "/repo/.gitignore", "build/\n");
    put(&fs, "/repo/build/a", "");
    put(&fs, "/repo/src/build", "");

    assert_eq!(
        walked(&fs, "/repo", &Gitignore::empty()),
        ["", ".git", ".gitignore", "src", "src/build"]
    );
}

#[test]
fn hidden_files_are_listed() {
    let fs = MemoryFs::new();
    put(&fs, "/dots/.bashrc", "");
    put(&fs, "/dots/.config/app/settings", "");

    assert_eq!(
        walked(&fs, "/dots", &Gitignore::empty()),
        [
            "",
            ".bashrc",
            ".config",
            ".config/app",
            ".config/app/settings"
        ]
    );
}

#[test]
fn outside_a_repository() {
    let fs = MemoryFs::new();
    put(&fs, "/dots/.ignore", "skipped\n");
    put(&fs, "/dots/.gitignore", "kept\n");
    put(&fs, "/dots/skipped", "");
    put(&fs, "/dots/kept", "");

    let global = global(&["kept"]);

    assert_eq!(
        walked(&fs, "/dots", &global),
        ["", ".gitignore", ".ignore", "kept"]
    );
}

#[test]
fn ignore_files_above_the_root() {
    let fs = MemoryFs::new();
    put(&fs, "/home/.ignore", "a\n");
    put(&fs, "/home/.gitignore", "b\n");
    put(&fs, "/home/repo/.gitignore", "c\n");
    dir(&fs, "/home/repo/.git");
    put(&fs, "/home/repo/src/a", "");
    put(&fs, "/home/repo/src/b", "");
    put(&fs, "/home/repo/src/c", "");
    put(&fs, "/home/repo/src/d", "");

    // `.ignore` files apply above the repository, `.gitignore` files only up
    // to its root.
    assert_eq!(
        walked(&fs, "/home/repo/src", &Gitignore::empty()),
        ["", "b", "d"]
    );
}

#[test]
fn ignore_wins_over_gitignore() {
    let fs = MemoryFs::new();
    dir(&fs, "/repo/.git");
    put(&fs, "/repo/.gitignore", "a\n");
    put(&fs, "/repo/.ignore", "!a\n");
    put(&fs, "/repo/a", "");

    assert_eq!(
        walked(&fs, "/repo", &Gitignore::empty()),
        ["", ".git", ".gitignore", ".ignore", "a"]
    );
}

#[test]
fn git_info_exclude() {
    let fs = MemoryFs::new();
    put(&fs, "/repo/.git/info/exclude", "excluded\n");
    put(&fs, "/repo/dots/excluded", "");
    put(&fs, "/repo/dots/kept", "");

    assert_eq!(walked(&fs, "/repo/dots", &Gitignore::empty()), ["", "kept"]);
}

#[test]
fn git_info_exclude_of_a_worktree() {
    let fs = MemoryFs::new();
    put(&fs, "/main/.git/info/exclude", "excluded\n");
    put(&fs, "/main/.git/worktrees/wt/commondir", "../..\n");
    put(&fs, "/wt/.git", "gitdir: /main/.git/worktrees/wt\n");
    put(&fs, "/wt/excluded", "");
    put(&fs, "/wt/kept", "");

    assert_eq!(
        walked(&fs, "/wt", &Gitignore::empty()),
        ["", ".git", "kept"]
    );
}

#[test]
fn global_excludes_inside_a_repository() {
    let fs = MemoryFs::new();
    dir(&fs, "/repo/.git");
    put(&fs, "/repo/a.swp", "");
    put(&fs, "/repo/a", "");

    assert_eq!(walked(&fs, "/repo", &global(&["*.swp"])), ["", ".git", "a"]);
}

#[test]
fn symlinks_are_not_followed() {
    let fs = MemoryFs::new();
    put(&fs, "/elsewhere/file", "");
    put(&fs, "/dots/a", "");
    fs.symlink(Path::new("/elsewhere"), Path::new("/dots/link"))
        .unwrap();

    let entries = walk(&fs, Path::new("/dots"), &Gitignore::empty()).unwrap();
    let paths = entries.iter().map(|e| e.path.as_path()).collect::<Vec<_>>();
    assert_eq!(
        paths,
        [
            Path::new("/dots"),
            Path::new("/dots/a"),
            Path::new("/dots/link")
        ]
    );
    assert_eq!(entries[2].metadata.kind(), Kind::Symlink);
}

#[test]
fn symlinked_root_is_followed() {
    let fs = MemoryFs::new();
    put(&fs, "/real/a", "");
    fs.symlink(Path::new("/real"), Path::new("/dots")).unwrap();

    let entries = walk(&fs, Path::new("/dots"), &Gitignore::empty()).unwrap();
    let paths = entries.iter().map(|e| e.path.as_path()).collect::<Vec<_>>();
    assert_eq!(paths, [Path::new("/dots"), Path::new("/dots/a")]);
    assert_eq!(entries[0].metadata.kind(), Kind::Symlink);
}

#[test]
fn file_root() {
    let fs = MemoryFs::new();
    put(&fs, "/file", "");

    assert_eq!(walked(&fs, "/file", &Gitignore::empty()), [""]);
}

#[test]
fn missing_root() {
    let fs = MemoryFs::new();
    assert!(walk(&fs, Path::new("/missing"), &Gitignore::empty()).is_err());
}

fn global(lines: &[&str]) -> Gitignore {
    let mut builder = GitignoreBuilder::new("/");

    for line in lines {
        builder.add_line(None, line).unwrap();
    }

    builder.build().unwrap()
}
