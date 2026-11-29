//! Progress of a plan being executed: a live view on a terminal, or plain
//! lines otherwise, followed by a summary with timings.

use crate::unit::SystemUnit;
use anstyle::{AnsiColor, Color, Style};
use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressStyle};
use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const BOLD: Style = Style::new().bold();
const DIM: Style = Style::new().dimmed();
const RED: Style = Style::new().fg_color(Some(Color::Ansi(AnsiColor::Red)));
const GREEN: Style = Style::new().fg_color(Some(Color::Ansi(AnsiColor::Green)));
const YELLOW: Style = Style::new().fg_color(Some(Color::Ansi(AnsiColor::Yellow)));

/// Number of slowest units listed in the summary.
const SLOWEST: usize = 3;
/// Units faster than this are not worth listing as slow.
const SLOW: Duration = Duration::from_millis(10);

/// The live view the logger has to step around, if any.
static ACTIVE: Mutex<Option<MultiProgress>> = Mutex::new(None);

/// A logger which hides the live view while it writes.
struct Logger {
    inner: Box<dyn log::Log>,
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        self.inner.enabled(metadata)
    }

    fn log(&self, record: &log::Record<'_>) {
        let active = ACTIVE.lock().ok().and_then(|a| a.clone());

        match active {
            Some(multi) => multi.suspend(|| self.inner.log(record)),
            None => self.inner.log(record),
        }
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

/// Install the given logger so that it cooperates with the live view.
pub fn init_logger(inner: Box<dyn log::Log>) -> Result<(), log::SetLoggerError> {
    log::set_boxed_logger(Box::new(Logger { inner }))
}

/// How a unit ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Failed,
    Skipped,
}

impl Outcome {
    fn style(self) -> (Style, &'static str) {
        match self {
            Outcome::Done => (GREEN, "done"),
            Outcome::Failed => (RED, "failed"),
            Outcome::Skipped => (YELLOW, "skipped"),
        }
    }
}

struct StageTiming {
    index: usize,
    thread_local: bool,
    units: usize,
    elapsed: Duration,
}

#[derive(Default)]
struct Records {
    done: usize,
    failed: usize,
    skipped: usize,
    stages: Vec<StageTiming>,
    timings: Vec<(Duration, String)>,
}

struct Live {
    multi: MultiProgress,
    total: ProgressBar,
    unit_style: ProgressStyle,
}

/// Reports the progress of every unit as it runs.
pub struct Progress {
    live: Option<Live>,
    stages: usize,
    started: Instant,
    records: Mutex<Records>,
}

impl Progress {
    /// Set up progress for the given number of units and stages, live if
    /// requested.
    pub fn new(live: bool, units: usize, stages: usize) -> Self {
        let multi = live
            .then(|| MultiProgress::with_draw_target(ProgressDrawTarget::stdout()))
            .filter(|multi| !multi.is_hidden());

        let live = multi.map(|multi| {
            let total = ProgressBar::new(u64::try_from(units).unwrap_or(u64::MAX)).with_style(
                style(
                    "{spinner:.cyan} {msg} [{bar:30.cyan/blue}] {pos}/{len} {elapsed}",
                    ProgressStyle::default_bar,
                )
                .progress_chars("=> "),
            );

            let total = multi.add(total);
            total.enable_steady_tick(Duration::from_millis(100));

            if let Ok(mut active) = ACTIVE.lock() {
                *active = Some(multi.clone());
            }

            Live {
                multi,
                total,
                unit_style: style(
                    "  {spinner:.yellow} running {wide_msg}",
                    ProgressStyle::default_spinner,
                ),
            }
        });

        Self {
            live,
            stages,
            started: Instant::now(),
            records: Mutex::new(Records::default()),
        }
    }

    /// Mark the start of a stage, returning the number of units shown.
    pub fn stage(&self, index: usize, thread_local: bool, units: &[SystemUnit]) -> usize {
        let count = units.iter().filter(|u| is_visible(u)).count();

        if count == 0 {
            return 0;
        }

        let kind = kind(thread_local);
        let total = self.stages;

        match &self.live {
            Some(live) => live
                .total
                .set_message(format!("stage {index}/{total} ({kind})")),
            None => self.print(format_args!(
                "{BOLD}stage {index}/{total}{BOLD:#} {DIM}{kind}, {count} unit(s){DIM:#}"
            )),
        }

        count
    }

    /// Record how long a stage took.
    pub fn stage_done(&self, index: usize, thread_local: bool, units: usize, elapsed: Duration) {
        if units == 0 {
            return;
        }

        if let Ok(mut records) = self.records.lock() {
            records.stages.push(StageTiming {
                index,
                thread_local,
                units,
                elapsed,
            });
        }
    }

    /// Run a unit, showing it as running until it is done.
    ///
    /// Thread-local units may interact with the terminal, so the live view is
    /// hidden while they run.
    pub fn run<E>(&self, unit: &SystemUnit, f: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
        if !is_visible(unit) {
            return f();
        }

        let label = unit.unit().to_string();
        let started = Instant::now();

        let result = match &self.live {
            Some(live) if unit.thread_local => {
                let _ = live.multi.clear();
                live.multi.set_draw_target(ProgressDrawTarget::hidden());
                self.print(format_args!("{BOLD}running{BOLD:#} {label}"));
                let result = f();
                live.multi.set_draw_target(ProgressDrawTarget::stdout());
                result
            }
            Some(live) => {
                let bar = live.multi.insert_before(
                    &live.total,
                    ProgressBar::new_spinner()
                        .with_style(live.unit_style.clone())
                        .with_message(label.clone()),
                );

                // A bar which has never drawn is left out of the view.
                bar.tick();

                let result = f();
                bar.finish_and_clear();
                live.multi.remove(&bar);
                result
            }
            None => f(),
        };

        let outcome = if result.is_ok() {
            Outcome::Done
        } else {
            Outcome::Failed
        };

        self.record(outcome, Some(started.elapsed()), label);
        result
    }

