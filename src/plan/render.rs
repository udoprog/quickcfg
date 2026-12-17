//! Rendering of a [Report] for people (a list of lines whose parts say what
//! they mean) and for graphviz (dot).

use super::{Action, Change, Conflict, Content, Report, UnitReport};
use fanfare::{List, Meaning, Scope, Text};
use similar::{ChangeTag, TextDiff};
use std::io::{self, Write};
use std::path::Path;

/// Number of diff lines shown per file unless full diffs are requested.
const DIFF_LINES: usize = 40;

/// Options for [Report::text].
#[derive(Debug, Default, Clone, Copy)]
pub struct TextOptions {
    /// Show content diffs in full rather than truncated.
    pub full_diff: bool,
}

/// What an action means, and its marker.
fn action_mark(action: Action) -> (Meaning, char) {
    match action {
        Action::Create => (Meaning::Added, '+'),
        Action::Update => (Meaning::Emphasis, '~'),
        Action::Touch => (Meaning::Muted, '.'),
        Action::Permissions => (Meaning::Emphasis, '%'),
        Action::Link => (Meaning::Added, '>'),
        Action::Relink => (Meaning::Emphasis, '>'),
        Action::Remove => (Meaning::Removed, '-'),
        Action::Unchanged => (Meaning::Muted, '='),
    }
}

impl UnitReport {
    fn is_system(&self) -> bool {
        self.kind == "System"
    }
}

impl Report {
    /// Print the report, with a warning for what would stop a run.
    pub fn print(&self, scope: &Scope, opts: &TextOptions) {
        scope.print(self.text(opts));

        if !self.unscheduled.is_empty() {
            scope.warning(format_args!(
                "{} unit(s) can never be scheduled",
                self.unscheduled.len()
            ));
        }

        if !self.conflicts.is_empty() {
            scope
                .warning(format_args!(
                    "{} path(s) marked `!` would be overwritten or removed",
                    self.conflicts.len()
                ))
                .hint("a run stops before changing anything unless `--force` is given");
        }
    }

    /// The report as lines for people.
    pub fn text(&self, opts: &TextOptions) -> List {
        let mut list = List::default();

        for (index, system) in self.systems.iter().enumerate() {
            let mut line = Text::new()
                .emphasis(format!("system #{index}"))
                .plain(" ")
                .plain(&system.description);

            if let Some(id) = &system.id {
                line = line.plain(" ").muted(format!("[id: {id}]"));
            }

            if !system.requires.is_empty() {
                line = line
                    .plain(" ")
                    .muted(format!("(requires: {})", system.requires.join(", ")));
            }

            list.push(line);

            let mut empty = true;

            for unit in self.units().filter(|u| u.system == Some(index)) {
                match &unit.change {
                    Some(change) => self.change(&mut list, unit, change, opts),
                    None if !unit.is_system() => {
                        list.push(
                            Text::new()
                                .plain("  ")
                                .emphasis(format!("* {:<11}", "run"))
                                .plain(" ")
                                .plain(&unit.description),
                        );
                    }
                    None => continue,
                }

                empty = false;
            }

            if !system.unchanged.is_empty() {
                let (meaning, marker) = action_mark(Action::Unchanged);
                list.push(Text::new().plain("  ").mark(
                    meaning,
                    format!(
                        "{marker} {:<11} {} path(s)",
                        Action::Unchanged,
                        system.unchanged.len()
                    ),
                ));
            } else if empty {
                list.push(Text::new().plain("  ").muted("nothing to do"));
            }
        }

        let mut removals = self
            .units()
            .filter(|u| u.system.is_none())
            .filter_map(|u| Some((u, u.change.as_ref()?)))
            .peekable();

        if removals.peek().is_some() {
            list.push(
                Text::new()
                    .emphasis("removed")
                    .plain(" ")
                    .muted("(written by qc, but no longer by any system)"),
            );

            for (unit, change) in removals {
                self.change(&mut list, unit, change, opts);
            }
        }

        list.push("");
        self.graph(&mut list);
        list.push("");
        self.summary(&mut list);
        list
    }

    fn change(&self, list: &mut List, unit: &UnitReport, change: &Change, opts: &TextOptions) {
        let (meaning, marker) = action_mark(change.action);

        let mut line = Text::new()
            .plain("  ")
            .mark(meaning, format!("{marker} {:<11}", change.action))
            .plain(" ")
            .path(change.path.display().to_string());

        line = meta_change(line, change);

        if let Some(c) = self.conflicts.iter().find(|c| c.unit == unit.id) {
            line = line
                .plain(" ")
                .removed(format!("! {} ({})", c.reason, c.reason.describe()));
        }

        list.push(line);
        content(list, change, opts);
    }

