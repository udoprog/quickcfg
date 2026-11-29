//! Utilities to process a set of units into a set of inter-dependent stages.

use std::collections::HashSet;

use crate::unit::{Dependency, SystemUnit};

/// Discrete stage to run.
/// Unless a stage is marked as `true` in thread_local, units in this stage can be run in parallel.
pub struct Stage {
    pub thread_local: bool,
    pub units: Vec<SystemUnit>,
}

/// Units ordered into stages, computed before anything runs.
pub struct Schedule {
    pub stages: Vec<Stage>,
    /// Units whose dependencies are never provided.
    pub unscheduled: Vec<SystemUnit>,
}

/// Order units into stages, assuming every unit succeeds.
///
/// Parallel stages are preferred: thread-local units only form a stage once no
/// parallel unit is ready.
pub fn schedule(units: impl IntoIterator<Item = SystemUnit>) -> Schedule {
    let mut pending = units.into_iter().collect::<Vec<_>>();
    let mut provided = HashSet::new();
    let mut thread_locals = Vec::new();
    let mut stages = Vec::new();

    loop {
        let mut parallel = Vec::new();
        let mut next = Vec::new();

        for unit in pending.drain(..) {
            if !unit.dependencies.iter().all(|d| provided.contains(d)) {
                next.push(unit);
                continue;
            }

            if unit.thread_local {
                thread_locals.push(unit);
            } else {
                parallel.push(unit);
            }
        }

        pending = next;

        let stage = if !parallel.is_empty() {
            Stage {
                thread_local: false,
                units: parallel,
            }
        } else if !thread_locals.is_empty() {
            Stage {
                thread_local: true,
                units: std::mem::take(&mut thread_locals),
            }
        } else {
            break;
        };

        for unit in &stage.units {
            provide(&mut provided, unit);
        }

        stages.push(stage);
    }

    Schedule {
        stages,
        unscheduled: pending,
    }
}

/// Record everything the given unit provides once it has run.
pub fn provide(provided: &mut HashSet<Dependency>, unit: &SystemUnit) {
    provided.extend(unit.provides.iter().copied());
    provided.insert(Dependency::Unit(unit.id));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unit::{CreateDir, UnitAllocator};

    #[test]
    fn stages_follow_dependencies() {
        let allocator = UnitAllocator::default();
        let a = allocator.unit(CreateDir("a".into()));
        let mut b = allocator.unit(CreateDir("a/b".into()));
        b.dependencies.push(Dependency::Unit(a.id));
        let mut local = allocator.unit(CreateDir("c".into()));
        local.thread_local = true;
        let mut stuck = allocator.unit(CreateDir("d".into()));
        stuck.dependencies.push(Dependency::File(1000));

        let (a_id, b_id, local_id, stuck_id) = (a.id, b.id, local.id, stuck.id);
        let schedule = schedule([b, stuck, local, a]);

        let stages = schedule
            .stages
            .iter()
            .map(|s| {
                (
                    s.thread_local,
                    s.units.iter().map(|u| u.id).collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>();

        assert_eq!(
            stages,
            [
                (false, vec![a_id]),
                (false, vec![b_id]),
                (true, vec![local_id])
            ]
        );
        assert_eq!(
            schedule
                .unscheduled
                .iter()
                .map(|u| u.id)
                .collect::<Vec<_>>(),
            [stuck_id]
        );
    }
}
