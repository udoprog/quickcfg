# Configuration

`quickcfg.yml` sits at the root of your configuration repository. It has two
main sections—`hierarchy` for your YAML data files and `systems` for the steps
to apply—along with optional refresh intervals:

```yaml
git_refresh: 1d
package_refresh: 1h

hierarchy:
  - secrets.yml
  - db/{distro}.yml
  - db/common.yml

systems:
  - type: copy-dir
    id: dotfiles
    from: home
    to: qc://home
    templates: true
  - type: link
    requires: [dotfiles]
    path: qc://home/.vimrc
    link: qc://home/.config/nvim/init.vim
  - type: install
```

Unknown fields are rejected at load time, both at the top level and inside
every system, so a typo is caught instead of silently ignored.

## Fields

* `hierarchy` (required): the YAML data files to read, most specific first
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

```yaml
systems:
  - type: git-sync
    id: oh-my-zsh
    path: qc://home/.oh-my-zsh
    remote: https://github.com/ohmyzsh/ohmyzsh.git
  - type: copy-dir
    requires: [oh-my-zsh]
    from: zsh-custom
    to: qc://home/.oh-my-zsh/custom
```

Ids in `requires` that don't match any system are ignored.

Systems without a `requires` relationship can run in parallel, except where
they touch the same paths: a file is always written after its parent directory
is created, whichever system creates it. Two systems that try to do different
things to the same path (such as one copying a file where another creates a
symlink) are reported as an error. See [Plans, diffs and the unit
graph](plan.md) for how ordering works.

## Paths

Paths in `quickcfg.yml` (`from`, `to`, `path`, `link` and entries in
`hierarchy`) are relative to the configuration root, and can use three forms
of expansion:

* `qc://<what>/` at the start makes the path relative to one of your
  [directories](#directories) instead, such as `qc://config/nvim`.
* `{name}` expands to the [fact](hierarchy.md#facts) named `name`, such as
  `db/{distro}.yml`.
* `$NAME` expands to the environment variable `NAME` (uppercase letters and
  `_`), such as `db/users/$USER.yml`.

An empty `{}`, an unclosed `{`, or a `$` not followed by an uppercase variable
name makes the configuration fail to load.

Paths are never absolute: they always resolve inside the configuration root or
the directory named by `qc://<what>`, even if an expanded variable contains a
leading `/`.

If a fact or environment variable used in a path is unset, that path is
skipped: a hierarchy entry is ignored, and a system using it does nothing.
That is why `db/{distro}.yml` drops out cleanly on machines where no Linux
distribution is detected. The one exception is
[`download`](systems.md#download), which fails if its target path cannot be
resolved.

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