    /// The stages as a tree, each unit with what it waits for.
    fn graph(&self, list: &mut List) {
        list.push(Text::new().emphasis("stages"));

        let total = self.stages.len();

        for (index, stage) in (1usize..).zip(&self.stages) {
            let last_stage = index == total && self.unscheduled.is_empty();
            let (branch, indent) = tree(last_stage);

            let kind = if stage.thread_local {
                "thread-local"
            } else {
                "parallel"
            };

            let count = stage.units.iter().filter(|u| !u.is_system()).count();

            let line = Text::new()
                .muted(branch)
                .emphasis(index.to_string())
                .plain(" ");

            list.push(if count == 0 {
                line.muted("system boundary")
            } else {
                line.plain(kind)
                    .plain(" ")
                    .muted(format!("({count} unit(s))"))
            });

            self.stage_units(list, indent, &stage.units);
        }

        if !self.unscheduled.is_empty() {
            let (branch, indent) = tree(true);
            list.push(Text::new().muted(branch).removed("never scheduled"));
            self.stage_units(list, indent, &self.unscheduled);
        }
    }

    fn stage_units(&self, list: &mut List, indent: &str, units: &[UnitReport]) {
        let total = units.len();

        for (n, unit) in (1usize..).zip(units) {
            let (branch, _) = tree(n == total);
            let mut line = Text::new()
                .muted(format!("{indent}{branch}#{}", unit.id))
                .plain(" ");

            if unit.is_system() {
                let system = unit
                    .system
                    .and_then(|s| self.systems.get(s))
                    .map(|s| s.description.as_str())
                    .unwrap_or("?");
                line = line.muted(format!("system boundary: {system}"));
            } else {
                match &unit.change {
                    Some(change) => {
                        let (meaning, _) = action_mark(change.action);
                        line = line
                            .mark(meaning, change.action.as_str())
                            .plain(" ")
                            .path(change.path.display().to_string());
                    }
                    None => line = line.plain(&unit.description),
                }
            }

            if !unit.depends_on.is_empty() {
                let deps = unit
                    .depends_on
                    .iter()
                    .map(|id| format!("#{id}"))
                    .collect::<Vec<_>>();
                line = line.plain(" ").muted(format!("<- {}", deps.join(", ")));
            }

            if !unit.missing.is_empty() {
                line = line
                    .plain(" ")
                    .removed(format!("(never provided: {})", unit.missing.join(", ")));
            }

            list.push(line);
        }
    }

    fn summary(&self, list: &mut List) {
        let units = self.units().filter(|u| !u.is_system()).count();

        let mut line = Text::new().emphasis("summary:").plain(format!(
            " {units} unit(s) in {} stage(s)",
            self.stages.len()
        ));

        let mut first = true;

        for (action, count) in &self.summary {
            let (meaning, _) = action_mark(*action);
            let sep = if first { "; " } else { ", " };
            first = false;
            line = line.plain(sep).mark(meaning, format!("{count} {action}"));
        }

        list.push(line);
    }

    /// Write the unit graph in graphviz dot format, one cluster per system.
    pub fn write_dot(&self, out: &mut dyn Write) -> io::Result<()> {
        writeln!(out, "digraph quickcfg {{")?;
        writeln!(out, "  rankdir=LR;")?;
        writeln!(
            out,
            "  node [shape=box, style=\"rounded,filled\", fillcolor=white, fontname=monospace];"
        )?;

        for (index, system) in self.systems.iter().enumerate() {
            writeln!(out, "  subgraph cluster_{index} {{")?;
            writeln!(out, "    label=\"{}\";", escape(&system.description))?;

            for unit in self.units().filter(|u| u.system == Some(index)) {
                write_dot_node(out, "    ", unit)?;
            }

            writeln!(out, "  }}")?;
        }

        for unit in self.units().filter(|u| u.system.is_none()) {
            write_dot_node(out, "  ", unit)?;
        }

        for unit in self.units() {
            for dep in &unit.depends_on {
                writeln!(out, "  u{dep} -> u{};", unit.id)?;
            }
        }

        writeln!(out, "}}")?;
        Ok(())
    }
}

fn write_dot_node(out: &mut dyn Write, indent: &str, unit: &UnitReport) -> io::Result<()> {
    if unit.is_system() {
        return writeln!(
            out,
            "{indent}u{} [label=\"#{}\", shape=diamond, style=filled, fillcolor=lightgrey];",
            unit.id, unit.id
        );
    }

    let (label, color) = match &unit.change {
        Some(change) => {
            let color = match change.action {
                Action::Create => "palegreen",
                Action::Update => "khaki",
                Action::Permissions => "plum",
                Action::Link | Action::Relink => "lightblue",
                Action::Remove => "lightpink",
                Action::Touch | Action::Unchanged => "white",
            };

            (
                format!("#{} {}\n{}", unit.id, change.action, change.path.display()),
                color,
            )
        }
        None => (format!("#{} {}", unit.id, unit.description), "lightsalmon"),
    };

    let shape = if unit.thread_local {
        ", shape=octagon"
    } else {
        ""
    };

    writeln!(
        out,
        "{indent}u{} [label=\"{}\", fillcolor={color}{shape}];",
        unit.id,
        escape(&label)
    )
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());

    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }

    out
}

