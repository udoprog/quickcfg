//! Open configuration files in the user's editor.

use because::Context as _;
use fanfare::Scope;
use relative_path::RelativePath;
use std::ffi::OsString;
use std::iter::Peekable;
use std::mem;
use std::path::{Component, Path, PathBuf};
use std::str::Chars;

use crate::error::{Message, Result};
use crate::git::Git;
use crate::state::FileRecord;
use crate::{Command, Dirs, DiskState};

/// Variables naming the editor, in order of preference.
const VARIABLES: [&str; 2] = ["VISUAL", "EDITOR"];

/// The files to edit to change a path which `qc` has written.
#[derive(Debug, PartialEq, Eq)]
pub struct Sources {
    /// The source of the path, if it can be edited, then the configuration.
    pub files: Vec<PathBuf>,
    /// Which system wrote the path, if it has no source to edit.
    pub note: Option<String>,
}

/// Where to find the sources of a path.
pub struct Lookup<'a> {
    /// What relative paths are relative to.
    pub cwd: &'a Path,
    /// The configuration root.
    pub root: &'a Path,
    /// The configuration file.
    pub config: &'a Path,
    pub dirs: Option<&'a Dirs>,
}

impl Lookup<'_> {
    /// Find the sources of `path` among the files recorded in `state`.
    ///
    /// Only a source which `is_file` and is in the configuration root is
    /// edited.
    pub fn sources(
        &self,
        state: &DiskState,
        path: &Path,
        is_file: impl Fn(&Path) -> bool,
    ) -> Result<Sources> {
        let path = absolute(self.cwd, path);

        let Some(file) = find(state, self.dirs, &path) else {
            return Err(Message::NotManaged(path).into());
        };

        let source = file.source.as_deref().map(|source| {
            if Path::new(source).is_absolute() {
                PathBuf::from(source)
            } else {
                RelativePath::new(source).to_path(self.root)
            }
        });

        let root = absolute(self.cwd, self.root);

        let editable = source
            .as_deref()
            .filter(|s| absolute(self.cwd, s).starts_with(&root) && is_file(s));

        let note = editable.is_none().then(|| {
            let id = match &file.system_id {
                Some(id) => format!(" `{id}`"),
                None => String::new(),
            };

            let from = match &source {
                Some(source) => format!(
                    " from {}, which is not a file in the configuration root",
                    source.display()
                ),
                None => String::from(" without a source file"),
            };

            format!(
                "{} is written by system #{}{id} ({}){from}",
                path.display(),
                file.system_index,
                file.system_type,
            )
        });

        let mut files = Vec::new();
        files.extend(editable.map(Path::to_owned));
        files.push(self.config.to_owned());
        Ok(Sources { files, note })
    }
}

/// Make `path` absolute against `cwd`, resolving `.` and `..` without looking
/// at the filesystem, so that a symlink is not followed.
fn absolute(cwd: &Path, path: &Path) -> PathBuf {
    let mut out = PathBuf::new();

    for component in cwd.join(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            component => out.push(component),
        }
    }

    out
}

/// Find what was written to `path`, by the path itself or else by its URI,
/// which still matches if the user's directories have moved.
fn find<'a>(state: &'a DiskState, dirs: Option<&Dirs>, path: &Path) -> Option<&'a FileRecord> {
    state
        .files
        .values()
        .filter(|file| Path::new(&file.path) == path)
        .max_by_key(|file| file.updated)
        .or_else(|| state.files.get(&dirs?.uri(path)?))
}

/// Commits what the editor changes in the configuration repository.
///
/// Made before the editor is opened, to tell the changes it makes apart from
/// those which were there already.
pub struct Commit<'a> {
    git: &'a dyn Git,
    /// The files being edited, as paths in the repository.
    paths: Vec<String>,
    /// The paths which had uncommitted changes before editing.
    dirty: Vec<String>,
}

