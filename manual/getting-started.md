# Getting started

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

It tells you if the install directory is not on your `PATH`. Once installed,
`qc --self-update` replaces it with the newest release (see [Keeping up to
date](updates.md#updating-qc-itself)).

On Windows, download the zip from the
[releases](https://github.com/udoprog/quickcfg/releases). On any platform with
a Rust toolchain you can also build it from source:

```bash
cargo install quickcfg
```

## Your configuration repository

quickcfg reads its configuration from a directory called the *configuration
root*, which is a git repository you own. A small one looks like this:

```text
dotfiles/
├── .gitignore
├── quickcfg.yml        what to apply
├── secrets.yml         private values, never committed
├── db/
│   ├── common.yml      values for every machine
│   └── fedora.yml      values for Fedora machines only
└── home/               files to put in your home directory
    ├── .gitconfig
    └── .config/
        └── nvim/init.vim
```

`quickcfg.yml` names the data files to read and the systems to apply:

```yaml
hierarchy:
  - secrets.yml
  - db/common.yml
  - db/{distro}.yml

systems:
  - type: copy-dir
    from: home
    to: home://
    templates: true
  - type: install
```

This copies everything under `home/` into your home directory, filling in
[templates](templating.md) from the [hierarchy](hierarchy.md), and installs
the `packages` listed in the hierarchy with your distribution's package
manager. [Configuration](configuration.md) describes the file in full, and
[Systems](systems.md) lists everything you can put under `systems`.

quickcfg keeps its own state inside the configuration root, and your secrets
should stay out of git, so add a `.gitignore`:

```gitignore
/secrets.yml
/.state.yml
/.state
```

Commit the rest and push it somewhere `qc` can clone it from. My own
[dotfiles](https://github.com/udoprog/dotfiles) are a larger example.

## Set up a machine

Have `qc` clone your repository into the default configuration root:

```bash
qc --init <git-url>
```

Running `qc` without a configuration root asks whether to set one up and for
the repository to clone, which does the same thing. To see where the
configuration root and the state live on this machine:

```bash
qc --paths
```

The default root is `quickcfg` in your platform's configuration directory:
`~/.config/quickcfg` on Linux, `~/Library/Application Support/quickcfg` on
macOS and `%APPDATA%\quickcfg` on Windows. Use `--root <dir>` to run against a
configuration somewhere else.

## Look before you apply

See what `qc` would do, without changing anything:

```bash
qc --plan
```

It lists every path it would create, update or link, with a diff of the
contents, and the order in which it would do things. [Plans, diffs and the
unit graph](plan.md) explains the output. When it looks right, apply it:

```bash
qc
```

The first run checks your repository for updates before applying it, and
again every `git_refresh` (three days unless configured). This expects the
configuration root to be a git clone with an `origin` remote. See [Keeping up
to date](updates.md).

Keep the source of truth in the repository: changes made by hand to the files
`qc` manages can be overwritten by the next run ([State and change
detection](state.md) says exactly when).