/// The paths in conflict, each with a diff from what is there to what would be
/// written.
pub(super) fn conflicts(conflicts: &[Conflict], opts: &TextOptions) -> List {
    let mut list = List::default();

    list.push(
        Text::new()
            .emphasis("conflicts")
            .plain(" ")
            .muted("(- what is there, + what qc writes)"),
    );

    for c in conflicts {
        let line = Text::new()
            .plain("  ")
            .removed(format!("! {:<11}", c.reason))
            .plain(" ")
            .path(c.change.path.display().to_string());

        list.push(
            meta_change(line, &c.change)
                .plain(" ")
                .muted(c.reason.describe()),
        );

        content(&mut list, &c.change, opts);
    }

    list
}

/// Add a diff from `old` to `new`, as the contents of the file at `path`.
pub(crate) fn file_diff(list: &mut List, path: &Path, old: &[u8], new: &[u8], opts: &TextOptions) {
    let change = Change {
        path: path.to_owned(),
        action: Action::Update,
        old: None,
        new: None,
        content: super::content(Some(old), Some(new)),
    };

    content(list, &change, opts);
}

/// Characters for a tree branch, and the indentation of its children.
fn tree(last: bool) -> (&'static str, &'static str) {
    if last {
        ("└─ ", "   ")
    } else {
        ("├─ ", "│  ")
    }
}

/// Add how the size, mode or link target of a path changes to `line`.
fn meta_change(line: Text, change: &Change) -> Text {
    let old = change.old.as_ref();
    let new = change.new.as_ref();

    // Removed: what is there.
    if new.is_none() {
        if let Some(link) = old.and_then(|m| m.link.as_ref()) {
            return line.plain(" ").muted(format!("(-> {})", link.display()));
        }

        if let Some(size) = old.and_then(|m| m.size) {
            return line.plain(" ").muted(format!("({size} bytes)"));
        }

        return line;
    }

    if let Some(link) = new.and_then(|m| m.link.as_ref()) {
        return match old.and_then(|m| m.link.as_ref()) {
            Some(old) => {
                line.plain(" ")
                    .muted(format!("({} -> {})", old.display(), link.display()))
            }
            None => line
                .plain(" ")
                .muted("->")
                .plain(" ")
                .path(link.display().to_string()),
        };
    }

    let mut parts = Vec::new();

    match (old.and_then(|m| m.size), new.and_then(|m| m.size)) {
        (Some(a), Some(b)) if a != b => parts.push(format!("{a} -> {b} bytes")),
        (None, Some(b)) => parts.push(format!("{b} bytes")),
        _ => {}
    }

    match (old.and_then(|m| m.mode), new.and_then(|m| m.mode)) {
        (Some(a), Some(b)) if a != b => parts.push(format!("mode {a:o} -> {b:o}")),
        (None, Some(b)) => parts.push(format!("mode {b:o}")),
        _ => {}
    }

    if parts.is_empty() {
        return line;
    }

    line.plain(" ").muted(format!("({})", parts.join(", ")))
}

/// Add a unified diff of the change's contents, indented under its path.
fn content(list: &mut List, change: &Change, opts: &TextOptions) {
    const GUTTER: &str = "      │ ";

    let (old, new) = match &change.content {
        Some(Content::Text { old, new }) => (old.as_deref().unwrap_or(""), new.as_str()),
        Some(Content::Binary) if change.action != Action::Touch => {
            list.push(Text::new().muted(GUTTER).muted("binary contents differ"));
            return;
        }
        _ => return,
    };

    let diff = TextDiff::from_lines(old, new);
    let mut lines = Vec::new();

    for hunk in diff.unified_diff().context_radius(3).iter_hunks() {
        lines.push((Some(Meaning::Muted), hunk.header().to_string()));

        for c in hunk.iter_changes() {
            let (meaning, sign) = match c.tag() {
                ChangeTag::Delete => (Some(Meaning::Removed), '-'),
                ChangeTag::Insert => (Some(Meaning::Added), '+'),
                ChangeTag::Equal => (None, ' '),
            };

            let value = c.value();
            let mut line = format!("{sign}{}", value.strip_suffix('\n').unwrap_or(value));

            if c.missing_newline() {
                line.push_str(" (no newline at end of file)");
            }

            lines.push((meaning, line));
        }
    }

    let limit = if opts.full_diff {
        usize::MAX
    } else {
        DIFF_LINES
    };

    for (meaning, line) in lines.iter().take(limit) {
        let text = Text::new().muted(GUTTER);

        list.push(match meaning {
            Some(meaning) => text.mark(*meaning, line),
            None => text.plain(line),
        });
    }

    let rest = lines.len().saturating_sub(limit);

    if rest > 0 {
        list.push(Text::new().muted(format!(
            "{GUTTER}... {rest} more line(s), use --full-diff to show them"
        )));
    }
}