impl<'a> Commit<'a> {
    /// Prepare to commit `files` in the repository at `root`.
    ///
    /// Files outside of `root` are never committed.
    pub fn new(git: &'a dyn Git, cwd: &Path, root: &Path, files: &[PathBuf]) -> Result<Self> {
        let root = absolute(cwd, root);

        let paths = files
            .iter()
            .filter_map(|file| repo_path(&root, &absolute(cwd, file)))
            .collect::<Vec<_>>();

        let changes = git.changes()?;
        let dirty = paths
            .iter()
            .filter(|path| changes.contains(path))
            .cloned()
            .collect();

        Ok(Self { git, paths, dirty })
    }

    /// Commit the files which the editor changed, together in one commit.
    ///
    /// A file which had uncommitted changes before editing is left alone, since
    /// those changes might not be the user's to commit.
    pub fn run(self, scope: &Scope) -> Result<()> {
        let changes = self.git.changes()?;
        let mut paths = Vec::new();

        for path in &self.paths {
            if !changes.contains(path) {
                continue;
            }

            if self.dirty.contains(path) {
                scope.warning(format_args!(
                    "{path} had uncommitted changes before editing, so it was not committed"
                ));
                continue;
            }

            paths.push(path.as_str());
        }

        if paths.is_empty() {
            return Ok(());
        }

        let message = format!("Edit {}", paths.join(", "));
        self.git.commit(&paths, &message)?;
        scope.note(format_args!("committed: {message}"));
        scope.hint("run `qc sync` to push it, and `qc` to apply it");
        Ok(())
    }
}

/// The path of `file` in the repository at `root`, the way git names it, if
/// it is in it.
fn repo_path(root: &Path, file: &Path) -> Option<String> {
    let relative = file.strip_prefix(root).ok()?;
    let mut out = String::new();

    for component in relative.components() {
        let Component::Normal(name) = component else {
            return None;
        };

        if !out.is_empty() {
            out.push('/');
        }

        out.push_str(name.to_str()?);
    }

    (!out.is_empty()).then_some(out)
}

/// Open `paths` in the editor and return the exit code of the editor.
pub fn run(scope: &Scope, paths: &[PathBuf]) -> Result<i32> {
    let command = command(|name| std::env::var_os(name), !cfg!(windows), paths)?;
    let program = command.name.display().to_string();

    let status = command
        .status_in(scope)
        .with_context(|| Message::RunningEditor(program.clone()))?;

    status
        .code()
        .with_context(|| Message::EditorNotExited { program, status })
}

/// Build the command which edits `paths`, looking up variables using `var`.
///
/// Variables which are unset or blank are skipped.
fn command(
    var: impl Fn(&str) -> Option<OsString>,
    escapes: bool,
    paths: &[PathBuf],
) -> Result<Command> {
    for name in VARIABLES {
        let Some(value) = var(name) else {
            continue;
        };

        let Some(value) = value.to_str() else {
            return Err(Message::NotUnicode(name).into());
        };

        if value.trim().is_empty() {
            continue;
        }

        let mut words = split(value, escapes)
            .with_context(|| Message::InvalidEditor {
                name,
                value: value.to_owned(),
            })?
            .into_iter();

        let Some(program) = words.next().filter(|p| !p.is_empty()) else {
            return Err(Message::MissingProgram {
                name,
                value: value.to_owned(),
            }
            .into());
        };

        let mut command = Command::new(program);
        command.args(words);
        command.args(paths);
        return Ok(command);
    }

    Err(Message::MissingEditor.into())
}

/// Split a string into words following shell quoting rules, without any
/// expansion.
///
/// Backslash only escapes if `escapes` is set, since it separates paths on
/// Windows.
fn split(input: &str, escapes: bool) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    // Distinguishes an empty quoted word from no word.
    let mut pending = false;
    let mut it = input.chars().peekable();

    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if mem::take(&mut pending) {
                    words.push(mem::take(&mut word));
                }
            }
            '\'' => {
                pending = true;

                loop {
                    match it.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Err(Message::UnterminatedSingleQuote.into()),
                    }
                }
            }
            '"' => {
                pending = true;
                double_quoted(&mut it, escapes, &mut word)?;
            }
            '\\' if escapes => match it.next() {
                // Line continuation.
                Some('\n') => {}
                Some(c) => {
                    pending = true;
                    word.push(c);
                }
                None => return Err(Message::TrailingBackslash.into()),
            },
            c => {
                pending = true;
                word.push(c);
            }
        }
    }

    if pending {
        words.push(word);
    }

    Ok(words)
}

