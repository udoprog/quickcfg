//! Finding paths which more than one system writes.
//!
//! Two systems writing the same file can't both get their way: units of
//! different systems may run in the same stage, so what ends up on disk depends
//! on which finishes last, and the state database only records one of them as
//! having written it. The same goes for one system writing a file or symlink
//! where another writes something below it.
//!
//! Directories are shared: any number of systems may create or write into the
//! same directory.

use super::render::Output;
use crate::system::Translated;
use crate::unit::{SystemUnit, Unit};
use fanfare::Text;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// How a system claims a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// A file or symlink, which only one system may write, and which nothing
    /// can be written below.
    Leaf,
    /// A directory tree which one system owns, like a git checkout, but which
    /// others may write into.
    Tree,
    /// A directory which any system may create or write into.
    Dir,
}

/// A path which a system writes, or would write if it was out of date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Claim {
    pub(super) path: PathBuf,
    pub(super) system: usize,
    pub(super) kind: Kind,
    /// What it is written from, if anything.
    pub(super) from: Option<PathBuf>,
}

impl Claim {
    /// The claim a unit makes, if it puts anything at a path.
    pub(super) fn of_unit(unit: &SystemUnit, system: usize) -> Option<Self> {
        let (path, kind) = match unit.unit() {
            Unit::CreateDir(dir) => (dir.0.as_path(), Kind::Dir),
            Unit::GitClone(u) => (u.path.as_path(), Kind::Tree),
            Unit::GitUpdate(u) => (u.path.as_path(), Kind::Tree),
            u => (u.path()?, Kind::Leaf),
        };

        Some(Claim {
            path: path.to_owned(),
            system,
            kind,
            from: unit
                .unit()
                .writes()
                .and_then(|(_, _, from)| from)
                .map(Path::to_owned),
        })
    }
}

/// A path more than one system writes, and every claim on or below it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Overlap {
    pub(super) path: PathBuf,
    pub(super) claims: Vec<Claim>,
}

/// Find every path which is claimed by more than one system.
pub(super) fn find(claims: &[Claim]) -> Vec<Overlap> {
    let mut groups = BTreeMap::<&Path, Vec<&Claim>>::new();
    let mut leaves = HashSet::<&Path>::new();

    for claim in claims {
        if claim.kind != Kind::Dir {
            groups.entry(&claim.path).or_default().push(claim);
        }

        if claim.kind == Kind::Leaf {
            leaves.insert(&claim.path);
        }
    }

    // Anything at or below a leaf someone else writes. A leaf or tree at the
    // same path is already in its group.
    for claim in claims {
        let mut ancestors = claim.path.ancestors();

        if claim.kind != Kind::Dir {
            ancestors.next();
        }

        for ancestor in ancestors {
            if leaves.contains(ancestor) {
                groups.entry(ancestor).or_default().push(claim);
            }
        }
    }

    let mut overlaps = Vec::new();

    for (path, group) in groups {
        let mut merged = Vec::<Claim>::new();

        // A system may put several units at one path, like a download which is
        // then made executable.
        for claim in group {
            match merged
                .iter_mut()
                .find(|c| c.system == claim.system && c.path == claim.path)
            {
                Some(c) => {
                    if c.from.is_none() {
                        c.from.clone_from(&claim.from);
                    }
                }
                None => merged.push(claim.clone()),
            }
        }

        let Some(first) = merged.first() else {
            continue;
        };

        if merged.iter().all(|c| c.system == first.system) {
            continue;
        }

        merged.sort_by(|a, b| (a.system, &a.path).cmp(&(b.system, &b.path)));

        overlaps.push(Overlap {
            path: path.to_owned(),
            claims: merged,
        });
    }

    overlaps
}

/// Describe overlaps, naming the systems by their index in `systems`.
pub(super) fn render(overlaps: &[Overlap], systems: &[Translated], root: &Path) -> Output {
    let mut list = Output::default();

    list.push(
        Text::new()
            .emphasis("shared paths")
            .plain(" ")
            .muted("(each path must be written by one system only)"),
    );

    for overlap in overlaps {
        list.push(
            Text::new()
                .plain("  ")
                .removed("!")
                .plain(" ")
                .path(overlap.path.display().to_string()),
        );

        for claim in &overlap.claims {
            let mut line = Text::new()
                .plain("      ")
                .emphasis(format!("system #{}", claim.system));

            if let Some(Translated { system, .. }) = systems.get(claim.system) {
                if let Some(id) = system.id() {
                    line = line.plain(format!(" `{id}`"));
                }

                line = line.plain(format!(" ({})", system.kind()));
            }

            let at = claim.path.display().to_string();

            line = match (claim.kind, claim.path == overlap.path) {
                (Kind::Dir, true) => line.muted(" wants a directory there"),
                (Kind::Dir, false) => line.muted(" wants a directory at ").path(at),
                (_, true) => line,
                (_, false) => line.muted(" writes ").path(at),
            };

            if let Some(from) = &claim.from {
                let from = from.strip_prefix(root).unwrap_or(from);
                line = line.muted(" from ").path(from.display().to_string());
            }

            list.push(line);
        }
    }

    list
}

#[cfg(test)]
mod tests {
    use super::{Claim, Kind, Overlap, find};
    use std::path::PathBuf;

    fn claim(path: &str, system: usize, kind: Kind) -> Claim {
        Claim {
            path: PathBuf::from(path),
            system,
            kind,
            from: None,
        }
    }

    #[test]
    fn same_file_in_two_systems() {
        let a = claim("/h/a", 0, Kind::Leaf);
        let b = claim("/h/a", 3, Kind::Leaf);
        let other = claim("/h/b", 3, Kind::Leaf);

        assert_eq!(
            find(&[b.clone(), other, a.clone()]),
            [Overlap {
                path: PathBuf::from("/h/a"),
                claims: vec![a, b],
            }]
        );
    }

    #[test]
    fn one_system_may_put_several_units_at_a_path() {
        let download = claim("/h/a", 1, Kind::Leaf);
        let mode = claim("/h/a", 1, Kind::Leaf);
        assert!(find(&[download, mode]).is_empty());
    }

    #[test]
    fn directories_are_shared() {
        let claims = [
            claim("/h/d", 0, Kind::Dir),
            claim("/h/d", 1, Kind::Dir),
            claim("/h/d/a", 0, Kind::Leaf),
            claim("/h/d/b", 1, Kind::Leaf),
            claim("/h/repo", 2, Kind::Tree),
            claim("/h/repo/custom.zsh", 0, Kind::Leaf),
        ];

        assert!(find(&claims).is_empty());
    }

    #[test]
    fn written_below_a_file() {
        let link = claim("/h/a", 0, Kind::Leaf);
        let dir = claim("/h/a", 1, Kind::Dir);
        let deep = claim("/h/a/b/c", 1, Kind::Leaf);

        assert_eq!(
            find(&[link.clone(), dir.clone(), deep.clone()]),
            [Overlap {
                path: PathBuf::from("/h/a"),
                claims: vec![link, dir, deep],
            }]
        );
    }

    #[test]
    fn two_trees_at_one_path() {
        let a = claim("/h/repo", 0, Kind::Tree);
        let b = claim("/h/repo", 1, Kind::Tree);
        assert_eq!(find(&[a, b]).len(), 1);
    }
}
