//! Convert a YAML configuration (`quickcfg.yml` and its hierarchy) to TOML.
//!
//! Values are read with the YAML reader quickcfg used before it read TOML, so
//! the converted files mean exactly what the YAML meant. Comments are recovered
//! from the YAML text and written beside the keys they belong to. The TOML
//! that is produced is parsed back and compared with the YAML values before
//! anything is written.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use because::Context as _;
use fanfare::{List, Scope, Text};
use nondestructive::{toml, yaml};
use relative_path::{RelativePath, RelativePathBuf};
use serde_yaml::{Mapping, Value};
#[cfg(unix)]
use terrarium::Permissions;
#[cfg(unix)]
use terrarium::unix::{OpenOptionsExt as _, PermissionsExt as _};
use terrarium::{File, Filesystem, OpenOptions};

use crate::error::{Message, Result};
use crate::{Template, git};

const CONFIG: &str = "quickcfg.yml";
const STATE: &str = ".state.yml";
/// Arrays longer than this on one line are written one item per line.
const LINE_WIDTH: usize = 80;
const INDENT: &str = "    ";

/// File access for a migration, relative to the configuration root.
pub trait Files {
    /// Read a file, `None` if it does not exist.
    fn read(&self, path: &RelativePath) -> io::Result<Option<String>>;

    /// The entries of a directory as `(name, is_dir)`, empty if it does not
    /// exist.
    fn list(&self, dir: &RelativePath) -> io::Result<Vec<(String, bool)>>;

    /// Create an empty file with the permissions of the file at `like`, failing
    /// if it already exists.
    fn create(
        &mut self,
        path: &RelativePath,
        like: &RelativePath,
    ) -> io::Result<Box<dyn io::Write + '_>>;

    fn remove(&mut self, path: &RelativePath) -> io::Result<()>;
}

/// The files of a configuration root in a filesystem.
pub struct Disk<'a> {
    fs: &'a Filesystem,
    root: &'a Path,
}

impl<'a> Disk<'a> {
    pub fn new(fs: &'a Filesystem, root: &'a Path) -> Self {
        Self { fs, root }
    }
}

impl Files for Disk<'_> {
    fn read(&self, path: &RelativePath) -> io::Result<Option<String>> {
        match self.fs.read_to_string(path.to_path(self.root)) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn list(&self, dir: &RelativePath) -> io::Result<Vec<(String, bool)>> {
        let entries = match self.fs.read_dir(dir.to_path(self.root)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };

        let mut out = Vec::new();

        for entry in entries {
            let entry = entry?;

            if let Ok(name) = entry.file_name().into_string() {
                out.push((name, self.fs.is_dir(entry.path())));
            }
        }

        Ok(out)
    }

    fn create(
        &mut self,
        path: &RelativePath,
        like: &RelativePath,
    ) -> io::Result<Box<dyn io::Write + '_>> {
        let file = create_like(self.fs, &path.to_path(self.root), &like.to_path(self.root))?;
        Ok(Box::new(file))
    }

    fn remove(&mut self, path: &RelativePath) -> io::Result<()> {
        self.fs.remove_file(path.to_path(self.root))
    }
}

#[cfg(unix)]
fn create_like(fs: &Filesystem, path: &Path, like: &Path) -> io::Result<File> {
    let (file, permissions) = open_like(fs, path, like)?;

    // The umask can only have taken permissions away. A filesystem which
    // refuses to give them back leaves the file stricter than the original.
    let _ = fs.set_permissions(path, permissions);
    Ok(file)
}

/// Create a file which never has more permissions than the one at `like`, and
/// return the permissions of that.
#[cfg(unix)]
fn open_like(fs: &Filesystem, path: &Path, like: &Path) -> io::Result<(File, Permissions)> {
    let mode = fs.metadata(like)?.permissions().mode() & 0o777;

    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(mode);

    let file = fs.open_with(path, &options)?;
    Ok((file, Permissions::from_mode(mode)))
}

#[cfg(not(unix))]
fn create_like(fs: &Filesystem, path: &Path, _: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    fs.open_with(path, &options)
}

/// A file converted in memory.
#[derive(Debug)]
pub struct Converted {
    pub from: RelativePathBuf,
    pub to: RelativePathBuf,
    pub contents: String,
}

/// A path in the configuration root, as named in errors.
fn error_path(path: &RelativePath) -> PathBuf {
    match path.as_str() {
        "" => PathBuf::from("."),
        path => PathBuf::from(path),
    }
}