/// Read the remainder of a double quoted string into `word`.
fn double_quoted(it: &mut Peekable<Chars<'_>>, escapes: bool, word: &mut String) -> Result<()> {
    while let Some(c) = it.next() {
        match c {
            '"' => return Ok(()),
            '\\' if escapes => match it.next_if(|c| matches!(c, '"' | '\\' | '$' | '`' | '\n')) {
                Some('\n') => {}
                Some(c) => word.push(c),
                None => word.push('\\'),
            },
            c => word.push(c),
        }
    }

    Err(Message::UnterminatedDoubleQuote.into())
}

#[cfg(test)]
mod tests {
    use super::{Commit, Lookup, Sources, command, repo_path, split};
    use crate::error::Result;
    use crate::state::{FileKind, FileRecord};
    use crate::testing::{FakeGit, native};
    use crate::{Db, Dirs, DiskState, Timestamp};
    use fanfare::testing::Recorder;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    fn record(path: &str, system_type: &str, source: Option<&str>) -> FileRecord {
        FileRecord {
            path: path.to_owned(),
            kind: FileKind::File,
            checksum: None,
            system_index: 2,
            system_id: None,
            system_type: system_type.to_owned(),
            source: source.map(str::to_owned),
            updated: Timestamp::from_millis(1).unwrap(),
        }
    }

    /// Look up `path` from `/h` in a database holding `files`, where
    /// everything but `/cfg/home` is a file.
    fn lookup(files: &[(&str, FileRecord)], path: &str) -> Result<Sources> {
        let mut state = DiskState::default();

        for (uri, file) in files {
            state.files.insert((*uri).to_owned(), file.clone());
        }

        let db = Db::snapshot(Path::new("/nonexistent/qc.db"))?;
        db.save(&state)?;

        let dirs = Dirs {
            home: PathBuf::from("/h"),
            bin: None,
            data: PathBuf::from("/h/.local/share"),
            cache: PathBuf::from("/h/.cache"),
            config: PathBuf::from("/h/.config"),
        };

        let lookup = Lookup {
            cwd: Path::new("/h"),
            root: Path::new("/cfg"),
            config: Path::new("/cfg/quickcfg.toml"),
            dirs: Some(&dirs),
        };

        lookup.sources(&db.load()?, Path::new(path), |p| {
            p != Path::new("/cfg/home")
        })
    }

    fn opened(files: &[&str]) -> Sources {
        Sources {
            files: files.iter().map(PathBuf::from).collect(),
            note: None,
        }
    }

    #[test]
    fn sources_are_found_by_path() {
        let files = [(
            "qc://home/.bashrc",
            record("/h/.bashrc", "copy-dir", Some("home/.bashrc")),
        )];

        let expected = opened(&["/cfg/home/.bashrc", "/cfg/quickcfg.toml"]);

        for path in ["/h/.bashrc", ".bashrc", "./.bashrc", "x/../.bashrc"] {
            assert_eq!(lookup(&files, path).unwrap(), expected, "{path}");
        }
    }

    #[test]
    fn latest_record_of_a_path_wins() {
        let newer = FileRecord {
            updated: Timestamp::from_millis(2).unwrap(),
            ..record("/h/a", "copy-dir", Some("new"))
        };

        let files = [
            ("/h/a", newer),
            ("qc://home/a", record("/h/a", "copy-dir", Some("old"))),
        ];

        let expected = opened(&["/cfg/new", "/cfg/quickcfg.toml"]);
        assert_eq!(lookup(&files, "a").unwrap(), expected);
    }

    #[test]
    fn sources_are_found_by_uri() {
        let files = [(
            "qc://config/git/config",
            record("/old/git/config", "link", Some("gitconfig")),
        )];

        let expected = opened(&["/cfg/gitconfig", "/cfg/quickcfg.toml"]);
        assert_eq!(lookup(&files, ".config/git/config").unwrap(), expected);
    }

