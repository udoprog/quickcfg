//! Checking the `id` and `requires` of systems before any of them is planned.

use crate::error::{Error, Message};
use crate::system::{System, Translated};
use std::collections::{HashMap, HashSet};

/// Fail if two systems have the same id, or if systems require each other in a
/// circle.
///
/// A `from-db` system in `groups` is over once the systems it read are, so it
/// counts as requiring them.
pub(super) fn check(systems: &[Translated], groups: &[Translated]) -> Result<(), Error> {
    let mut named = HashMap::<&str, &System>::new();
    let mut requires = HashMap::<&str, Vec<&str>>::new();
    let mut ids = Vec::new();

    for translated in systems.iter().chain(groups) {
        let system = &translated.system;
        let required = translated.requires.iter().map(String::as_str);

        // Those without an id cannot be named, so what they require is what
        // the group does.
        for group in &translated.within {
            let requires = requires.entry(group).or_default();

            match system.id() {
                Some(id) => requires.push(id),
                None => requires.extend(required.clone()),
            }
        }

        let Some(id) = system.id() else {
            continue;
        };

        if let Some(other) = named.insert(id, system) {
            return Err(Message::DuplicateId {
                id: id.to_owned(),
                systems: format!("{other}\n  {system}"),
            }
            .into());
        }

        requires.entry(id).or_default().extend(required);
        ids.push(id);
    }

    match circle(&ids, &requires) {
        Some(circle) => Err(Message::RequiresCircle(circle.join(" -> ")).into()),
        None => Ok(()),
    }
}

/// Find ids which require each other, as a path which ends where it starts.
fn circle<'a>(ids: &[&'a str], requires: &HashMap<&'a str, Vec<&'a str>>) -> Option<Vec<&'a str>> {
    // Those which are known not to lead to a circle.
    let mut done = HashSet::new();

    for &id in ids {
        // Each id on the way from the first, with what is left to follow of
        // what it requires.
        let mut path = Vec::new();
        path.extend(requires.get(id).map(|requires| (id, requires.iter())));

        while let Some((id, rest)) = path.last_mut() {
            let Some(&next) = rest.next() else {
                done.insert(*id);
                path.pop();
                continue;
            };

            if done.contains(next) {
                continue;
            }

            if let Some(start) = path.iter().position(|(id, _)| *id == next) {
                let circle = path.iter().skip(start).map(|(id, _)| *id);
                return Some(circle.chain([next]).collect());
            }

            path.extend(requires.get(next).map(|requires| (next, requires.iter())));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::circle;
    use std::collections::HashMap;

    fn find<'a>(requires: &[(&'a str, &[&'a str])]) -> Option<Vec<&'a str>> {
        let ids = requires.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        let requires = requires
            .iter()
            .map(|(id, requires)| (*id, requires.to_vec()))
            .collect::<HashMap<_, _>>();
        circle(&ids, &requires)
    }

    #[test]
    fn circles_leave_out_what_leads_to_them() {
        let requires: &[(&str, &[&str])] = &[
            ("a", &["b"]),
            ("b", &["c"]),
            ("c", &["missing", "d"]),
            ("d", &["b"]),
        ];

        assert_eq!(find(requires), Some(vec!["b", "c", "d", "b"]));
    }

    #[test]
    fn required_twice_is_not_a_circle() {
        let requires: &[(&str, &[&str])] =
            &[("a", &["b", "c"]), ("b", &["d"]), ("c", &["d"]), ("d", &[])];

        assert_eq!(find(requires), None);
    }

    #[test]
    fn requiring_itself() {
        assert_eq!(find(&[("a", &["a"])]), Some(vec!["a", "a"]));
    }
}
