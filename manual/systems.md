# Systems

A *system* is a single step in [`quickcfg.toml`](configuration.md)—such as
copying files, creating symlinks, installing packages or cloning a repository.
Each `[[systems]]` entry has a `type` naming one of the kinds below.

Every system also accepts `id` and `requires` (see [Fields every system
has](configuration.md#fields-every-system-has)), and all paths follow the
rules in [Paths](configuration.md#paths). Unknown fields are rejected when the
configuration loads.

| Type                                    | Does                                                  |
|-----------------------------------------|-------------------------------------------------------|
| [`copy-dir`](#copy-dir)                 | Copies a directory, optionally rendering templates.   |
| [`link-dir`](#link-dir)                 | Mirrors a directory as symlinks.                      |
| [`link`](#link)                         | Creates one symlink.                                  |
| [`git-sync`](#git-sync)                 | Clones a repository and keeps it up to date.          |
| [`install`](#install)                   | Installs packages listed in the hierarchy.            |
| [`download`](#download)                 | Downloads a file.                                     |
| [`download-and-run`](#download-and-run) | Downloads a program and runs it once.                 |
| [`path`](#path)                         | Adds the directories which exist to `PATH`.           |
| [`only-for`](#only-for)                 | Applies nested systems only on matching OSes.         |
| [`from-db`](#from-db)                   | Reads a list of systems from the hierarchy.           |

What a system writes is recorded, and removed again once no system writes it:
delete a file from a `copy-dir` source, or a system from the configuration,
and the next run removes what it wrote (see [Removing what is no longer
written](state.md#removing-what-is-no-longer-written)).

## `copy-dir`

Copies a directory recursively: creates subdirectories, copies files and
recreates symlinks.

```toml
[[systems]]
type = "copy-dir"
from = "home"
to = "qc://home"
templates = true
```

* `from` (required): the source directory to copy from.
* `to` (required): the destination directory to copy into.
* `templates` (default `false`): treat copied files as
  [templates](templating.md)—`true` (or `handlebars`) for Handlebars templates
  with a `quickcfg:` header, or `jinja` for [Jinja
  templates](templating.md#jinja-templates).

Hidden files are copied too. Files excluded by a `.gitignore` or `.ignore`
file are skipped, so build artifacts and editor swap files in your repository
stay behind. File permissions are copied along with the contents. See [State
and change detection](state.md#how-each-kind-of-change-is-detected) for when a
file is copied again.

## `link-dir`

Mirrors a directory as symlinks: creates matching subdirectories under `to`,
and creates a symlink in `to` for every file in `from`.

```toml
[[systems]]
type = "link-dir"
from = "config/nvim"
to = "qc://home/.config/nvim"
```

* `from` (required): the source directory whose files are linked.
* `to` (required): where to create the directories and symlinks.

Symlinks are created as relative paths, so they keep working if the
configuration root and your home directory move together. They are relative to
where `to` is on disk, so they also work if it is below a symlink, such as a
`~/.config` which is kept somewhere else. Unlike symlinking the whole directory
at once, mirroring files leaves room in `to` for local files that aren't in your
repository.

## `link`

Creates a single symlink.

```toml
[[systems]]
type = "link"
path = "qc://home/.vimrc"
link = "qc://home/.config/nvim/init.vim"
```

* `path` (required): where to create the symlink. Missing parent directories are
  created.
* `link` (required): what the symlink points to.

`link` uses the same path rules as any other path—relative to the
configuration root unless it starts with `qc://`. It is written into the
symlink relative to `path`'s parent directory, so the example above creates
`~/.vimrc -> .config/nvim/init.vim`. If that directory is below a symlink, it is
relative to where the directory is on disk.

An existing symlink which already leads to `link` is left alone, even if it is
written in another way, such as with an absolute path. One pointing elsewhere is
repointed if `qc` made it and it has not been changed since; otherwise `qc`
stops before changing anything unless `--force` is given (see [Files changed
outside qc](state.md#files-changed-outside-qc)). An existing regular file or
directory at `path` is always an error.

## `git-sync`

Clones a git repository and keeps it up to date.

```toml
[[systems]]
type = "git-sync"
id = "oh-my-zsh"
path = "qc://home/.oh-my-zsh"
remote = "https://github.com/ohmyzsh/ohmyzsh.git"
refresh = "1d"
```

* `id` (required): identifies the repository in [state](state.md).
* `path` (required): where to clone it.
* `remote` (required): the git URL to clone.
* `refresh` (default `1d`): how often to check for updates, as a
  [duration](configuration.md#fields).

If `path` doesn't exist, `qc` clones the repository there. Once `refresh` has
elapsed, it fetches from `origin` without prompting and updates the checkout
using the same fast-forward rules as the configuration repository (see
[Keeping up to date](updates.md)). With `--reset-repos` it does so whether or
not `refresh` has elapsed, and resets the checkout to the fetched commit,
discarding local commits and edits.

## `install`

Installs packages listed in the [hierarchy](hierarchy.md) that aren't
installed yet.

```toml
[[systems]]
type = "install"

[[systems]]
type = "install"
provider = "pip3"

[[systems]]
type = "install"
provider = "cargo"
```

```toml
# db/common.toml
packages = ["git", "zsh"]
"pip3::packages" = ["neovim"]
"cargo::packages" = ["ripgrep"]
```

* `provider`: the package manager to use. If omitted, `qc` uses the machine's
  primary package manager.
* `key` (default `packages`): the hierarchy key to read the package list from.
  When `provider` is set, the key is prefixed with the provider's name (`pip3`
  reads `pip3::packages`; `key = "tools"` with `provider = "pip3"` reads
  `pip3::tools`), except for `rust toolchains` and `rust components`, which
  always read `rust::toolchains` and `rust::components`.
* `id` (default: the provider's name): identifies the package list in
  [state](state.md). Give distinct `id` values if you declare two `install`
  systems with the same provider.

`install` uses the first matching list in the hierarchy (see [Looking values
up](hierarchy.md#looking-values-up)), so a distribution-specific file can
replace the common package list.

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
Fedora, and `winget` on Windows, provided its command is available.

If a machine has no primary package manager, an `install` without a `provider`
does nothing. Similarly, an `install` whose provider command isn't found does
nothing. In both cases, `qc` logs a warning if the package list is non-empty
and continues with the rest of the run. Naming an unknown provider is an
error.

`apt` and `dnf` run through `sudo`, so they may prompt for your password; they
run in a stage of their own, one at a time (see [Plans, diffs and the unit
graph](plan.md#the-graph)). During `qc --plan`, `qc` lists the entire package
list without querying the package manager for what is already installed.

## `download`

Downloads a file once.

```toml
[[systems]]
type = "download"
url = "https://raw.githubusercontent.com/junegunn/vim-plug/master/plug.vim"
path = "qc://home/.local/share/nvim/site/autoload/plug.vim"
```

* `url` (required): the URL to download.
* `path` (required): where to save it. Missing parent directories are created.

The file is downloaded only if `path` doesn't exist; delete it to download it
again. Nothing is saved at `path` unless the whole file was downloaded, so if
the server responds with an error or the connection is cut, `qc` tries again on
the next run. Unlike other systems, a `path` containing an unset [fact or environment
variable](configuration.md#paths) is an error.

## `download-and-run`

Downloads an installer or script and runs it once.

```toml
[[systems]]
type = "download-and-run"
id = "install-rust"
url = "https://sh.rustup.rs"
shell = true
args = ["-y", "--no-modify-path"]
```

* `url` (required): the URL to download.
* `id`: identifies the run in [state](state.md); each id runs once. Defaults
  to `name`, or to an id derived from the URL.
* `name`: the file name used to store the download in `.state/`. Defaults to
  `id`. On Windows, `.exe` is appended if missing.
* `args`: command-line arguments passed to the program. Arguments support
  [facts and environment variables](configuration.md#paths) just like paths.
* `shell` (default `false`): run the file through `/bin/sh`, for scripts that
  aren't directly executable. Ignored on Windows.
* `interactive` (default `false`): run in a stage of its own, one at a time,
  so the program can interact with the terminal without colliding with
  parallel output.
* `root` (default `false`): run with `sudo` (or an elevation prompt on
  Windows). Implies `interactive`.

The downloaded file is saved in `.state/` and marked executable. When it exits
successfully, its id is recorded in the state database so it won't run again (see
[Doing something again](state.md#doing-something-again)). If it fails, `qc`
will try again on the next run. A program which could not be downloaded in full
is neither saved nor run.

## `path`

Adds directories to your `PATH` for everything in your session, not just the
shells that read your shell profile. Only the directories which exist when
`qc` runs are added, in the order they are listed.

```toml
[[systems]]
type = "path"
paths = [
    "qc://bin",
    "qc://home/.cargo/bin",
    "/opt/tools/bin",
]
```

* `paths` (required): the directories to add. A path starting with `/`, or an
  absolute Windows path such as `C:\tools\bin`, is used as it is; others
  follow [Paths](configuration.md#paths).

`qc path add <dir>` adds a directory here and commits it (see [Adding
directories to PATH](cli.md#adding-directories-to-path)).

### On Linux

With `~/.local/bin` and `~/.cargo/bin` present, this writes two files:

```sh
# ~/.config/environment.d/00-paths.conf, read by systemd for the user session
PATH=$HOME/.local/bin:$HOME/.cargo/bin:$PATH
```

```sh
# ~/.config/plasma-workspace/env/00-paths.sh, read by Plasma at login
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
```

Directories inside your home directory are written as `$HOME/<path>`. A file
is only rewritten when its contents change, and neither file is written if
none of the directories exist. A directory containing `"`, `$`, `` ` ``, `\`,
`:` or a newline makes the system fail. The changes take effect at your next
login.

### On Windows

The directories go first, in order, in your user `Path` (the `Path` value
under `HKEY_CURRENT_USER\Environment`), ahead of the entries already there.
With `%USERPROFILE%\.local\bin` and `%USERPROFILE%\.cargo\bin` present and
`C:\mine` already in it, it becomes:

```text
%USERPROFILE%\.local\bin;%USERPROFILE%\.cargo\bin;C:\mine
```

Directories inside your home directory are written as `%USERPROFILE%\<path>`.
Your own entries are kept, and one which names the same directory as one of
the listed ones (ignoring case and a trailing `\`) is moved to its place in
the list rather than kept twice. quickcfg records the entries it added in its
state, and takes out again those it no longer adds: because the directory was
removed from `paths` or no longer exists. The value is only written when its
entries change, after which running programs are told, so that programs
started from then on, such as a new terminal, see it without logging out. A
directory containing `;`, `%`, `"` or a newline makes the system fail.

Keep to one `path` system, since each would take out the entries the other
added. Entries added by a `path` system which is removed from the
configuration altogether are left in place.

On macOS, this system does nothing.

## `only-for`

Applies a nested list of systems only on matching operating systems.

```toml
[[systems]]
type = "only-for"
os = "windows"

[[systems.systems]]
type = "download-and-run"
id = "install-rust"
name = "rustup-init.exe"
url = "https://win.rustup.rs/x86_64"
args = ["-y"]
```

* `os`: the target operating system, matching the
  [`os` fact](hierarchy.md#facts) (`linux`, `macos`, `windows`), or `unix` for
  both Linux and macOS. If omitted, the nested systems always apply.
* `systems` (required): the list of systems to apply, using the same format as
  top-level `systems`, written as `[[systems.systems]]` below the `only-for`
  entry. These may include nested `only-for` entries.

Systems inside `only-for` behave just as if they were written at the top
level; put `id` and `requires` on the inner systems themselves.

## `from-db`

Builds a list of systems of one type from entries in the hierarchy. This is
useful when different machines need different lists—such as cloning extra git
repositories only on certain machines.

```toml
[[systems]]
type = "from-db"
system = "git-sync"
key = "git-sync"
```

```toml
# db/common.toml
[[git-sync]]
id = "oh-my-zsh"
path = "qc://home/.oh-my-zsh"
remote = "https://github.com/ohmyzsh/ohmyzsh.git"

[[git-sync]]
id = "tpm"
path = "qc://home/.tmux/plugins/tpm"
remote = "https://github.com/tmux-plugins/tpm.git"
```

* `system` (required): the system type for each entry in the list.
* `key` (required): the hierarchy key containing the list. For compatibility
  with older configurations, if `key` is missing but a key matching `system`
  exists, `qc` uses that list and logs a warning.

Each entry accepts the same fields as the named system type, without `type`.
Entries are collected from every hierarchy file that defines the key (see
[Looking values up](hierarchy.md#looking-values-up)).

Entries behave just as if they were written in place of the `from-db` system,
so their `id` and `requires` work like those of any other system. The `id` and
`requires` of the `from-db` system itself stand for all of its entries: a
system requiring its `id` waits for every entry, and every entry waits for what
it requires.
