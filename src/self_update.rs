//! Replace the running `qc` with the latest GitHub release (`qc --self-update`).

use crate::error::{Error, Message, Result};
use crate::opts::VERSION;
use because::Context as _;
use fanfare::Scope;
use reinstallme::reinstall::{Check, Event, Reporter, Update};
use std::sync::{Arc, Mutex};

const NAME: &str = "quickcfg";
const REPO: &str = "udoprog/quickcfg";
const BINARY: &str = "qc";

/// How to run the self-update.
pub struct SelfUpdate {
    /// Install the latest release even when up to date.
    pub force: bool,
    /// Only check, installing nothing.
    pub plan: bool,
}

/// Check for, and unless planning install, the latest release of `qc`.
pub fn run(scope: &Scope, options: SelfUpdate) -> Result<()> {
    // The step which events are reported to, while installing.
    let installing = Arc::new(Mutex::new(None::<Scope>));

    let update = Update::new(NAME, REPO, VERSION)
        .binary(BINARY)
        .force(options.force)
        .reporter(reporter(installing.clone()));

    let pending = scope.step("checking for a new release").run(|step| {
        match update.check().context(Message::CheckingRelease)? {
            Check::UpToDate { current, latest } => {
                step.result(format_args!(
                    "qc {current} is up to date (latest release {latest})"
                ));
                Ok::<_, Error>(None)
            }
            Check::Available(pending) => {
                step.result(format_args!(
                    "qc {} is available (running {})",
                    pending.latest(),
                    pending.current()
                ));
                Ok(Some(pending))
            }
        }
    })?;

    let Some(pending) = pending else {
        return Ok(());
    };

    let current = pending.current().to_owned();
    let latest = pending.latest().to_owned();

    if options.plan {
        if options.force {
            scope.note(format_args!("would reinstall qc {latest}"));
        } else {
            scope.hint("run `qc --self-update` to install it");
        }

        return Ok(());
    }

    scope
        .step(format_args!("installing qc {latest}"))
        .run(|step| {
            set(&installing, Some(step.clone()));
            let result = pending.install();
            set(&installing, None);
            result.with_context(|| Message::InstallingRelease(latest.clone()))?;

            if current == latest {
                step.result(format_args!("reinstalled qc {latest}"));
            } else {
                step.result(format_args!("updated qc from {current} to {latest}"));
            }

            Ok(())
        })
}

fn set(installing: &Mutex<Option<Scope>>, scope: Option<Scope>) {
    if let Ok(mut installing) = installing.lock() {
        *installing = scope;
    }
}

/// Report what an install does to the step it runs in.
fn reporter(installing: Arc<Mutex<Option<Scope>>>) -> Reporter {
    Reporter::new(move |event| {
        let Ok(installing) = installing.lock() else {
            return;
        };

        let Some(scope) = installing.as_ref() else {
            return;
        };

        match event {
            Event::Downloading { total, .. } => {
                scope.activity("downloading");
                scope.progress_bytes(0, *total);
            }
            Event::DownloadProgress { done, total, .. } => scope.progress_bytes(*done, *total),
            Event::Downloaded { .. } => scope.clear_progress(),
            Event::Extracting { .. } => scope.activity("extracting"),
            Event::Replacing { exe } => {
                scope.clear_activity();
                scope.note(format_args!("replacing {}", exe.display()));
            }
            _ => {}
        }
    })
}
