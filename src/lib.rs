//! [<img alt="github" src="https://img.shields.io/badge/github-udoprog/quickcfg-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/quickcfg)
//! [<img alt="crates.io" src="https://img.shields.io/crates/v/quickcfg.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/quickcfg)
//! [<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-quickcfg-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/quickcfg)
//!
//! Your machines, configured from one git repository, quickly.
//!
//! quickcfg (`qc`) reads a declarative configuration from your [dotfiles]
//! repository and brings the machine it runs on in line with it: files copied,
//! linked and filled in from templates, packages installed, repositories cloned
//! and kept up to date. Run it on every machine you use, and they all end up the
//! same, with the differences you asked for.
//!
//! ![qc applying a configuration](https://raw.githubusercontent.com/udoprog/quickcfg/main/gfx/example1.gif)
//!
//! * **See it before it happens.** `qc --plan` shows every path it would create,
//!   update or link, with content diffs and the order it runs things in, without
//!   changing anything.
//! * **Fast.** Everything is planned up front into a dependency graph and run in
//!   parallel stages, and only what has changed is touched.
//! * **Small configuration.** A few powerful systems, like `copy-dir` with
//!   templates, do a lot of work with very little configuration.
//! * **One repository for every machine.** Values are layered per distribution or
//!   operating system, with secrets kept out of git.
//! * **Keeps itself up to date.** It pulls changes to your configuration before
//!   applying it, so what you push from one machine reaches the others.
//! * **A single binary.** Nothing to install beside `qc` itself.
//!
//! [dotfiles]: https://github.com/udoprog/dotfiles
//!
//! <br>
//!
//! ## Getting started
//!
//! On Linux and macOS, install the latest release into `~/.local/bin` (on
//! Windows, use the [releases] or `cargo install quickcfg`):
//!
//! ```bash
//! curl -fsSL https://udoprog.github.io/quickcfg/install.sh | sh
//! ```
//!
//! Later, `qc --self-update` replaces it with the newest release.
//!
//! A `quickcfg.yml` at the root of your configuration repository describes what to
//! apply. This one copies `home/` into your home directory, filling in templates
//! from the data files listed under `hierarchy`, and installs the packages they
//! list:
//!
//! ```yaml
//! hierarchy:
//!   - secrets.yml
//!   - db/{distro}.yml
//!   - db/common.yml
//!
//! systems:
//!   - type: copy-dir
//!     from: home
//!     to: home://
//!     templates: true
//!   - type: install
//! ```
//!
//! Clone it onto a machine, look at what it would do, and apply it:
//!
//! ```bash
//! qc --init <git-url>
//! qc --plan
//! qc
//! ```
//!
//! ```text
//! system #0 install packages using primary provider
//!   * run         fedora: install packages (installed set not checked): git, neovim, zsh
//! system #1 copy directory from `home` to `home://`
//!   ~ update      /home/john/.gitconfig (76 -> 77 bytes)
//!       │ @@ -2,4 +2,4 @@
//!       │  [user]
//!       │      name = John Doe
//!       │  [core]
//!       │ -    editor = vim
//!       │ +    editor = nvim
//!   + create      /home/john/.config/nvim
//!   + create      /home/john/.config/nvim/init.vim (11 bytes, mode 644)
//!       │ @@ -0,0 +1 @@
//!       │ +set number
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

mod command;
mod config;
pub mod environment;
pub mod facts;
pub mod ffi;
mod file_operations;
mod file_system;
pub mod git;
pub mod hierarchy;
pub mod opts;
mod os;
pub mod packages;
pub mod plan;
pub mod progress;
mod rustup;
pub mod self_update;
pub mod stage;
mod state;
pub mod system;
mod template;
mod timestamp;
pub mod unit;

pub use self::command::Command;
pub use self::config::Config;
pub use self::file_operations::{Load, Save};
pub use self::file_system::FileSystem;
pub use self::state::{DiskState, State};
pub use self::template::Template;
pub use self::timestamp::Timestamp;

pub(crate) use self::facts::Facts;
pub(crate) use self::hierarchy::Data;
pub(crate) use self::opts::Opts;
pub(crate) use self::unit::{SystemUnit, UnitAllocator, UnitId};
