use std::collections::BTreeMap;
use std::io;

use relative_path::{RelativePath, RelativePathBuf};

use super::{Files, apply, convert, plan};

#[derive(Default)]
struct Memory {
    files: BTreeMap<RelativePathBuf, String>,
    fail_create: Option<RelativePathBuf>,
}

impl Memory {
    fn new(files: &[(&str, &str)]) -> Self {
        Self {
            files: files
                .iter()
                .map(|(path, contents)| (RelativePathBuf::from(*path), contents.to_string()))
                .collect(),
            fail_create: None,
        }
    }

    fn paths(&self) -> Vec<&str> {
        self.files.keys().map(|p| p.as_str()).collect()
    }

    fn get(&self, path: &str) -> &str {
        self.files
            .get(RelativePath::new(path))
            .map(String::as_str)
            .unwrap_or_else(|| panic!("missing {path}"))
    }
}

impl Files for Memory {
    fn read(&self, path: &RelativePath) -> io::Result<Option<String>> {
        Ok(self.files.get(path).cloned())
    }

    fn list(&self, dir: &RelativePath) -> io::Result<Vec<(String, bool)>> {
        let mut out = BTreeMap::new();

        for path in self.files.keys() {
            let Ok(rest) = path.strip_prefix(dir) else {
                continue;
            };

            let mut it = rest.components();

            if let Some(first) = it.next() {
                out.insert(first.as_str().to_string(), it.next().is_some());
            }
        }

        Ok(out.into_iter().collect())
    }

    fn create(&mut self, path: &RelativePath, contents: &str) -> io::Result<()> {
        if self.fail_create.as_deref() == Some(path) || self.files.contains_key(path) {
            return Err(io::Error::other("cannot create"));
        }

        self.files.insert(path.to_owned(), contents.to_string());
        Ok(())
    }

    fn remove(&mut self, path: &RelativePath) -> io::Result<()> {
        self.files.remove(path);
        Ok(())
    }
}

fn toml(source: &str) -> String {
    let (text, lost) = convert(source, false).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(!lost, "comments were lost converting:\n{source}");
    text
}

fn errors(source: &str) -> Vec<String> {
    match convert(source, false) {
        Ok((text, _)) => panic!("expected errors, got:\n{text}"),
        Err(errors) => errors,
    }
}

#[test]
fn comments_kept() {
    let source = r#"# Data for every machine.

# Who I am.
name: John Doe # full name
email: john@example.com

# Editor settings.
editor:
  # The command.
  command: vim # not emacs
  args: [-p]
packages: # always installed
  # Version control.
  - git
  - zsh # shell
# End of file.
"#;

    assert_eq!(
        toml(source),
        r#"# Data for every machine.

# Who I am.
name = "John Doe" # full name
email = "john@example.com"
packages = [ # always installed
    # Version control.
    "git",
    "zsh", # shell
]

# Editor settings.
[editor]
# The command.
command = "vim" # not emacs
args = ["-p"]
# End of file.
"#
    );
}

#[test]
fn systems_arrays() {
    let source = r#"hierarchy:
  - secrets.yml
  - db/{distro}.yml
  - db/common.yml

systems:
  # Dotfiles.
  - type: copy-dir
    from: home
    to: home://
    templates: true
  - type: install
    provider: pip3
"#;

    let (text, lost) = convert(source, true).expect("converts");
    assert!(!lost);

    assert_eq!(
        text,
        r#"hierarchy = [
    "secrets.toml",
    "db/{distro}.toml",
    "db/common.toml",
]

# Dotfiles.
[[systems]]
type = "copy-dir"
from = "home"
to = "home://"
templates = true

[[systems]]
type = "install"
provider = "pip3"
"#
    );

    let config = crate::Config::parse(&text).expect("loads");
    assert_eq!(config.systems.len(), 2);
}

#[test]
fn nested_only_for() {
    let source = r#"systems:
  - type: only-for
    os: windows
    # Windows only.
    systems:
      - type: link
        path: home://AppData/x
        link: x
  - type: link-dir
    from: bin
    to: home://bin
"#;

    assert_eq!(
        toml(source),
        r#"[[systems]]
type = "only-for"
os = "windows"

# Windows only.
[[systems.systems]]
type = "link"
path = "home://AppData/x"
link = "x"

[[systems]]
type = "link-dir"
from = "bin"
to = "home://bin"
"#
    );
}

