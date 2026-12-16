//! Rendering of a [Report] for people (styled text) and for graphviz (dot).
//!
//! Text is always written with ANSI styles; the caller strips them where the
//! output does not support colour (see [anstream::AutoStream]).

use super::{Action, Change, Conflict, Content, Report, UnitReport};
use anstyle::{AnsiColor, Color, Style};
use similar::{ChangeTag, TextDiff};
use std::io::{self, Write};
use std::path::Path;

/// Number of diff lines shown per file unless full diffs are requested.
const DIFF_LINES: usize = 40;

const BOLD: Style = Style::new().bold();
const DIM: Style = Style::new().dimmed();
const RED: Style = fg(AnsiColor::Red);
const GREEN: Style = fg(AnsiColor::Green);
const YELLOW: Style = fg(AnsiColor::Yellow);
const CYAN: Style = fg(AnsiColor::Cyan);
const MAGENTA: Style = fg(AnsiColor::Magenta);
const BLUE: Style = fg(AnsiColor::Blue);

const fn fg(color: AnsiColor) -> Style {
    Style::new().fg_color(Some(Color::Ansi(color)))
}

/// Options for [Report::write_text].
#[derive(Debug, Default, Clone, Copy)]
pub struct TextOptions {
    /// Show content diffs in full rather than truncated.
    pub full_diff: bool,
}

/// The style and marker of an action.
pub fn action_style(action: Action) -> (Style, char) {
    match action {
        Action::Create => (GREEN, '+'),
        Action::Update => (YELLOW, '~'),
        Action::Touch => (DIM, '.'),
        Action::Permissions => (MAGENTA, '%'),
        Action::Link => (CYAN, '>'),
        Action::Relink => (BLUE, '>'),
        Action::Remove => (RED, '-'),
        Action::Unchanged => (DIM, '='),
    }
}

impl UnitReport {
    fn is_system(&self) -> bool {
        self.kind == "System"
    }
}

impl Report {
    /// Write the report as styled text.
    pub fn write_text(&self, out: &mut dyn Write, opts: &TextOptions) -> io::Result<()> {
        for (index, system) in self.systems.iter().enumerate() {
            write!(out, "{BOLD}system #{index}{BOLD:#} {}", system.description)?;

            if let Some(id) = &system.id {
                write!(out, " {DIM}[id: {id}]{DIM:#}")?;
            }

            if !system.requires.is_empty() {
                write!(
                    out,
                    " {DIM}(requires: {}){DIM:#}",
                    system.requires.join(", ")
                )?;
            }

            writeln!(out)?;

            let mut empty = true;

            for unit in self.units().filter(|u| u.system == Some(index)) {
                match &unit.change {
                    Some(change) => self.write_change(out, unit, change, opts)?,
                    None if !unit.is_system() => {
                        writeln!(out, "  {BOLD}* {:<11}{BOLD:#} {}", "run", unit.description)?;
                    }
                    None => continue,
                }

                empty = false;
            }

            if !system.unchanged.is_empty() {
                let (style, marker) = action_style(Action::Unchanged);
                writeln!(
                    out,
                    "  {style}{marker} {:<11} {} path(s){style:#}",
                    Action::Unchanged,
                    system.unchanged.len()
                )?;
            } else if empty {
                writeln!(out, "  {DIM}nothing to do{DIM:#}")?;
            }
        }

        let mut removals = self
            .units()
            .filter(|u| u.system.is_none())
            .filter_map(|u| Some((u, u.change.as_ref()?)))
            .peekable();

        if removals.peek().is_some() {
            writeln!(
                out,
                "{BOLD}removed{BOLD:#} {DIM}(written by qc, but no longer by any system){DIM:#}"
            )?;

            for (unit, change) in removals {
                self.write_change(out, unit, change, opts)?;
            }
        }

        writeln!(out)?;
        self.write_graph(out)?;
        writeln!(out)?;
        self.write_summary(out)?;
        Ok(())
    }

