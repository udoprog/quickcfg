# Getting started

This page walks through installing `qc`, setting up a small configuration
repository, previewing what `qc` will change and applying it to a machine.

## Install

On Linux (x86_64) and macOS (Apple silicon), install the latest prebuilt `qc`
into `~/.local/bin`:

```bash
curl -fsSL https://udoprog.github.io/quickcfg/install.sh | sh
```

The script takes two environment variables:

* `QUICKCFG_INSTALL_DIR`: where to put `qc` instead of `~/.local/bin`.
* `QUICKCFG_VERSION`: a release tag (such as `0.6.3`) to install instead of
  the latest release.

The script warns you if the install directory is not on your `PATH`. Once
installed, `qc --self-update` replaces `qc` with the newest release (see
[Keeping up to date](updates.md#updating-qc-itself)).

On Windows, download the zip from the
[releases page](https://github.com/udoprog/quickcfg/releases). On any platform
with a Rust toolchain, you can also build from source:

```bash
cargo install quickcfg
```

## Your configuration repository

quickcfg reads its setup from a directory called the *configuration root*,
which is a git repository you own. A small repository looks like this:

```text
dotfiles/
├── .gitignore
├── quickcfg.toml       what to apply
├── secrets.toml        private values, never committed
├── db/
│   ├── common.toml     values shared by every machine
│   └── fedora.toml     values for Fedora machines only
└── home/               files to put in your home directory
    ├── .gitconfig
    └── .config/
        └── nvim/init.vim
```

At the root of the repository, `quickcfg.toml` lists two sections:
`hierarchy` (TOML data files layered from most specific to most general) and
`systems` (the steps `qc` runs):

```toml
hierarchy = [
    "secrets.toml",
    "db/{distro}.toml",
    "db/common.toml",
]

[[systems]]
type = "copy-dir"
from = "home"
to = "qc://home"
templates = true

[[systems]]
type = "install"
```

Earlier files in `hierarchy` override later ones, so values in `secrets.toml`
override `db/{distro}.toml`, which in turn overrides `db/common.toml`.
`{distro}` is a detected machine fact (such as `fedora` or `debian`); files
that don't exist on the current machine are skipped.

Under `systems`, `copy-dir` copies everything in `home/` into your home
directory (`qc://home`) and fills in any [templates](templating.md) from the
[hierarchy](hierarchy.md). `install` installs the `packages` listed in the
hierarchy using your distribution's package manager. See
[Configuration](configuration.md) for the full file format and
[Systems](systems.md) for every available system type.

quickcfg stores its own state inside the configuration root, and private
values should stay out of git, so add a `.gitignore`:

```gitignore
/secrets.toml
/.state
```

Commit the rest and push it to a git host `qc` can clone from. For a larger
real-world example, see the author's
[dotfiles](https://github.com/udoprog/dotfiles).

## Set up a machine

The default configuration root is `quickcfg` inside your platform's
configuration directory: `~/.config/quickcfg` on Linux,
`~/Library/Application Support/quickcfg` on macOS and `%APPDATA%\quickcfg` on
Windows. Run `qc --paths` to print the exact paths on your machine:

```bash
qc --paths
```

There are two ways to bring a repository onto a machine:

* **Preview first:** clone your repository with `git clone` into the default
  configuration root (or anywhere else and pass `--root <dir>`), then run
  `qc --plan` before applying anything.
* **Clone and apply in one step:** run `qc --init <git-url>` to clone into the
  default configuration root and apply the configuration right away:

```bash
qc --init <git-url>
```

Running `qc` with no configuration root yet prompts you to set one up and asks
for the repository URL, which does the same thing as `--init`.

## Look before you apply

Before applying changes—whether on a fresh checkout or after editing your
repository—run `qc --plan` to see what `qc` would do without modifying
anything:

```bash
qc --plan
```

The plan lists every path `qc` would create, update or link, along with
content diffs and the order in which steps run. See [Plans, diffs and the unit
graph](plan.md) for how to read it. When the plan looks right, apply it:

```bash
qc
```

Before applying, `qc` checks your repository for new commits on the first run
and again every `git_refresh` (three days by default). This expects the
configuration root to be a git clone with an `origin` remote. See [Keeping up
to date](updates.md).

Treat your git repository as the source of truth: hand-edits to files that
`qc` manages can be overwritten on a later run. [State and change
detection](state.md) explains exactly when files are overwritten.