#[test]
fn values() {
    let source = "a: 1\nb: 1.5\nc: -0.0\nd: .inf\ne: true\nf: 'C:\\dir'\ng: \"it's \\\"q\\\"\"\nh: {}\nk.x: [[1, 2], [3]]\nm: [{a: 1}, {b: 2}]\n";

    assert_eq!(
        toml(source),
        r#"a = 1
b = 1.5
c = -0.0
d = inf
e = true
f = 'C:\dir'
g = "it's \"q\""
h = {}
"k.x" = [[1, 2], [3]]

[[m]]
a = 1

[[m]]
b = 2
"#
    );
}

#[test]
fn multiline_strings() {
    let source = "script: |\n  echo \"hi\"\n  echo \"\"\"\nlist:\n  - |\n    one\n    two\nflow: [\"a\\nb\"]\n";

    assert_eq!(
        toml(source),
        "script = \"\"\"\necho \"hi\"\necho \\\"\\\"\"\n\"\"\"\nlist = [\n    \"\"\"\none\ntwo\n\"\"\",\n]\nflow = [\"a\\nb\"]\n"
    );
}

#[test]
fn quoted_and_odd_keys() {
    let source = "\"pip3::packages\": [a] # pip\n'it''s': 2\n? complex\n: 3\n";
    let (text, _) = convert(source, false).expect("converts");
    assert!(text.starts_with("\"pip3::packages\" = [\"a\"] # pip\n\"it's\" = 2\n"));
}

#[test]
fn empty_document() {
    assert_eq!(toml("# Nothing yet.\n"), "# Nothing yet.\n");
    assert_eq!(toml(""), "");
}

#[test]
fn null_value() {
    assert_eq!(
        errors("a:\n  b: ~\n  c:\n    - 1\n    -\n"),
        [
            "a.b: null value, which TOML cannot represent; remove it or give it a value",
            "a.c[1]: null value, which TOML cannot represent; remove it or give it a value",
        ]
    );
}

#[test]
fn mixed_array() {
    assert_eq!(
        errors("systems:\n  - args: [--x, 1]\n"),
        ["systems[0].args: list mixes strings and integers (item 1), which TOML cannot represent"]
    );
    assert_eq!(
        errors("xs: [1, 1.5]\n"),
        ["xs: list mixes integers and floats (item 1), which TOML cannot represent"]
    );
}

#[test]
fn non_string_key() {
    assert_eq!(
        errors("ports:\n  80: http\n\"a b\":\n  true: x\n"),
        [
            "ports: key `80` is not a string, which TOML cannot represent",
            "\"a b\": key `true` is not a string, which TOML cannot represent",
        ]
    );
}

#[test]
fn top_level_list() {
    assert_eq!(
        errors("- a\n- b\n"),
        ["the top level is a list, but a TOML document must be a table"]
    );
    assert_eq!(
        errors("hello\n"),
        ["the top level is not a mapping, but a TOML document must be a table"]
    );
}

#[test]
fn tagged_value() {
    assert_eq!(
        errors("a: !thing x\n"),
        ["a: tagged value `!thing`, which TOML cannot represent"]
    );
}

fn config() -> Memory {
    Memory::new(&[
        (
            "quickcfg.yml",
            "hierarchy:\n  - secrets.yml\n  - db/distro/{distro}.yml\n  - db/{os}/common.yml\n  - db/common.yml\n  - db/missing.yml\nsystems: []\n",
        ),
        ("secrets.yml", "token: abc\n"),
        ("db/distro/fedora.yml", "packages: [dnf]\n"),
        ("db/distro/debian.yml", "packages: [apt]\n"),
        ("db/distro/.hidden.yml", "x: 1\n"),
        ("db/distro/notes.txt", "not yaml"),
        ("db/linux/common.yml", "a: 1\n"),
        ("db/common.yml", "name: me\n"),
        ("templates/other.yml", "x: 1\n"),
        (".state.yml", "last_update: {}\n"),
    ])
}

