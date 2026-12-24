# Configuration

`quickcfg.toml` sits at the root of your configuration repository. It is
written in [TOML](https://toml.io) and has two main sections—`hierarchy` for
your data files and `systems` for the steps to apply—along with optional
refresh intervals:

```toml
git_refresh = "1d"
package_refresh = "1h"

hierarchy = [
    "secrets.toml",
    "db/{distro}.toml",
    "db/common.toml",
]

[[systems]]
type = "copy-dir"
id = "dotfiles"
from = "home"
to = "qc://home"
templates = true

[[systems]]
type = "link"
requires = ["dotfiles"]
path = "qc://home/.vimrc"
link = "qc://home/.config/nvim/init.vim"

[[systems]]
type = "install"
```

Each `[[systems]]` header starts the next system in the list. Plain keys such
as `hierarchy` go before the first of them, since everything after a header
belongs to that system.

Unknown fields are rejected at load time, both at the top level and inside
every system, so a typo is caught instead of silently ignored.

Earlier versions read `quickcfg.yml` and hierarchy files written in YAML. They
are no longer read: `qc` stops with an error pointing at
[`qc migrate`](cli.md#converting-to-toml), which converts them to TOML.

## Fields

* `hierarchy` (required): the TOML data files to read, most specific first
  (earlier files override later ones). Each entry is a [path](#paths) relative
  to the configuration root and may use facts like `{distro}`. Missing files
  are skipped. See [The hierarchy and facts](hierarchy.md).
* `systems` (required): the steps to apply, each with a `type`. See
  [Systems](systems.md) for every type.
* `git_refresh` (default `3d`): how often to check the configuration
  repository for updates. See [Keeping up to date](updates.md).
* `package_refresh` (default `1h`): how long an unchanged package list counts
  as installed before [`install`](systems.md#install) queries the package
  manager again. See [State and change detection](state.md).

Durations use [humantime](https://docs.rs/humantime) syntax, such as `30m`,
`12h`, `1d` or `2weeks`.

## Fields every system has

Besides its own fields, every system accepts two optional ordering fields:

* `id`: a name for the system that other systems can reference in `requires`.
  Some systems also use `id` to track their state between runs (noted on each
  system).
* `requires`: a list of system ids that must finish successfully before
  anything in this system runs.

Use `requires` when one step depends on another that doesn't share the same
paths—for example, copying custom plugins into `~/.oh-my-zsh/custom` only
after `git-sync` has cloned `~/.oh-my-zsh`:

```toml
[[systems]]
type = "git-sync"
id = "oh-my-zsh"
path = "qc://home/.oh-my-zsh"
remote = "https://github.com/ohmyzsh/ohmyzsh.git"

[[systems]]
type = "copy-dir"
requires = ["oh-my-zsh"]
from = "zsh-custom"
to = "qc://home/.oh-my-zsh/custom"
```

Ids in `requires` that don't match any system are ignored. Two systems with the
same `id`, or systems which require each other in a circle, make the plan fail
before anything changes.

Systems without a `requires` relationship can run in parallel, except where
they touch the same paths: a file is always written after its parent directory
is created, whichever system creates it. See [Plans, diffs and the unit
graph](plan.md) for how ordering works.

Each file or symlink belongs to one system. Two systems writing the same file,
or one system writing a file or symlink where another writes something below
it, make the plan fail before anything changes, even with `--force` (see
[Shared paths](plan.md#shared-paths)). Directories are shared: any number of
systems may create the same directory or write different files into it, and
other systems may write into a `git-sync` checkout.

## Paths

Paths in `quickcfg.toml` (`from`, `to`, `path`, `link` and entries in
`hierarchy`) are relative to the configuration root, and can use three forms
of expansion:

* `qc://<what>/` at the start makes the path relative to one of your
  [directories](#directories) instead, such as `qc://config/nvim`.
* `{name}` expands to the [fact](hierarchy.md#facts) named `name`, such as
  `db/{distro}.toml`.
* `$NAME` expands to the environment variable `NAME` (uppercase letters and
  `_`), such as `db/users/$USER.toml`.

An empty `{}`, an unclosed `{`, or a `$` not followed by an uppercase variable
name makes the configuration fail to load.

Paths are never absolute: they are always taken from the configuration root or
the directory named by `qc://<what>`, even if an expanded variable contains a
leading `/`. A `..` can still lead out of it. The one exception is the entries
of a [`path`](systems.md#path) system, which may be absolute.

If a fact or environment variable used in a path is unset, that path is
skipped: a hierarchy entry is ignored, and a system using it does nothing.
That is why `db/{distro}.toml` drops out cleanly on machines where no Linux
distribution is detected. The one exception is
[`download`](systems.md#download), which fails if its target path cannot be
resolved. Files which `qc` wrote earlier for a skipped system are
[removed](state.md#removing-what-is-no-longer-written).

### Directories

`<what>` in `qc://<what>/<path>` is one of the following. `qc://home` on its own
is the directory itself, and the same goes for the others.

| `<what>` | Linux            | macOS                           | Windows          |
| -------- | ---------------- | ------------------------------- | ---------------- |
| `home`   | `~`              | `~`                             | `%USERPROFILE%`  |
| `bin`    | `~/.local/bin`   | none                            | none             |
| `data`   | `~/.local/share` | `~/Library/Application Support` | `%APPDATA%`      |
| `cache`  | `~/.cache`       | `~/Library/Caches`              | `%LOCALAPPDATA%` |
| `config` | `~/.config`      | `~/Library/Application Support` | `%APPDATA%`      |

On Linux the `XDG_*` environment variables change these. Using an unknown
`<what>`, or one which has no directory on your platform, is an error.
`hierarchy` entries are always relative to the configuration root and don't
take `qc://`. The older `home://<path>` is still accepted and means the same as
`qc://home/<path>`.