    #[test]
    fn only_the_configuration_is_opened_without_a_source() {
        let files = [("qc://home/a", record("/h/a", "path", None))];
        let sources = lookup(&files, "a").unwrap();
        assert_eq!(sources.files, [Path::new("/cfg/quickcfg.toml")]);
        assert_eq!(
            sources.note.unwrap(),
            format!(
                "{} is written by system #2 (path) without a source file",
                native("/h/a").display()
            )
        );
    }

    #[test]
    fn only_files_in_the_root_are_opened() {
        // An absolute path on Windows needs a drive.
        let outside = if cfg!(windows) {
            "C:/usr/share/a"
        } else {
            "/usr/share/a"
        };

        for source in ["home", outside, "../a"] {
            let file = FileRecord {
                system_id: Some("dots".to_owned()),
                ..record("/h/a", "link", Some(source))
            };

            let sources = lookup(&[("qc://home/a", file)], "a").unwrap();
            assert_eq!(sources.files, [Path::new("/cfg/quickcfg.toml")], "{source}");

            let note = sources.note.unwrap();
            assert!(note.contains("system #2 `dots` (link) from "), "{note}");
        }
    }

    #[test]
    fn unrecorded_path_is_an_error() {
        let files = [("qc://home/a", record("/h/a", "copy-dir", Some("a")))];
        let error = lookup(&files, "b").unwrap_err().to_string();
        let expected = format!("{} is not managed by qc", native("/h/b").display());
        assert!(error.starts_with(&expected), "{error}");
    }

    #[test]
    fn files_are_opened_in_order() {
        let var = |name: &str| (name == "EDITOR").then(|| OsString::from("vi"));
        let paths = [PathBuf::from("source"), PathBuf::from("quickcfg.toml")];
        let command = command(var, true, &paths).unwrap();
        assert_eq!(command.args, ["source", "quickcfg.toml"]);
    }