#[test]
fn hierarchy_files() {
    let mut files = config();
    let migration = plan(&files).expect("plans");
    assert!(migration.warnings.is_empty(), "{:?}", migration.warnings);

    let converted = migration
        .files
        .iter()
        .map(|c| (c.from.as_str(), c.to.as_str()))
        .collect::<Vec<_>>();

    assert_eq!(
        converted,
        [
            ("quickcfg.yml", "quickcfg.toml"),
            ("db/common.yml", "db/common.toml"),
            ("db/distro/debian.yml", "db/distro/debian.toml"),
            ("db/distro/fedora.yml", "db/distro/fedora.toml"),
            ("db/linux/common.yml", "db/linux/common.toml"),
            ("secrets.yml", "secrets.toml"),
        ]
    );

    apply(&mut files, &migration).expect("applies");

    assert_eq!(
        files.paths(),
        [
            ".state.yml",
            "db/common.toml",
            "db/distro/.hidden.yml",
            "db/distro/debian.toml",
            "db/distro/fedora.toml",
            "db/distro/notes.txt",
            "db/linux/common.toml",
            "quickcfg.toml",
            "secrets.toml",
            "templates/other.yml",
        ]
    );

    assert_eq!(
        files.get("quickcfg.toml"),
        "hierarchy = [\n    \"secrets.toml\",\n    \"db/distro/{distro}.toml\",\n    \"db/{os}/common.toml\",\n    \"db/common.toml\",\n    \"db/missing.toml\",\n]\nsystems = []\n"
    );
    assert_eq!(files.get("db/distro/fedora.toml"), "packages = [\"dnf\"]\n");

    // The converted files load with the TOML reader.
    let config = crate::Config::parse(files.get("quickcfg.toml")).expect("loads");
    assert_eq!(config.hierarchy.len(), 5);
    toml::from_str::<crate::hierarchy::Table>(files.get("db/distro/fedora.toml")).expect("loads");
}

#[test]
fn all_or_nothing_on_conversion_errors() {
    let mut files = config();
    files.files.insert(
        "db/distro/debian.yml".into(),
        "packages: [apt, 1]\nx: ~\n".into(),
    );
    files
        .files
        .insert("db/common.toml".into(), "name = 'me'\n".into());

    let before = files.files.clone();
    let error = plan(&files).expect_err("fails").to_string();

    assert_eq!(
        error,
        "cannot convert the configuration to TOML, nothing was changed:\n  \
         db/common.toml: already exists\n  \
         db/distro/debian.yml: packages: list mixes strings and integers (item 1), which TOML cannot represent\n  \
         db/distro/debian.yml: x: null value, which TOML cannot represent; remove it or give it a value"
    );
    assert_eq!(files.files, before);
}

#[test]
fn all_or_nothing_on_write_errors() {
    let mut files = config();
    let migration = plan(&files).expect("plans");
    let before = files.files.clone();

    files.fail_create = Some("db/distro/fedora.toml".into());
    apply(&mut files, &migration).expect_err("fails");

    assert_eq!(files.files, before);
}

#[test]
fn missing_config() {
    let files = Memory::new(&[("db/common.yml", "a: 1\n")]);
    let error = plan(&files).expect_err("fails").to_string();
    assert_eq!(error, "quickcfg.yml not found in the configuration root");
}

#[test]
fn unconvertible_hierarchy_entries() {
    let files = Memory::new(&[(
        "quickcfg.yml",
        "hierarchy:\n  - secrets.json\n  - db/common.yml\n",
    )]);

    let migration = plan(&files).expect("plans");
    assert_eq!(
        migration.warnings,
        ["hierarchy entry `secrets.json` does not name a .yml file and is left as is"]
    );
    assert_eq!(
        migration.files.first().map(|c| c.contents.as_str()),
        Some("hierarchy = [\n    \"secrets.json\",\n    \"db/common.toml\",\n]\n")
    );
}

#[test]
fn comments_around_nested_blocks() {
    let source = "---\n# About a.\na: # the a table\n  b: 1 # last in a\nc: 2\nd:\n  - x: 1 # last x\ne: 3\n";

    assert_eq!(
        toml(source),
        r#"c = 2
e = 3

# About a.
[a] # the a table
b = 1 # last in a

[[d]]
x = 1 # last x
"#
    );
}

#[test]
fn single_item_block_list() {
    assert_eq!(
        toml(
            "requires:\n  - rust\nlong:\n  - aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n"
        ),
        "requires = [\"rust\"]\nlong = [\n    \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\n]\n"
    );
}