    fn write_change(
        &self,
        out: &mut dyn Write,
        unit: &UnitReport,
        change: &Change,
        opts: &TextOptions,
    ) -> io::Result<()> {
        let (style, marker) = action_style(change.action);
        write!(
            out,
            "  {style}{marker} {:<11}{style:#} {}",
            change.action,
            change.path.display()
        )?;
        write_meta_change(out, change)?;

        if let Some(c) = self.conflicts.iter().find(|c| c.unit == unit.id) {
            write!(out, " {RED}! {} ({}){RED:#}", c.reason, c.reason.describe())?;
        }

        writeln!(out)?;
        write_content(out, change, opts)
    }

    /// Write the stages as a tree, each unit with what it waits for.
    fn write_graph(&self, out: &mut dyn Write) -> io::Result<()> {
        writeln!(out, "{BOLD}stages{BOLD:#}")?;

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

            write!(out, "{DIM}{branch}{DIM:#}{BOLD}{index}{BOLD:#} ")?;

            if count == 0 {
                writeln!(out, "{DIM}system boundary{DIM:#}")?;
            } else {
                writeln!(out, "{kind} {DIM}({count} unit(s)){DIM:#}")?;
            }

            self.write_stage_units(out, indent, &stage.units)?;
        }

        if !self.unscheduled.is_empty() {
            let (branch, indent) = tree(true);
            writeln!(out, "{DIM}{branch}{DIM:#}{RED}never scheduled{RED:#}")?;
            self.write_stage_units(out, indent, &self.unscheduled)?;
        }