    fn select(vars: &[(&str, &str)]) -> Result<Vec<OsString>> {
        let var = |name: &str| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| OsString::from(v))
        };

        let command = command(var, true, &[PathBuf::from("my config.yml")])?;
        let mut out = vec![command.name.into_os_string()];
        out.extend(command.args);
        Ok(out)
    }

    #[test]
    fn visual_is_preferred() {
        let out = select(&[("EDITOR", "vi"), ("VISUAL", "code -w")]).unwrap();
        assert_eq!(out, ["code", "-w", "my config.yml"]);
    }

    #[test]
    fn editor_is_the_fallback() {
        let out = select(&[("EDITOR", "vi")]).unwrap();
        assert_eq!(out, ["vi", "my config.yml"]);

        let out = select(&[("VISUAL", "  "), ("EDITOR", "vi")]).unwrap();
        assert_eq!(out, ["vi", "my config.yml"]);
    }

    #[test]
    fn missing_editor_names_both_variables() {
        for vars in [&[][..], &[("VISUAL", ""), ("EDITOR", "")][..]] {
            let error = select(vars).unwrap_err().to_string();
            assert!(error.contains("$VISUAL"), "{error}");
            assert!(error.contains("$EDITOR"), "{error}");
        }
    }

    #[test]
    fn invalid_editor_is_an_error() {
        assert!(select(&[("VISUAL", "'vi"), ("EDITOR", "vi")]).is_err());
        assert!(select(&[("EDITOR", "''")]).is_err());
    }

    #[test]
    fn words_are_split_like_a_shell() {
        let cases: &[(&str, &[&str])] = &[
            ("", &[]),
            (" code \t -w\n", &["code", "-w"]),
            ("'/opt/My Editor/bin' -w", &["/opt/My Editor/bin", "-w"]),
            (r#""a b" c"d e"f"#, &["a b", "cd ef"]),
            (r"a\ b \'c", &["a b", "'c"]),
            (r#""a \" \\ \n" '\'"#, &[r#"a " \ \n"#, r"\"]),
            ("a '' \"\"", &["a", "", ""]),
            ("a\\\nb \"c\\\nd\"", &["ab", "cd"]),
            ("$HOME ~ *", &["$HOME", "~", "*"]),
        ];

        for (input, expected) in cases {
            assert_eq!(split(input, true).unwrap(), *expected, "{input:?}");
        }
    }

    #[test]
    fn backslash_is_literal_without_escapes() {
        let words = split(r#"C:\Windows\notepad.exe "C:\a b\""#, false).unwrap();
        assert_eq!(words, [r"C:\Windows\notepad.exe", r"C:\a b\"]);
    }

    #[test]
    fn unterminated_input_is_an_error() {
        for input in ["'a", "\"a", "a\\", r#""a\""#] {
            assert!(split(input, true).is_err(), "{input:?}");
        }
    }

    /// Edit `files` from `/h` in the repository `/cfg`, where `before` had
    /// changes before editing and `after` had them after.
    fn edit(files: &[&str], before: &[&str], after: &[&str]) -> (FakeGit, Recorder) {
        let git = FakeGit::default();
        let scope = Recorder::new();
        let files = files.iter().map(PathBuf::from).collect::<Vec<_>>();
        let paths = |paths: &[&str]| paths.iter().map(|p| p.to_string()).collect::<Vec<_>>();

        *git.changes.lock().unwrap() = paths(before);
        let commit = Commit::new(&git, Path::new("/h"), Path::new("/cfg"), &files).unwrap();
        *git.changes.lock().unwrap() = paths(after);
        commit.run(&scope).unwrap();

        (git, scope)
    }

    fn commits(git: &FakeGit) -> Vec<(Vec<String>, String)> {
        git.commits.lock().unwrap().clone()
    }

    #[test]
    fn changed_files_are_committed_together() {
        let (git, scope) = edit(
            &["/cfg/home/.bashrc", "/cfg/quickcfg.toml"],
            &[],
            &["home/.bashrc", "quickcfg.toml"],
        );

        assert_eq!(
            commits(&git),
            [(
                vec!["home/.bashrc".into(), "quickcfg.toml".into()],
                "Edit home/.bashrc, quickcfg.toml".into()
            )]
        );

        let described = scope.end();
        assert!(
            described
                .notes()
                .iter()
                .any(|n| n.contains("committed: Edit home/.bashrc, quickcfg.toml"))
        );
    }

    #[test]
    fn unchanged_files_are_not_committed() {
        let (git, scope) = edit(&["/cfg/quickcfg.toml"], &[], &[]);
        assert!(commits(&git).is_empty());
        assert!(scope.end().hints().is_empty());
    }

    #[test]
    fn other_changes_are_not_committed() {
        let (git, _) = edit(&["/cfg/quickcfg.toml"], &["notes.md"], &["notes.md"]);
        assert!(commits(&git).is_empty());
    }

    #[test]
    fn files_with_earlier_changes_are_not_committed() {
        let (git, scope) = edit(
            &["/cfg/home/.bashrc", "/cfg/quickcfg.toml"],
            &["quickcfg.toml"],
            &["home/.bashrc", "quickcfg.toml"],
        );

        assert_eq!(
            commits(&git),
            [(vec!["home/.bashrc".into()], "Edit home/.bashrc".into())]
        );

        let described = scope.end();
        let warnings = described.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0]
                .message()
                .contains("quickcfg.toml had uncommitted changes")
        );
    }

    #[test]
    fn relative_files_are_committed() {
        let (git, _) = edit(&["../cfg/./quickcfg.toml"], &[], &["quickcfg.toml"]);
        assert_eq!(commits(&git).len(), 1);
    }

    #[test]
    fn repository_paths() {
        let root = Path::new("/cfg");
        assert_eq!(
            repo_path(root, Path::new("/cfg/a/b")).as_deref(),
            Some("a/b")
        );
        assert_eq!(repo_path(root, Path::new("/cfg")), None);
        assert_eq!(repo_path(root, Path::new("/other/a")), None);
    }
}