/// Read a file, `None` if it does not exist.
fn read(files: &dyn Files, path: &RelativePath) -> Result<Option<String>> {
    files
        .read(path)
        .with_context(|| Message::Reading(error_path(path)))
}

/// Every file of a configuration converted in memory, ready to be written.
#[derive(Debug)]
pub struct Migration {
    pub files: Vec<Converted>,
    pub warnings: Vec<String>,
}

/// Convert `quickcfg.yml` and every hierarchy file it names, without writing
/// anything. Fails, naming every problem found, if any file cannot be
/// converted.
pub fn plan(files: &dyn Files) -> Result<Migration> {
    let config = RelativePath::new(CONFIG);

    let Some(source) = read(files, config)? else {
        return Err(Message::MissingYamlConfiguration.into());
    };

    let value: Value = serde_yaml::from_str(&source)
        .with_context(|| Message::ParsingYaml(PathBuf::from(CONFIG)))?;

    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut sources = vec![(config.to_owned(), source)];

    for path in hierarchy_files(files, &value, &mut errors, &mut warnings)? {
        if let Some(source) = read(files, &path)? {
            sources.push((path, source));
        }
    }

    let mut converted = Vec::new();

    for (from, source) in sources {
        let to = from.with_extension("toml");

        if read(files, &to)?.is_some() {
            errors.push(format!("{to}: already exists"));
            continue;
        }

        let rewrite = from.as_str() == CONFIG;

        match convert(&source, rewrite) {
            Ok((contents, lost)) => {
                if lost {
                    warnings.push(format!("{from}: some comments could not be kept"));
                }

                converted.push(Converted { from, to, contents });
            }
            Err(problems) => {
                errors.extend(problems.into_iter().map(|p| format!("{from}: {p}")));
            }
        }
    }

    if !errors.is_empty() {
        return Err(Message::CannotConvert(errors.join("\n  ")).into());
    }

    Ok(Migration {
        files: converted,
        warnings,
    })
}

/// Write the converted files, then remove the YAML files they replace. If a
/// file cannot be written, it and the ones already written are removed again.
pub fn apply(files: &mut dyn Files, migration: &Migration) -> Result<()> {
    let mut written = Vec::<&RelativePathBuf>::new();

    for c in &migration.files {
        let mut result = match files.create(&c.to, &c.from) {
            Ok(mut file) => {
                // Also removed if only a part of it can be written.
                written.push(&c.to);
                file.write_all(c.contents.as_bytes())
            }
            Err(error) => Err(error),
        }
        .with_context(|| Message::Writing(error_path(&c.to)));

        if result.is_err() {
            for path in written.iter().rev() {
                if let Err(error) = files.remove(path) {
                    result = result.with_context(|| Message::RemovingWritten {
                        path: error_path(path),
                        error,
                    });
                }
            }

            return result;
        }
    }

    for c in &migration.files {
        files
            .remove(&c.from)
            .with_context(|| Message::RemovingReplaced(error_path(&c.from)))?;
    }

    Ok(())
}

/// Run `qc migrate` in `root` of `fs`.
///
/// Planning prints the files which would be written. Otherwise each file
/// written is a note.
pub fn run(scope: &Scope, fs: &Filesystem, root: &Path, dry_run: bool) -> Result<()> {
    if !fs.is_dir(root) {
        return Err(Message::MissingRoot(root.to_owned()).into());
    }

    let mut disk = Disk::new(fs, root);
    let migration = plan(&disk)?;

    for warning in &migration.warnings {
        scope.warning(warning);
    }

    warn_unignored(scope, root, &migration);

    if dry_run {
        let mut list = List::default();

        for c in &migration.files {
            list.push(converted(c));
        }

        scope.print(list);
        return Ok(());
    }

    apply(&mut disk, &migration)?;

    for c in &migration.files {
        scope.note(format_args!("wrote {} from {}", c.to, c.from));
    }

    scope.note(format_args!(
        "converted {} file(s) in {}",
        migration.files.len(),
        root.display()
    ));
    scope.hint("review the changes and commit them");
    Ok(())
}

/// Warn about each file which git ignores under its old name only, since it may
/// hold secrets which are now easily committed.
fn warn_unignored(scope: &Scope, root: &Path, migration: &Migration) {
    let renames = migration.files.iter().map(|c| (&*c.from, &*c.to));

    match git::unignored(root, renames) {
        Ok(unignored) => {
            for u in unignored {
                scope
                    .warning(format_args!(
                        "git ignores {}, but not {} which replaces it",
                        u.from, u.to
                    ))
                    .hint(format_args!(
                        "add `{}` to the .gitignore at the top of the repository before \
                         committing",
                        u.line
                    ));
            }
        }
        Err(error) => {
            scope
                .warning(format_args!("{error:#}"))
                .hint("check that .gitignore covers the .toml files which hold secrets");
        }
    }
}

