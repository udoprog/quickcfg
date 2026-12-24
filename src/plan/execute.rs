//! Running a plan, each unit as a task.

use std::collections::HashSet;

use fanfare::{Group, Scope};
use terrarium::Filesystem;

use crate::error::{Error, Message};
use crate::git::GitSystem;
use crate::hierarchy::Data;
use crate::http::Http;
use crate::packages;
use crate::stage;
use crate::unit::{SystemUnit, UnitInput};
use crate::{Config, Db, State, Timestamp};

use super::Plan;

/// What [`Plan::execute`] needs.
pub struct Execute<'a, 's> {
    /// The filesystem units write to.
    pub fs: &'a Filesystem,
    /// The pool parallel stages run on.
    pub pool: &'a rayon::ThreadPool,
    pub config: &'a Config,
    pub now: Timestamp,
    pub data: &'a Data,
    pub packages: &'a packages::Provider,
    /// The state, which every unit adds to once it has run.
    pub state: &'a mut State<'s>,
    /// Where what a stage adds to the state is stored once it has run.
    pub db: &'a Db,
    pub git_system: &'a dyn GitSystem,
    /// What files are downloaded with.
    pub http: &'a dyn Http,
    pub scope: &'a Scope,
}

impl Plan {
    /// Run every stage of the plan in order, each unit as a task of one
    /// group.
    ///
    /// A unit runs only once all of its dependencies have run successfully.
    /// Those which do not are skipped.
    ///
    /// The state is stored after every stage, and after each unit of one which
    /// runs one at a time, so that a run which is killed knows what it did.
    pub fn execute<'s>(self, input: Execute<'_, 's>) -> Result<(), Error> {
        use rayon::prelude::*;

        let Execute {
            fs,
            pool,
            config,
            now,
            data,
            packages,
            state,
            db,
            git_system,
            http,
            scope,
        } = input;

        let mut provided = HashSet::new();
        let mut failed = false;
        let mut skipped = Vec::new();

        let units = self
            .schedule
            .stages
            .iter()
            .flat_map(|s| &s.units)
            .chain(&self.schedule.unscheduled)
            .filter(|u| is_visible(u))
            .count();

        let group = scope.group("apply", units);

        for (i, stage) in (1usize..).zip(self.schedule.stages) {
            let (ready, blocked): (Vec<SystemUnit>, Vec<SystemUnit>) = stage
                .units
                .into_iter()
                .partition(|u| u.dependencies.iter().all(|d| provided.contains(d)));

            for unit in blocked.iter().filter(|u| is_visible(u)) {
                group.task(unit.unit()).skip("a unit it depends on failed");
            }

            skipped.extend(blocked);

            if ready.is_empty() {
                continue;
            }

            if log::log_enabled!(log::Level::Trace) {
                log::trace!(
                    "Running stage #{} ({} unit(s)) (thread_local: {})",
                    i,
                    ready.len(),
                    stage.thread_local
                );

                for (i, unit) in ready.iter().enumerate() {
                    log::trace!("{:2}: {}", i, unit);
                }
            }

            let apply = |unit: &SystemUnit, read_state: &State<'s>| {
                let mut s = State::new(config, now);

                let result = run(scope, &group, unit, |scope| {
                    unit.apply(UnitInput {
                        fs,
                        data,
                        packages,
                        read_state,
                        state: &mut s,
                        now,
                        git_system,
                        http,
                        scope,
                    })
                });

                (result.is_ok(), s)
            };

            let results = if stage.thread_local {
                let mut results = Vec::with_capacity(ready.len());

                for unit in ready {
                    let (ok, s) = apply(&unit, state);
                    store(db, state, s)?;
                    results.push((ok, unit));
                }

                results
            } else {
                let read_state = &*state;

                let results = pool.install(|| {
                    ready
                        .into_par_iter()
                        .map(|unit| {
                            let (ok, s) = apply(&unit, read_state);
                            (ok, unit, s)
                        })
                        .collect::<Vec<_>>()
                });

                let mut out = Vec::with_capacity(results.len());
                let mut added = State::new(config, now);

                for (ok, unit, s) in results {
                    added.extend(s);
                    out.push((ok, unit));
                }

                store(db, state, added)?;
                out
            };

            for (ok, unit) in results {
                if ok {
                    stage::provide(&mut provided, &unit);
                } else {
                    failed = true;
                }
            }
        }

        for unit in self.schedule.unscheduled.iter().filter(|u| is_visible(u)) {
            group
                .task(unit.unit())
                .skip("what it depends on is never provided");
        }

        drop(group);

        if failed {
            return Err(Message::FailedUnits.into());
        }

        skipped.extend(self.schedule.unscheduled);

        if !skipped.is_empty() {
            if log::log_enabled!(log::Level::Trace) {
                log::trace!("Unable to schedule the following units:");

                for (i, unit) in skipped.into_iter().enumerate() {
                    log::trace!("{:2}: {}", i, unit);
                }
            }

            return Err(Message::Unscheduled.into());
        }

        Ok(())
    }
}

/// Extend `state` with what was `added` to it, and store that.
fn store(db: &Db, state: &mut State<'_>, added: State<'_>) -> Result<(), Error> {
    let Some(added) = added.serialize() else {
        return Ok(());
    };

    let result = db.save(&added);
    state.extend_stored(added);
    result
}

/// Run a unit as a task of `group`.
///
/// System units only order other units, so they are run in `scope` and not
/// shown.
fn run(
    scope: &Scope,
    group: &Group,
    unit: &SystemUnit,
    apply: impl FnOnce(&Scope) -> Result<(), Error>,
) -> Result<(), Error> {
    if !is_visible(unit) {
        return apply(scope);
    }

    group.task(unit.unit()).run(apply)
}

fn is_visible(unit: &SystemUnit) -> bool {
    unit.unit().kind() != "System"
}
