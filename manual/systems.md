# Systems

Each entry under `systems` in [`quickcfg.yml`](configuration.md) has a `type`
naming one of the systems below. Every system also takes `id` and `requires`
(see [Fields every system has](configuration.md#fields-every-system-has)),
and paths are written as described in [Paths](configuration.md#paths).
Unknown fields are an error.

| Type                                    | Does                                                  |
|-----------------------------------------|-------------------------------------------------------|
| [`copy-dir`](#copy-dir)                 | Copies a directory, optionally rendering templates.   |
| [`link-dir`](#link-dir)                 | Mirrors a directory as symlinks.                      |
| [`link`](#link)                         | Creates one symlink.                                  |
| [`git-sync`](#git-sync)                 | Clones a repository and keeps it up to date.          |
| [`install`](#install)                   | Installs packages listed in the hierarchy.            |
| [`download`](#download)                 | Downloads a file.                                     |
| [`download-and-run`](#download-and-run) | Downloads a program and runs it once.                 |
| [`only-for`](#only-for)                 | Applies other systems only on some operating systems. |
| [`from-db`](#from-db)                   | Reads a list of systems from the hierarchy.           |

## `copy-dir`

Copies a directory recursively: creates its directories, copies its files and
recreates its symlinks.

```yaml
type: copy-dir
from: home
to: home://
templates: true
```

* `from` (required): the directory to copy from.
* `to` (required): the directory to copy into.
* `templates` (default `false`): treat every file as a
  [template](templating.md): `true` (or `handlebars`) for handlebars
  templates, `jinja` for [jinja templates](templating.md#jinja-templates).

Hidden files are copied too. Files excluded by a `.gitignore` or `.ignore`
file are not, so build output and editor files in your repository stay
behind. Permissions are copied along with the contents. See [State and change
detection](state.md#how-each-kind-of-change-is-detected) for when a file is
copied again.

## `link-dir`

Mirrors a directory as symlinks: creates the same directories under `to`, and
for every file in `from` a symlink pointing at it.

```yaml
type: link-dir
from: config/nvim
to: home://.config/nvim
```

* `from` (required): the directory to link to.
* `to` (required): where to create the directories and symlinks.

The symlinks are relative, so they keep working if the configuration root and
your home directory move together. Unlike linking the directory itself, this
leaves room in `to` for files which aren't in the repository.

## `link`

Creates a single symlink.

```yaml
type: link
path: home://.vimrc
link: home://.config/nvim/init.vim
```

* `path` (required): where to create the symlink.
* `link` (required): what it points at.

`link` is a path like any other, relative to the configuration root unless it
starts with `home://`, and is written into the symlink relative to the
directory it is in: the example creates `~/.vimrc -> .config/nvim/init.vim`.

An existing symlink pointing elsewhere is an error unless `--force` is given,
and so is an existing file or directory at `path`.

## `git-sync`

Clones a git repository, and keeps it up to date.

```yaml
type: git-sync
id: oh-my-zsh
path: home://.oh-my-zsh
remote: https://github.com/ohmyzsh/ohmyzsh.git
refresh: 1d
```

* `id` (required): names the repository in the [state](state.md).
* `path` (required): where to clone it.
* `remote` (required): the URL to clone.
* `refresh` (default `1d`): how often to check it for updates, as a
  [duration](configuration.md#fields).

If `path` doesn't exist the repository is cloned there. Once `refresh` has
passed, it is fetched from `origin` and updated like the configuration
repository (see [Keeping up to date](updates.md)), with `--force` resetting
it to the fetched commit. If no working git is found, the system is skipped
with a warning.

## `install`

Installs the packages listed in the [hierarchy](hierarchy.md) which aren't
installed yet.

```yaml
systems:
  - type: install
  - type: install
    provider: pip3
  - type: install
    provider: cargo
```

```yaml
# db/common.yml
packages:
  - git
  - zsh
pip3::packages:
  - neovim
cargo::packages:
  - ripgrep
```

* `provider`: the package manager to use. Without one, the system's primary
  package manager is used.
* `key` (default `packages`): the hierarchy key to read the package list from.
  With a `provider` it is prefixed with the provider's name: `pip3` reads
  `pip3::packages`, and `key: tools` with `provider: pip3` reads
  `pip3::tools`.
* `id` (default: the provider's name): names the package list in the
  [state](state.md). Give two `install` systems with the same provider
  different ids.

The list is the first one found in the hierarchy (see [Looking values
up](hierarchy.md#looking-values-up)), so a distribution's file can replace the
common list.

| Provider          | Installs with                    | Hierarchy key            |
|-------------------|----------------------------------|--------------------------|
| `debian`          | `sudo apt install -y`            | `debian::<key>`          |
| `fedora`          | `sudo dnf install -y`            | `fedora::<key>`          |
| `winget`          | `winget install -e`              | `winget::<key>`          |
| `pip`             | `pip install --user`             | `pip::<key>`             |
| `pip3`            | `pip3 install --user`            | `pip3::<key>`            |
| `gem`             | `gem install --user-install`     | `gem::<key>`             |
| `cargo`           | `cargo install`                  | `cargo::<key>`           |
| `rust toolchains` | rustup                           | `rust::toolchains`       |
| `rust components` | rustup                           | `rust::components`       |

The primary package manager is `debian` on Debian and Ubuntu, `fedora` on
Fedora and `winget` on Windows, when its command is found. Where there is
none, an `install` without a `provider` does nothing. An `install` whose provider's
command isn't found does nothing either. In both cases a warning names the
missing package manager when the package list isn't empty, and the rest of the
run carries on. An unknown provider is an error.

`apt` and `dnf` run through `sudo`, so they may ask for your password; they run
in a stage of their own, one at a time (see [Plans, diffs and the unit
graph](plan.md#the-graph)). `qc --plan` lists the whole package list, without
asking the package manager which are already installed.

## `download`

Downloads a file, once.

```yaml
type: download
url: https://raw.githubusercontent.com/junegunn/vim-plug/master/plug.vim
path: home://.local/share/nvim/site/autoload/plug.vim
```

* `url` (required): what to download.
* `path` (required): where to save it. Missing parent directories are
  created.

The file is downloaded while `path` doesn't exist; delete it to download it
again. A `path` using a [fact or environment variable](configuration.md#paths)
which isn't set is an error.

## `download-and-run`

Downloads a program and runs it, once.

```yaml
type: download-and-run
id: install-rust
url: https://sh.rustup.rs
shell: true
args: ["-y", "--no-modify-path"]
```

* `url` (required): what to download.
* `id`: names the program in the [state](state.md); it runs once per id.
  Defaults to `name`, else to an id made from the URL.
* `name`: the file name to save the download as in `.state/`. Defaults to the
  id. On Windows, `.exe` is added if it's missing.
* `args`: arguments to run it with. They may use
  [facts and environment variables](configuration.md#paths) like paths do.
* `shell` (default `false`): run it with `/bin/sh`, for scripts which aren't
  executable on their own. Ignored on Windows.
* `interactive` (default `false`): it needs the terminal, so run it in a
  stage of its own, one at a time.
* `root` (default `false`): run it as root, with `sudo` (or an elevation
  prompt on Windows). This implies `interactive`.

The download is kept in `.state/` and made executable. When the program exits
successfully its id is recorded in `.state.yml`, and it is never run again
(see [Doing something again](state.md#doing-something-again)); when it fails
it runs again on the next run.

## `only-for`

Applies a list of systems only on some operating systems.

```yaml
type: only-for
os: windows
systems:
  - type: download-and-run
    id: install-rust
    name: rustup-init.exe
    url: https://win.rustup.rs/x86_64
    args: ["-y"]
```

* `os`: the operating system to apply them on, as the
  [`os` fact](hierarchy.md#facts) names it (`linux`, `macos`, `windows`), or
  `unix` for Linux and macOS. Without it, the systems always apply.
* `systems` (required): the systems to apply, written like the ones in
  `quickcfg.yml`. They can be `only-for` systems too.

The systems inside behave exactly as if they were listed at the top level:
give them `id` and `requires` themselves.

## `from-db`

Reads a list of systems of one type from the hierarchy, for lists which
differ between machines.

```yaml
type: from-db
system: git-sync
key: git-sync
```

```yaml
# db/common.yml
git-sync:
  - id: oh-my-zsh
    path: home://.oh-my-zsh
    remote: https://github.com/ohmyzsh/ohmyzsh.git
  - id: tpm
    path: home://.tmux/plugins/tpm
    remote: https://github.com/tmux-plugins/tpm.git
```

* `system` (required): the type of the systems in the list.
* `key` (required): the hierarchy key holding the list. For compatibility
  with older configurations, if `key` is not found but a key named like
  `system` is, that list is used and a warning is logged.

Each entry takes the fields of a `system` system, without `type`. The entries
are collected from every hierarchy file which has the key (see [Looking values
up](hierarchy.md#looking-values-up)).
