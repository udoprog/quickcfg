//! Replace the running `qc` with the latest GitHub release (`qc --self-update`).

use crate::opts::VERSION;
use anstyle::{AnsiColor, Color, Style};
use anyhow::{Context as _, Result};
use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};
use reinstallme::reinstall::{Check, Event, Reporter, Update};
use std::fmt;
use std::time::Duration;

const BOLD: Style = Style::new().bold();
const DIM: Style = Style::new().dimmed();
const GREEN: Style = Style::new().fg_color(Some(Color::Ansi(AnsiColor::Green)));
const YELLOW: Style = Style::new().fg_color(Some(Color::Ansi(AnsiColor::Yellow)));

const NAME: &str = "quickcfg";
const REPO: &str = "udoprog/quickcfg";
const BINARY: &str = "qc";

/// How to run the self-update.
pub struct SelfUpdate {
    /// Install the latest release even when up to date.
    pub force: bool,
    /// Only check, installing nothing.
    pub plan: bool,
    /// Show download progress as a live bar rather than plain lines.
    pub live: bool,
}

/// Check for, and unless planning install, the latest release of `qc`.
pub fn run(options: SelfUpdate) -> Result<()> {
    let bar = options.live.then(download_bar);

    let update = Update::new(NAME, REPO, VERSION)
        .binary(BINARY)
        .force(options.force)
        .reporter(reporter(bar.clone()));

    let check = update
        .check()
        .context("Failed to check for a newer release of qc")?;

    let pending = match check {
        Check::UpToDate { current, latest } => {
            print(format_args!(
                "{GREEN}qc {current} is up to date{GREEN:#} {DIM}(latest release {latest}){DIM:#}"
            ));
            return Ok(());
        }
        Check::Available(pending) => pending,
    };

    let current = pending.current().to_owned();
    let latest = pending.latest().to_owned();

    if options.plan {
        if options.force {
            print(format_args!(
                "{BOLD}would reinstall qc {latest}{BOLD:#} {DIM}(running {current}){DIM:#}"
            ));
        } else {
            print(format_args!(
                "{YELLOW}qc {latest} is available{YELLOW:#} {DIM}(running {current}); run `qc --self-update` to install it{DIM:#}"
            ));
        }

        return Ok(());
    }

    let result = pending.install();

    if let Some(bar) = &bar {
        bar.finish_and_clear();
    }

    result.with_context(|| format!("Failed to install qc {latest}"))?;

    if current == latest {
        print(format_args!("{GREEN}reinstalled qc {latest}{GREEN:#}"));
    } else {
        print(format_args!(
            "{GREEN}updated qc from {current} to {latest}{GREEN:#}"
        ));
    }

    Ok(())
}

/// A download bar drawn on stderr, hidden until the download starts.
fn download_bar() -> ProgressBar {
    let style = ProgressStyle::with_template(
        "{spinner:.cyan} {msg} [{bar:30.cyan/blue}] {bytes}/{total_bytes} {elapsed}",
    )
    .unwrap_or_else(|_| ProgressStyle::default_bar())
    .progress_chars("=> ");

    ProgressBar::with_draw_target(None, ProgressDrawTarget::hidden()).with_style(style)
}

/// Report download progress on `bar`, or as plain lines without one.
fn reporter(bar: Option<ProgressBar>) -> Reporter {
    Reporter::new(move |event| match (event, &bar) {
        (Event::Downloading { version, total, .. }, Some(bar)) => {
            if let Some(total) = total {
                bar.set_length(*total);
            }

            bar.set_message(format!("downloading qc {version}"));
            bar.set_draw_target(ProgressDrawTarget::stderr());
            bar.enable_steady_tick(Duration::from_millis(100));
        }
        (Event::Downloading { version, total, .. }, None) => match total {
            Some(total) => print(format_args!(
                "{BOLD}downloading{BOLD:#} qc {version} {DIM}({} KiB){DIM:#}",
                total / 1024
            )),
            None => print(format_args!("{BOLD}downloading{BOLD:#} qc {version}")),
        },
        (Event::DownloadProgress { done, .. }, Some(bar)) => bar.set_position(*done),
        (Event::Downloaded { .. }, Some(bar)) => bar.finish_and_clear(),
        (Event::Replacing { exe }, bar) => {
            let line = format!("{BOLD}replacing{BOLD:#} {}", exe.display());

            match bar {
                Some(bar) => bar.suspend(|| print(format_args!("{line}"))),
                None => print(format_args!("{line}")),
            }
        }
        _ => {}
    })
}

fn print(line: fmt::Arguments<'_>) {
    use std::io::Write as _;

    let mut out = anstream::stdout().lock();
    let _ = writeln!(out, "{line}");
}