/// A file which a migration writes, and the file it is converted from.
fn converted(c: &Converted) -> Text {
    Text::new()
        .path(c.to.as_str())
        .plain(" ")
        .muted(format!("from {}", c.from))
}

/// The existing files the configuration's `hierarchy` can name, with each
/// `{var}` and `$VAR` matched against what is on disk.
fn hierarchy_files(
    files: &dyn Files,
    config: &Value,
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Result<BTreeSet<RelativePathBuf>> {
    let mut found = BTreeSet::new();

    let Some(entries) = config.get("hierarchy").and_then(Value::as_sequence) else {
        return Ok(found);
    };

    for entry in entries {
        let Some(entry) = entry.as_str() else {
            continue;
        };

        if yml_stem(entry).is_none() {
            warnings.push(format!(
                "hierarchy entry `{entry}` does not name a .yml file and is left as is"
            ));
            continue;
        }

        let template = match Template::parse(entry) {
            Ok(template) => template,
            Err(e) => {
                errors.push(format!("{CONFIG}: hierarchy entry `{entry}`: {e}"));
                continue;
            }
        };

        let Some(pattern) = template.pattern() else {
            warnings.push(format!(
                "hierarchy entry `{entry}` has a protocol and is left as is"
            ));
            continue;
        };

        for path in glob(files, &components(&pattern))? {
            if path.as_str() != CONFIG && path.as_str() != STATE {
                found.insert(path);
            }
        }
    }

    Ok(found)
}

fn yml_stem(path: &str) -> Option<&str> {
    path.strip_suffix(".yml")
        .or_else(|| path.strip_suffix(".yaml"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece<'a> {
    Text(&'a str),
    Any,
}

/// Split a template pattern into path components.
fn components<'a>(pattern: &[Option<&'a str>]) -> Vec<Vec<Piece<'a>>> {
    let mut out = Vec::new();
    let mut current = Vec::new();

    for part in pattern {
        match part {
            Some(text) => {
                let mut it = text.split('/');

                if let Some(first) = it.next()
                    && !first.is_empty()
                {
                    current.push(Piece::Text(first));
                }

                for next in it {
                    out.push(std::mem::take(&mut current));

                    if !next.is_empty() {
                        current.push(Piece::Text(next));
                    }
                }
            }
            None => current.push(Piece::Any),
        }
    }

    out.push(current);
    out.retain(|c| !c.is_empty());
    out
}

/// Test if a file name matches a component. A substitution matches one or
/// more characters, but never a leading `.`.
fn matches(pieces: &[Piece<'_>], name: &str, start: bool) -> bool {
    match pieces.split_first() {
        None => name.is_empty(),
        Some((Piece::Text(text), rest)) => name
            .strip_prefix(text)
            .is_some_and(|name| matches(rest, name, false)),
        Some((Piece::Any, rest)) => {
            if start && name.starts_with('.') {
                return false;
            }

            name.char_indices()
                .skip(1)
                .map(|(i, _)| i)
                .chain([name.len()])
                .filter(|&i| i > 0)
                .any(|i| name.get(i..).is_some_and(|name| matches(rest, name, false)))
        }
    }
}

fn glob(files: &dyn Files, components: &[Vec<Piece<'_>>]) -> Result<Vec<RelativePathBuf>> {
    let mut current = vec![RelativePathBuf::new()];
    let count = components.len();

    for (index, component) in components.iter().enumerate() {
        let last = index.saturating_add(1) == count;
        let mut next = Vec::new();

        for dir in current {
            if let [Piece::Text(text)] = component.as_slice() {
                next.push(dir.join(text));
                continue;
            }

            let entries = files
                .list(&dir)
                .with_context(|| Message::Reading(error_path(&dir)))?;

            for (name, is_dir) in entries {
                if is_dir != last && matches(component, &name, true) {
                    next.push(dir.join(name));
                }
            }
        }

        current = next;
    }

    let mut out = Vec::new();

    for path in current {
        if read(files, &path)?.is_some() {
            out.push(path);
        }
    }

    Ok(out)
}

/// Convert one YAML document to TOML. With `rewrite`, `.yml` entries in a
/// top-level `hierarchy` become `.toml`.
///
/// Returns the TOML and whether comments were lost, or every problem found.
fn convert(source: &str, rewrite: bool) -> Result<(String, bool), Vec<String>> {
    let mut value: Value = serde_yaml::from_str(source).map_err(|e| vec![e.to_string()])?;

    if value.is_null() {
        value = Value::Mapping(Mapping::new());
    }

    let mut problems = Vec::new();

    let Value::Mapping(root) = &mut value else {
        let what = match value {
            Value::Sequence(..) => "a list",
            _ => "not a mapping",
        };

        return Err(vec![format!(
            "the top level is {what}, but a TOML document must be a table"
        )]);
    };

    check_mapping(root, &mut Vec::new(), &mut problems);

    if !problems.is_empty() {
        return Err(problems);
    }

    if rewrite && let Some(Value::Sequence(entries)) = root.get_mut("hierarchy") {
        for entry in entries {
            if let Value::String(s) = entry
                && let Some(stem) = yml_stem(s)
            {
                *s = format!("{stem}.toml");
            }
        }
    }

    let mut lost = false;
    let doc = harvest_document(source, &mut lost);

    let mut out = Out::default();
    let header = doc
        .as_ref()
        .map(|d| d.header.as_slice())
        .unwrap_or_default();
    out.lines(header, "");
    write_table(
        &mut out,
        &mut Vec::new(),
        root,
        doc.as_ref().map(|d| &d.root),
    );

    if let Some(doc) = &doc {
        out.lines(&doc.footer, "");
    }

    let text = out.finish();

    let same = match toml::from_slice(&text) {
        Ok(parsed) => same_value(&value, parsed.as_ref()),
        Err(e) => return Err(vec![format!("produced invalid TOML: {e}")]),
    };

    if !same {
        return Err(vec![
            "the produced TOML does not hold the same values as the YAML".to_string(),
        ]);
    }

    Ok((text, lost))
}

enum Seg<'a> {
    Key(&'a str),
    Index(usize),
}

fn key_path(path: &[Seg<'_>]) -> String {
    let mut out = String::new();

    for seg in path {
        match seg {
            Seg::Key(key) => {
                if !out.is_empty() {
                    out.push('.');
                }

                out.push_str(&format_key(key));
            }
            Seg::Index(index) => {
                _ = write!(out, "[{index}]");
            }
        }
    }

    out
}

fn problem(path: &[Seg<'_>], message: &str) -> String {
    if path.is_empty() {
        message.to_string()
    } else {
        format!("{}: {message}", key_path(path))
    }
}

fn check_mapping<'a>(mapping: &'a Mapping, path: &mut Vec<Seg<'a>>, problems: &mut Vec<String>) {
    for (key, value) in mapping {
        let Some(key) = key.as_str() else {
            let key = match key {
                Value::Null => "null".to_string(),
                Value::Bool(b) => b.to_string(),
                Value::Number(n) => n.to_string(),
                _ => "a collection".to_string(),
            };

            problems.push(problem(
                path,
                &format!("key `{key}` is not a string, which TOML cannot represent"),
            ));
            continue;
        };

        path.push(Seg::Key(key));
        check_value(value, path, problems);
        path.pop();
    }
}

fn check_value<'a>(value: &'a Value, path: &mut Vec<Seg<'a>>, problems: &mut Vec<String>) {
    match value {
        Value::Null => {
            problems.push(problem(
                path,
                "null value, which TOML cannot represent; remove it or give it a value",
            ));
        }
        Value::Number(n) if !n.is_f64() && n.as_i64().is_none() => {
            problems.push(problem(path, "integer too large for TOML"));
        }
        Value::Bool(..) | Value::Number(..) | Value::String(..) => {}
        Value::Sequence(values) => {
            let mut first = None;

            for (index, value) in values.iter().enumerate() {
                let Some(kind) = kind(value) else {
                    continue;
                };

                match first {
                    None => first = Some(kind),
                    Some(first) if first != kind => {
                        problems.push(problem(
                            path,
                            &format!(
                                "list mixes {first} and {kind} (item {index}), which TOML cannot represent"
                            ),
                        ));
                        break;
                    }
                    Some(..) => {}
                }
            }

            for (index, value) in values.iter().enumerate() {
                path.push(Seg::Index(index));
                check_value(value, path, problems);
                path.pop();
            }
        }
        Value::Mapping(mapping) => {
            check_mapping(mapping, path, problems);
        }
        Value::Tagged(tagged) => {
            problems.push(problem(
                path,
                &format!("tagged value `{}`, which TOML cannot represent", tagged.tag),
            ));
        }
    }
}

fn kind(value: &Value) -> Option<&'static str> {
    Some(match value {
        Value::Null | Value::Tagged(..) => return None,
        Value::Bool(..) => "booleans",
        Value::Number(n) if n.is_f64() => "floats",
        Value::Number(..) => "integers",
        Value::String(..) => "strings",
        Value::Sequence(..) => "lists",
        Value::Mapping(..) => "mappings",
    })
}

fn same_value(yaml: &Value, toml: toml::Value<'_>) -> bool {
    match (yaml, toml.as_any()) {
        (Value::Bool(a), toml::Any::Bool(b)) => *a == b,
        (Value::String(a), toml::Any::String(b)) => a == b,
        (Value::Number(a), toml::Any::Integer(b)) => !a.is_f64() && a.as_i64() == Some(b),
        (Value::Number(a), toml::Any::Float(b)) => a.as_f64().is_some_and(|a| {
            (a.is_nan() && b.is_nan()) || (a == b && a.is_sign_negative() == b.is_sign_negative())
        }),
        (Value::Sequence(a), toml::Any::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| same_value(a, b))
        }
        (Value::Mapping(a), toml::Any::Table(b)) => {
            a.len() == b.len()
                && a.iter().all(|(k, v)| {
                    k.as_str()
                        .and_then(|k| b.get(k))
                        .is_some_and(|b| same_value(v, b))
                })
        }
        _ => false,
    }
}

/// Comments recovered for a value: the lines above it, the comment on its
/// line, and those of its items when it is a block collection.
#[derive(Debug, Default)]
struct Notes {
    /// The mapping key this value is under.
    key: Option<String>,
    /// Comment lines above the value, `""` for a blank line.
    leading: Vec<String>,
    trailing: Option<String>,
    block: bool,
    children: Vec<Notes>,
}

impl Notes {
    /// The notes of a mapping entry, if they are for `key`.
    fn entry(&self, index: usize, key: &str) -> Option<&Notes> {
        self.children
            .get(index)
            .filter(|n| n.key.as_deref() == Some(key))
    }

    fn item(&self, index: usize) -> Option<&Notes> {
        self.children.get(index)
    }

    fn add_trailing(&mut self, comment: String) {
        self.trailing = Some(match self.trailing.take() {
            Some(existing) => format!("{existing} {comment}"),
            None => comment,
        });
    }

    /// Attach a comment found after the value, which belongs to the last line
    /// written for it.
    fn attach(&mut self, comment: String) {
        match self.children.last_mut() {
            Some(last) => last.attach(comment),
            None => self.add_trailing(comment),
        }
    }

    fn has_comments(&self) -> bool {
        self.leading.iter().any(|l| !l.is_empty())
            || self.trailing.is_some()
            || self.children.iter().any(Notes::has_comments)
    }

    /// Every comment of the value and its items, in order.
    fn flatten(&self, out: &mut Vec<String>) {
        out.extend(self.leading.iter().filter(|l| !l.is_empty()).cloned());
        out.extend(self.trailing.iter().cloned());

        for child in &self.children {
            child.flatten(out);
        }
    }
}

struct DocNotes {
    header: Vec<String>,
    root: Notes,
    footer: Vec<String>,
}

/// Whitespace and comments between two pieces of YAML text.
struct Gap {
    /// A comment on the line the gap starts on.
    trailing: Option<String>,
    /// Comment lines that follow, `""` for a blank line.
    lines: Vec<String>,
    end: usize,
}

/// Scan whitespace and comments from `start`. Unless `line_start`, the first
/// comment before a line break is the trailing comment of what came before.
fn scan_gap(text: &str, start: usize, line_start: bool) -> Gap {
    let mut gap = Gap {
        trailing: None,
        lines: Vec::new(),
        end: start,
    };

    let mut first_line = !line_start;
    let mut line_empty = true;

    while let Some(rest) = text.get(gap.end..) {
        let Some(c) = rest.chars().next() else {
            break;
        };

        match c {
            ' ' | '\t' | '\r' => {
                gap.end = gap.end.saturating_add(1);
            }
            '\n' => {
                if !first_line && line_empty {
                    gap.lines.push(String::new());
                }

                first_line = false;
                line_empty = true;
                gap.end = gap.end.saturating_add(1);
            }
            '#' => {
                let len = rest.find('\n').unwrap_or(rest.len());
                let comment = rest.get(..len).unwrap_or_default().trim_end().to_string();

                if first_line {
                    gap.trailing = Some(comment);
                } else {
                    gap.lines.push(comment);
                }

                line_empty = false;
                gap.end = gap.end.saturating_add(len);
            }
            _ => break,
        }
    }

    gap
}

/// Skip a mapping key at `start`, returning the position after its `:`.
fn skip_key(text: &str, start: usize) -> Option<usize> {
    let rest = text.get(start..)?;
    let mut chars = rest.char_indices();

    let end = match chars.next()? {
        (_, '"') => {
            let mut escaped = false;

            loop {
                let (i, c) = chars.next()?;

                match c {
                    '\\' if !escaped => escaped = true,
                    '"' if !escaped => break i.saturating_add(1),
                    _ => escaped = false,
                }
            }
        }
        (_, '\'') => loop {
            let (i, c) = chars.next()?;

            if c == '\'' {
                if rest.get(i.saturating_add(1)..)?.starts_with('\'') {
                    chars.next()?;
                } else {
                    break i.saturating_add(1);
                }
            }
        },
        (_, '?' | '-' | '[' | '{') => return None,
        _ => {
            let mut prev = None;

            loop {
                let Some((i, c)) = chars.next() else {
                    if prev == Some(':') {
                        break rest.len().saturating_sub(1);
                    }

                    return None;
                };

                if prev == Some(':') && matches!(c, ' ' | '\t' | '\n' | '\r') {
                    break i.saturating_sub(1);
                }

                if c == '\n' {
                    return None;
                }

                prev = Some(c);
            }
        }
    };

    let after = rest.get(end..)?;
    let colon = after
        .len()
        .saturating_sub(after.trim_start_matches([' ', '\t']).len());

    if !after.get(colon..)?.starts_with(':') {
        return None;
    }

    Some(
        start
            .saturating_add(end)
            .saturating_add(colon)
            .saturating_add(1),
    )
}

fn harvest_document(source: &str, lost: &mut bool) -> Option<DocNotes> {
    let Ok(doc) = yaml::from_slice(source) else {
        *lost = true;
        return None;
    };

    let text = doc.to_string();
    let root = doc.as_ref();
    let root_text = root.to_string();

    let mut gap = scan_gap(&text, 0, true);

    if text.get(gap.end..).is_some_and(|t| t.starts_with("---")) {
        let mut rest = scan_gap(&text, gap.end.saturating_add(3), false);
        gap.lines.append(&mut rest.lines);
        gap.lines.extend(rest.trailing);
        gap.end = rest.end;
    }

    if root_text.trim().is_empty() {
        let mut header = gap.lines;
        header.extend(scan_gap(&text, gap.end, true).lines);
        return Some(DocNotes {
            header,
            root: Notes::default(),
            footer: Vec::new(),
        });
    }

    if !text
        .get(gap.end..)
        .is_some_and(|t| t.starts_with(&root_text))
    {
        *lost = true;
        return None;
    }

    // Comments above the first key separated from it by a blank line are the
    // file's header; the rest belong to the first key.
    let split = gap
        .lines
        .iter()
        .rposition(String::is_empty)
        .map_or(0, |i| i.saturating_add(1));
    let first = gap.lines.split_off(split);
    let header = gap.lines;

    let mut root_notes = harvest(root, &root_text, first, lost);

    let suffix = scan_gap(&text, gap.end.saturating_add(root_text.len()), false);

    if let Some(trailing) = suffix.trailing {
        root_notes.attach(trailing);
    }

    Some(DocNotes {
        header,
        root: root_notes,
        footer: suffix.lines,
    })
}

/// Recover the comments of `value`, whose text is `text`. `first` are the
/// comment lines found above its first item.
fn harvest(value: yaml::Value<'_>, text: &str, first: Vec<String>, lost: &mut bool) -> Notes {
    let mut notes = Notes::default();

    if text.starts_with(['{', '[']) {
        notes.leading = first;
        return notes;
    }

    let items: Vec<(Option<String>, yaml::Value<'_>)> = if let Some(m) = value.as_mapping() {
        m.iter().map(|(k, v)| (Some(k.to_string()), v)).collect()
    } else if let Some(s) = value.as_sequence() {
        s.iter().map(|v| (None, v)).collect()
    } else {
        notes.leading = first;
        return notes;
    };

    notes.block = true;

    let mut pending = Some(first);
    let mut pos = 0;

    for (key, item) in items {
        let leading = match pending.take() {
            Some(first) => first,
            None => {
                let gap = scan_gap(text, pos, false);

                if let Some(trailing) = gap.trailing
                    && let Some(last) = notes.children.last_mut()
                {
                    last.attach(trailing);
                }

                pos = gap.end;
                gap.lines
            }
        };

        let after = if key.is_some() {
            skip_key(text, pos)
        } else if text.get(pos..).is_some_and(|t| t.starts_with('-')) {
            Some(pos.saturating_add(1))
        } else {
            None
        };

        let Some(after) = after else {
            *lost = true;
            break;
        };

        let gap = scan_gap(text, after, false);
        let item_text = item.to_string();

        if !text
            .get(gap.end..)
            .is_some_and(|t| t.starts_with(&item_text))
        {
            *lost = true;
            break;
        }

        let mut child = harvest(item, &item_text, gap.lines, lost);
        child.key = key;
        child.leading.splice(0..0, leading);

        if let Some(trailing) = gap.trailing {
            child.add_trailing(trailing);
        }

        pos = gap.end.saturating_add(item_text.len());
        notes.children.push(child);
    }

    notes
}

#[derive(Default)]
struct Out {
    text: String,
}

impl Out {
    fn blank(&mut self) {
        if !self.text.is_empty() && !self.text.ends_with("\n\n") {
            self.text.push('\n');
        }
    }

    fn lines(&mut self, lines: &[String], indent: &str) {
        for line in lines {
            if line.is_empty() {
                self.blank();
            } else {
                self.text.push_str(indent);
                self.text.push_str(line);
                self.text.push('\n');
            }
        }
    }

    fn line(&mut self, line: &str, trailing: Option<&str>) {
        self.text.push_str(line);

        if let Some(trailing) = trailing {
            self.text.push(' ');
            self.text.push_str(trailing);
        }

        self.text.push('\n');
    }

    fn finish(mut self) -> String {
        while self.text.ends_with("\n\n") {
            self.text.pop();
        }

        self.text
    }
}

fn is_section(value: &Value) -> bool {
    match value {
        Value::Mapping(m) => !m.is_empty(),
        Value::Sequence(s) => is_tables(s),
        _ => false,
    }
}

fn is_tables(values: &[Value]) -> bool {
    !values.is_empty() && values.iter().all(Value::is_mapping)
}

fn header(path: &[String]) -> String {
    path.join(".")
}

fn leading(notes: Option<&Notes>) -> &[String] {
    notes.map(|n| n.leading.as_slice()).unwrap_or_default()
}

fn trailing(notes: Option<&Notes>) -> Option<&str> {
    notes.and_then(|n| n.trailing.as_deref())
}

/// Write the body of a table: its keys with plain values first, then its
/// tables and arrays of tables, as TOML requires.
fn write_table(out: &mut Out, path: &mut Vec<String>, mapping: &Mapping, notes: Option<&Notes>) {
    let entries = mapping
        .iter()
        .enumerate()
        .filter_map(|(index, (key, value))| {
            let key = key.as_str()?;
            Some((key, value, notes.and_then(|n| n.entry(index, key))))
        })
        .collect::<Vec<_>>();

    for &(key, value, notes) in &entries {
        if is_section(value) {
            continue;
        }

        out.lines(leading(notes), "");
        write_value(out, &format!("{} = ", format_key(key)), value, notes);
    }

    for &(key, value, notes) in &entries {
        path.push(format_key(key));

        match value {
            Value::Mapping(mapping) if !mapping.is_empty() => {
                out.blank();
                out.lines(leading(notes), "");
                out.line(&format!("[{}]", header(path)), trailing(notes));
                write_table(out, path, mapping, notes);
            }
            Value::Sequence(values) if is_tables(values) => {
                for (index, value) in values.iter().enumerate() {
                    let item = notes.and_then(|n| n.item(index));

                    out.blank();

                    let mut comment = trailing(item).map(str::to_string);

                    if index == 0 {
                        out.lines(leading(notes), "");

                        if let Some(t) = trailing(notes) {
                            comment = Some(match comment {
                                Some(c) => format!("{t} {c}"),
                                None => t.to_string(),
                            });
                        }
                    }

                    out.lines(leading(item), "");
                    out.line(&format!("[[{}]]", header(path)), comment.as_deref());

                    if let Value::Mapping(mapping) = value {
                        write_table(out, path, mapping, item);
                    }
                }
            }
            _ => {}
        }

        path.pop();
    }
}

/// Write `prefix` followed by a value and its comment, over several lines for
/// a long array or one written as a block in the YAML.
fn write_value(out: &mut Out, prefix: &str, value: &Value, notes: Option<&Notes>) {
    let Value::Sequence(values) = value else {
        let text = format!("{prefix}{}", inline(value, true));
        out.line(&text, trailing(notes));
        return;
    };

    let single = inline(value, false);

    // Block lists stay one item per line, unless they hold a single short item.
    let block = notes.is_some_and(|n| n.block)
        && (values.len() > 1
            || values
                .iter()
                .any(|v| v.as_str().is_some_and(|s| s.contains('\n'))));

    let multiline = block
        || notes.is_some_and(|n| n.children.iter().any(Notes::has_comments))
        || single.len().saturating_add(prefix.len()) > LINE_WIDTH;

    if !multiline {
        out.line(&format!("{prefix}{single}"), trailing(notes));
        return;
    }

    out.line(&format!("{prefix}["), trailing(notes));

    for (index, value) in values.iter().enumerate() {
        let item = notes.and_then(|n| n.item(index));

        if let Some(item) = item {
            out.lines(&item.leading, INDENT);

            if !item.children.is_empty() {
                let mut comments = Vec::new();

                for child in &item.children {
                    child.flatten(&mut comments);
                }

                out.lines(&comments, INDENT);
            }
        }

        let text = format!("{INDENT}{},", inline(value, value.is_string()));
        out.line(&text, trailing(item));
    }

    out.line("]", None);
}

/// A value on one line, except for multi-line strings when `multiline`.
fn inline(value: &Value, multiline: bool) -> String {
    match value {
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_i64() {
            Some(i) if !n.is_f64() => i.to_string(),
            _ => format_float(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(s) => format_string(s, multiline),
        Value::Sequence(values) => {
            let items = values.iter().map(|v| inline(v, false)).collect::<Vec<_>>();
            format!("[{}]", items.join(", "))
        }
        Value::Mapping(mapping) => {
            let items = mapping
                .iter()
                .filter_map(|(k, v)| {
                    Some(format!(
                        "{} = {}",
                        format_key(k.as_str()?),
                        inline(v, false)
                    ))
                })
                .collect::<Vec<_>>();

            if items.is_empty() {
                "{}".to_string()
            } else {
                format!("{{ {} }}", items.join(", "))
            }
        }
        Value::Null | Value::Tagged(..) => String::new(),
    }
}

fn format_float(f: f64) -> String {
    if f.is_nan() {
        "nan".to_string()
    } else if f.is_infinite() {
        if f.is_sign_negative() { "-inf" } else { "inf" }.to_string()
    } else {
        format!("{f:?}")
    }
}

fn format_key(key: &str) -> String {
    let bare = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');

    if bare {
        key.to_string()
    } else {
        basic_string(key)
    }
}

fn format_string(s: &str, multiline: bool) -> String {
    if multiline && s.contains('\n') {
        return multiline_string(s);
    }

    let literal = s.contains(['\\', '"'])
        && !s.contains('\'')
        && !s.chars().any(|c| c != '\t' && c.is_control());

    if literal {
        format!("'{s}'")
    } else {
        basic_string(s)
    }
}

fn escape(out: &mut String, c: char) {
    match c {
        '\\' => out.push_str("\\\\"),
        '\u{8}' => out.push_str("\\b"),
        '\t' => out.push_str("\\t"),
        '\n' => out.push_str("\\n"),
        '\u{c}' => out.push_str("\\f"),
        '\r' => out.push_str("\\r"),
        c if c.is_control() => {
            _ = write!(out, "\\u{:04X}", u32::from(c));
        }
        c => out.push(c),
    }
}

fn basic_string(s: &str) -> String {
    let mut out = String::from("\"");

    for c in s.chars() {
        if c == '"' {
            out.push_str("\\\"");
        } else {
            escape(&mut out, c);
        }
    }

    out.push('"');
    out
}

fn multiline_string(s: &str) -> String {
    let mut out = String::from("\"\"\"\n");
    let mut it = s.chars().peekable();

    while let Some(c) = it.next() {
        match c {
            // Escaped where it could close the string or form `"""`.
            '"' if matches!(it.peek(), None | Some('"')) => out.push_str("\\\""),
            '"' | '\n' | '\t' => out.push(c),
            c => escape(&mut out, c),
        }
    }

    out.push_str("\"\"\"");
    out
}

#[cfg(test)]
mod tests;
