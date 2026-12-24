//! [<img alt="github" src="https://img.shields.io/badge/github-udoprog/quickcfg-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/quickcfg)
//! [<img alt="crates.io" src="https://img.shields.io/crates/v/quickcfg.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/quickcfg)
//! [<img alt="site" src="https://img.shields.io/badge/site-quickcfg-e78ac3?style=for-the-badge" height="20">](https://udoprog.github.io/quickcfg/)
//! [<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-quickcfg-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/quickcfg)
//! [<img alt="manual" src="https://img.shields.io/badge/manual-quickcfg-b7410e?style=for-the-badge&logo=mdbook&logoColor=white" height="20">](https://udoprog.github.io/quickcfg/#/manual/)
//!
//! Configure your machines from one git repository.
//!
//! Setting up a new machine or keeping dotfiles in sync across several gets
//! repetitive. quickcfg (`qc`) reads a TOML configuration from your [dotfiles]
//! repository and brings the machine in line with it: copying and linking
//! files, filling in templates, installing packages and cloning repositories.
//! Run it on every machine you use to keep them consistent, with per-machine
//! overrides where they differ.
//!
//! See it in action on the [site](https://udoprog.github.io/quickcfg/).
//!
//! * **Preview changes first.** `qc --plan` shows every path it would create,
//!   update or link, with content diffs and execution order, without changing
//!   anything.
//! * **Parallel and incremental.** Work is planned into a dependency graph and
//!   run in parallel stages. Files and packages that are already up to date are
//!   skipped.
//! * **Concise configuration.** A single rule, such as copying a directory with
//!   templates enabled, can manage an entire home directory instead of listing
//!   files one by one.
//! * **One repository for every machine.** Share one setup across Linux, macOS
//!   and Windows. Per-machine values live in layered TOML files, and secrets
//!   can stay in a git-ignored file.
//! * **Pulls configuration updates.** Before applying, `qc` checks your
//!   configuration repository for new commits and pulls them, so changes pushed
//!   from one machine reach the others.
//! * **Single binary.** Compiled into one executable (`qc`) with no runtime
//!   dependencies to install.
//!
//! [dotfiles]: https://github.com/udoprog/dotfiles
//!
//! <br>
//!
//! ## Getting started
//!
//! On x86_64 Linux and Apple silicon macOS, install the latest prebuilt `qc`
//! into `~/.local/bin` (on Windows, download the zip from the [releases] page;
//! on any platform with a Rust toolchain, run `cargo install quickcfg`):
//!
//! ```bash
//! curl -fsSL https://udoprog.github.io/quickcfg/install.sh | sh
//! ```
//!
//! Later, `qc --self-update` replaces it with the newest release.
//!
//! A `quickcfg.toml` file at the root of your repository lists two things:
//! `hierarchy` (the TOML data files to read, most specific first) and `systems`
//! (the steps to apply). This example copies `home/` into your home directory
//! (`qc://home`), fills in templates from those data files, and installs the
//! packages they list:
//!
//! ```toml
//! hierarchy = [
//!     "secrets.toml",
//!     "db/{distro}.toml",
//!     "db/common.toml",
//! ]
//!
//! [[systems]]
//! type = "copy-dir"
//! from = "home"
//! to = "qc://home"
//! templates = true
//!
//! [[systems]]
//! type = "install"
//! ```
//!
//! Clone and apply your repository on a new machine:
//!
//! ```bash
//! qc --init <git-url>
//! ```
//!
//! Before applying later changes (or against a local checkout with
//! `qc --root <dir> --plan`), preview what `qc` would change with `qc --plan`,
//! then apply it with `qc`:
//!
//! ```bash
//! qc --plan
//! qc
//! ```
//!
//! ```text
//! system #0 copy directory from `home` to `qc://home`
//!   ~ update      /home/john/.gitconfig (76 -> 77 bytes)
//! /home/john/.gitconfig
//!    1   [user]
//!    2       name = John Doe
//!    3   [core]
//!    4 -     editor = vim
//!    4 +     editor = nvim
//!   + create      /home/john/.config/nvim
//!   + create      /home/john/.config/nvim/init.vim (11 bytes, mode 644)
//! /home/john/.config/nvim/init.vim · new file
//!    1 + set number
//! system #1 install packages using primary provider
//!   * run         fedora: install packages (installed set not checked): git, neovim, zsh
//! ...
//! summary: 4 unit(s) in 3 stage(s); 2 create, 1 update
//! ```
//!
//! The [manual] covers the rest: the [hierarchy], [templates], every [system]
//! and the [command line].
//!
//! [releases]: https://github.com/udoprog/quickcfg/releases
//! [manual]: https://udoprog.github.io/quickcfg/#/manual/
//! [hierarchy]: https://udoprog.github.io/quickcfg/#/manual/hierarchy
//! [templates]: https://udoprog.github.io/quickcfg/#/manual/templating
//! [system]: https://udoprog.github.io/quickcfg/#/manual/systems
//! [command line]: https://udoprog.github.io/quickcfg/#/manual/cli

#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_types,
        reason = "tests may use the disk"
    )
)]

pub mod add_path;
pub mod apply;
mod command;
pub mod config;
mod db;
pub mod edit;
pub mod environment;
mod error;
pub mod facts;
pub mod ffi;
mod file_operations;
mod file_system;
pub mod git;
pub mod hierarchy;
pub mod http;
pub mod migrate;
pub mod opts;
mod os;
pub mod packages;
#[cfg(any(windows, test))]
mod params;
pub mod plan;
mod rustup;
pub mod self_update;
pub mod stage;
mod state;
pub mod sync;
pub mod system;
mod template;
#[cfg(test)]
mod testing;
mod timestamp;
pub mod unit;
mod user_path;
pub mod verify;
mod walk;

pub use self::command::Command;
pub use self::config::Config;
pub use self::db::{Db, Legacy};
pub use self::error::Error;
#[doc(hidden)]
pub use self::error::Message;
pub use self::file_operations::{Load, Save};
pub use self::file_system::FileSystem;
pub use self::state::{DiskState, State};
pub use self::template::{Dirs, Template};
pub use self::timestamp::Timestamp;

pub(crate) use self::facts::Facts;
pub(crate) use self::hierarchy::Data;
pub(crate) use self::opts::Opts;
pub(crate) use self::unit::{SystemUnit, UnitAllocator, UnitId};