        Ok(())
    }

    fn write_stage_units(
        &self,
        out: &mut dyn Write,
        indent: &str,
        units: &[UnitReport],
    ) -> io::Result<()> {
        let total = units.len();

        for (n, unit) in (1usize..).zip(units) {
            let (branch, _) = tree(n == total);
            write!(out, "{DIM}{indent}{branch}#{}{DIM:#} ", unit.id)?;

            if unit.is_system() {
                let system = unit
                    .system
                    .and_then(|s| self.systems.get(s))
                    .map(|s| s.description.as_str())
                    .unwrap_or("?");
                write!(out, "{DIM}system boundary: {system}{DIM:#}")?;
            } else {
                match &unit.change {
                    Some(change) => {
                        let (style, _) = action_style(change.action);
                        write!(
                            out,
                            "{style}{}{style:#} {}",
                            change.action,
                            change.path.display()
                        )?;
                    }
                    None => write!(out, "{}", unit.description)?,
                }
            }

            if !unit.depends_on.is_empty() {
                let deps = unit
                    .depends_on
                    .iter()
                    .map(|id| format!("#{id}"))
                    .collect::<Vec<_>>();
                write!(out, " {DIM}<- {}{DIM:#}", deps.join(", "))?;
            }

            if !unit.missing.is_empty() {
                write!(
                    out,
                    " {RED}(never provided: {}){RED:#}",
                    unit.missing.join(", ")
                )?;
            }

            writeln!(out)?;
        }

        Ok(())
    }

    fn write_summary(&self, out: &mut dyn Write) -> io::Result<()> {
        let units = self.units().filter(|u| !u.is_system()).count();

        write!(
            out,
            "{BOLD}summary:{BOLD:#} {units} unit(s) in {} stage(s)",
            self.stages.len()
        )?;

        let mut first = true;

        for (action, count) in &self.summary {
            let (style, _) = action_style(*action);
            let sep = if first { "; " } else { ", " };
            first = false;
            write!(out, "{sep}{style}{count} {action}{style:#}")?;
        }

        writeln!(out)?;

        if !self.unscheduled.is_empty() {
            writeln!(
                out,
                "{YELLOW}warning:{YELLOW:#} {} unit(s) can never be scheduled",
                self.unscheduled.len()
            )?;
        }

        if !self.conflicts.is_empty() {
            writeln!(
                out,
                "{RED}conflict:{RED:#} {} path(s) marked `!` would be overwritten or removed, \
                 so a run stops before changing anything unless `--force` is given",
                self.conflicts.len()
            )?;
        }

        Ok(())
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

/// Write the paths in conflict, each with a diff from what is there to what
/// would be written.
pub(super) fn write_conflicts(
    out: &mut dyn Write,
    conflicts: &[Conflict],
    force: bool,
    opts: &TextOptions,
) -> io::Result<()> {
    writeln!(
        out,
        "{BOLD}conflicts{BOLD:#} {DIM}(- what is there, + what qc writes){DIM:#}"
    )?;

    for c in conflicts {
        write!(
            out,
            "  {RED}! {:<11}{RED:#} {}",
            c.reason,
            c.change.path.display()
        )?;
        write_meta_change(out, &c.change)?;
        writeln!(out, " {DIM}{}{DIM:#}", c.reason.describe())?;
        write_content(out, &c.change, opts)?;
    }

    if force {
        writeln!(
            out,
            "{YELLOW}overwriting{YELLOW:#} {} path(s) (--force)",
            conflicts.len()
        )?;
    }

    Ok(())
}

/// Write a diff from `old` to `new`, as the contents of the file at `path`.
pub(crate) fn write_file_diff(
    out: &mut dyn Write,
    path: &Path,
    old: &[u8],
    new: &[u8],
    opts: &TextOptions,
) -> io::Result<()> {
    let change = Change {
        path: path.to_owned(),
        action: Action::Update,
        old: None,
        new: None,
        content: super::content(Some(old), Some(new)),
    };

    write_content(out, &change, opts)
}

/// Characters for a tree branch, and the indentation of its children.
fn tree(last: bool) -> (&'static str, &'static str) {
    if last {
        ("└─ ", "   ")
    } else {
        ("├─ ", "│  ")
    }
}

fn write_meta_change(out: &mut dyn Write, change: &Change) -> io::Result<()> {
    let old = change.old.as_ref();
    let new = change.new.as_ref();

    // Removed: what is there.
    if new.is_none() {
        if let Some(link) = old.and_then(|m| m.link.as_ref()) {
            write!(out, " {DIM}(-> {}){DIM:#}", link.display())?;
        } else if let Some(size) = old.and_then(|m| m.size) {
            write!(out, " {DIM}({size} bytes){DIM:#}")?;
        }

        return Ok(());
    }

    if let Some(link) = new.and_then(|m| m.link.as_ref()) {
        match old.and_then(|m| m.link.as_ref()) {
            Some(old) => write!(
                out,
                " {DIM}({} -> {}){DIM:#}",
                old.display(),
                link.display()
            )?,
            None => write!(out, " {DIM}->{DIM:#} {}", link.display())?,
        }

        return Ok(());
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

    if !parts.is_empty() {
        write!(out, " {DIM}({}){DIM:#}", parts.join(", "))?;
    }

    Ok(())
}

/// Write a coloured unified diff of the change's contents, indented under its
/// path.
fn write_content(out: &mut dyn Write, change: &Change, opts: &TextOptions) -> io::Result<()> {
    const GUTTER: &str = "      │ ";

    let (old, new) = match &change.content {
        Some(Content::Text { old, new }) => (old.as_deref().unwrap_or(""), new.as_str()),
        Some(Content::Binary) if change.action != Action::Touch => {
            writeln!(
                out,
                "{DIM}{GUTTER}{DIM:#}{DIM}binary contents differ{DIM:#}"
            )?;
            return Ok(());
        }
        _ => return Ok(()),
    };

    let diff = TextDiff::from_lines(old, new);
    let mut lines = Vec::new();

    for hunk in diff.unified_diff().context_radius(3).iter_hunks() {
        lines.push((CYAN, hunk.header().to_string()));

        for c in hunk.iter_changes() {
            let (style, sign) = match c.tag() {
                ChangeTag::Delete => (RED, '-'),
                ChangeTag::Insert => (GREEN, '+'),
                ChangeTag::Equal => (DIM, ' '),
            };

            let value = c.value();
            let mut line = format!("{sign}{}", value.strip_suffix('\n').unwrap_or(value));

            if c.missing_newline() {
                line.push_str(" (no newline at end of file)");
            }

            lines.push((style, line));
        }
    }

    let limit = if opts.full_diff {
        usize::MAX
    } else {
        DIFF_LINES
    };

    for (style, line) in lines.iter().take(limit) {
        writeln!(out, "{DIM}{GUTTER}{DIM:#}{style}{line}{style:#}")?;
    }

    let rest = lines.len().saturating_sub(limit);

    if rest > 0 {
        writeln!(
            out,
            "{DIM}{GUTTER}... {rest} more line(s), use --full-diff to show them{DIM:#}"
        )?;
    }

    Ok(())
}