    /// Mark a unit as skipped, since something it depends on did not run.
    pub fn skip(&self, unit: &SystemUnit) {
        if is_visible(unit) {
            self.record(Outcome::Skipped, None, unit.unit().to_string());
        }
    }

    fn record(&self, outcome: Outcome, elapsed: Option<Duration>, label: String) {
        let (style, word) = outcome.style();

        let time = match elapsed {
            Some(elapsed) => format_duration(elapsed),
            None => String::new(),
        };

        self.print(format_args!(
            "  {style}{word:<7}{style:#} {DIM}{time:>7}{DIM:#} {label}"
        ));

        if let Some(live) = &self.live {
            live.total.inc(1);
        }

        if let Ok(mut records) = self.records.lock() {
            let count = match outcome {
                Outcome::Done => &mut records.done,
                Outcome::Failed => &mut records.failed,
                Outcome::Skipped => &mut records.skipped,
            };

            *count = count.saturating_add(1);

            if let Some(elapsed) = elapsed {
                records.timings.push((elapsed, label));
            }
        }
    }

    /// Print a line, stepping around the live view.
    fn print(&self, line: std::fmt::Arguments<'_>) {
        let write = || {
            let _ = writeln!(anstream::stdout(), "{line}");
        };

        match &self.live {
            Some(live) => live.multi.suspend(write),
            None => write(),
        }
    }

    /// Stop the live view and print a summary.
    pub fn finish(self) {
        if let Some(live) = &self.live {
            live.total.finish_and_clear();
            let _ = live.multi.clear();

            if let Ok(mut active) = ACTIVE.lock() {
                *active = None;
            }
        }

        let elapsed = self.started.elapsed();

        let Ok(mut records) = self.records.into_inner() else {
            return;
        };

        let mut out = anstream::stdout().lock();
        let _ = write_summary(&mut out, &mut records, self.stages, elapsed);
    }
}

fn write_summary(
    out: &mut dyn Write,
    records: &mut Records,
    stages: usize,
    elapsed: Duration,
) -> std::io::Result<()> {
    let units = records
        .done
        .saturating_add(records.failed)
        .saturating_add(records.skipped);

    writeln!(out)?;
    write!(
        out,
        "{BOLD}summary:{BOLD:#} {units} unit(s) in {stages} stage(s), {}: ",
        format_duration(elapsed)
    )?;

    let parts = [
        (Outcome::Done, records.done),
        (Outcome::Failed, records.failed),
        (Outcome::Skipped, records.skipped),
    ];

    let mut first = true;

    for (outcome, count) in parts {
        if count == 0 && outcome != Outcome::Done {
            continue;
        }

        let (style, word) = outcome.style();
        let sep = if first { "" } else { ", " };
        first = false;
        write!(out, "{sep}{style}{count} {word}{style:#}")?;
    }

    writeln!(out)?;

    for stage in &records.stages {
        writeln!(
            out,
            "  {DIM}stage {:<3} {:<12} {:>4} unit(s) {:>7}{DIM:#}",
            stage.index,
            kind(stage.thread_local),
            stage.units,
            format_duration(stage.elapsed)
        )?;
    }

    records.timings.retain(|(elapsed, _)| *elapsed >= SLOW);

    if !records.timings.is_empty() {
        records
            .timings
            .sort_by_key(|(elapsed, _)| std::cmp::Reverse(*elapsed));
        writeln!(out, "{BOLD}slowest:{BOLD:#}")?;

        for (elapsed, label) in records.timings.iter().take(SLOWEST) {
            writeln!(
                out,
                "  {DIM}{:>7}{DIM:#} {label}",
                format_duration(*elapsed)
            )?;
        }
    }

    Ok(())
}

fn style(template: &str, fallback: fn() -> ProgressStyle) -> ProgressStyle {
    ProgressStyle::with_template(template).unwrap_or_else(|_| fallback())
}

/// System units only order other units, so they are not shown.
fn is_visible(unit: &SystemUnit) -> bool {
    unit.unit().kind() != "System"
}

fn kind(thread_local: bool) -> &'static str {
    if thread_local {
        "thread-local"
    } else {
        "parallel"
    }
}

fn format_duration(d: Duration) -> String {
    if d < Duration::from_millis(1) {
        "<1ms".to_owned()
    } else if d < Duration::from_secs(1) {
        format!("{}ms", d.as_millis())
    } else {
        format!("{:.2}s", d.as_secs_f64())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_counts_and_timings() {
        let mut records = Records {
            done: 2,
            failed: 1,
            skipped: 0,
            stages: vec![StageTiming {
                index: 2,
                thread_local: false,
                units: 3,
                elapsed: Duration::from_millis(12),
            }],
            timings: vec![
                (Duration::from_millis(2), "fast".into()),
                (Duration::from_millis(1500), "slow".into()),
                (Duration::from_millis(50), "medium".into()),
            ],
        };

        let mut out = Vec::new();
        write_summary(&mut out, &mut records, 3, Duration::from_millis(1600)).unwrap();
        let out = String::from_utf8(out).unwrap();
        let out = anstream::adapter::strip_str(&out).to_string();

        assert!(
            out.contains("3 unit(s) in 3 stage(s), 1.60s: 2 done, 1 failed\n"),
            "{out}"
        );
        assert!(out.contains("stage 2   parallel"), "{out}");
        let slow = out.find("1.50s slow").unwrap();
        let medium = out.find("50ms medium").unwrap();
        assert!(slow < medium, "{out}");
        assert!(!out.contains("fast"), "{out}");
    }
}
