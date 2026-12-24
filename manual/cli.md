# Command line

```text
qc [OPTIONS]
qc edit [--root <dir>] [<path>]
qc sync [--root <dir>]
qc path add [--root <dir>] [--os <os>] <dir>...
qc verify [--root <dir>] [--full-diff]
qc [OPTIONS] migrate [--dry-run]
```

With no options, `qc` checks your configuration repository for updates when
due and applies the configuration. Before changing anything it checks every
file it would overwrite, and stops if one was changed since `qc` wrote it (see
[Files changed outside qc](state.md#files-changed-outside-qc)). It exits with
status 1 if anything fails.

## Choosing a configuration

* `--root <dir>`: use `<dir>` as the configuration root instead of the
  default (see [Getting started](getting-started.md#set-up-a-machine)). A
  relative path is taken from the current directory.
* `--init <url>`: clone the repository at `<url>` into the configuration root
  and apply it right away. Cannot be combined with `--plan` (to preview before
  the first apply, clone the repository yourself or pass `--root <dir> --plan`).
* `--paths`: print the operating system, configuration root, configuration
  file path, state database and state directory, then exit.

## Editing the configuration

`qc edit` opens `quickcfg.toml` from the configuration root in your editor, and
exits with the editor's exit status. It does not check for updates, apply
anything or write state. Of the options below, use it with `--root`;
`--init`, `--paths`, `--self-update` and the planning options are rejected.

`qc edit <path>` edits what a file written by `qc` comes from, such as
`qc edit ~/.bashrc`. The file or template it was written from is opened
together with `quickcfg.toml`, both in one editor. Hierarchy files which a
template takes its values from are not opened.

Only `quickcfg.toml` is opened if there is no source to edit, as for the files
of a [`path`](systems.md#path) system and for directories, or if the source is
not a file in the configuration root. `qc` then prints which system wrote the
path.

The path is looked up in the [state database](state.md#what-qc-remembers), so
it is an error if `qc` has not written it. A file which was already up to date
before `qc` kept this record is recorded by the next run of `qc`. A symlink is looked up as itself
rather than as what it points to, and a file reached through a symlinked
directory is not found unless `qc` wrote it by that path.

The editor is taken from `VISUAL`, or else from `EDITOR`. It is an error if
neither is set. The value may include arguments, such as `code -w`, and is
split into words using shell quoting: quote a program path which contains
spaces. Nothing is expanded, so `~` and `$HOME` are passed through as written.
On Windows a backslash is an ordinary character, and a batch file must be
named with its extension (`code.cmd -w`).

If the configuration root is a git repository, the opened files which the
editor changed are committed together once the editor exits, with a message
such as `Edit home/.bashrc, quickcfg.toml`. Other changes in the repository are left
uncommitted, and so is a file which already had uncommitted changes before it
was opened, with a warning. Nothing is committed if the editor exits with an
error, which is how editors such as Vim (`:cq`) abandon an edit. Run
[`qc sync`](#synchronizing-the-configuration) to push the commits.

## Synchronizing the configuration

`qc sync` pulls new commits into the configuration root, rebasing your local
commits onto them, and pushes what you have committed. It refuses to run with
uncommitted changes and applies nothing. See [Synchronizing both
ways](updates.md#synchronizing-both-ways).

Of the options below, use it with `--root`, `--non-interactive` and `--debug`;
`--init`, `--paths`, `--self-update`, `--force`, `--reset-repos`,
`--updates-only` and the planning options are rejected.

## Adding directories to PATH

`qc path add <dir>...` adds directories to the [`path`](systems.md#path)
system in `quickcfg.toml` and commits that file alone, with a message such as
`Add ~/.cargo/bin to PATH`. Push the commit with `qc sync`, and run `qc` to
apply it.

```sh
qc path add ~/.cargo/bin ~/go/bin
qc path add --os windows ~/scoop/shims
```

* A directory is added to the first top-level `path` system, which is created
  at the end of `quickcfg.toml` if there is none.
* `--os <os>`, one of `linux`, `macos`, `windows` or `unix`, adds it to the
  first `path` system in the first top-level [`only-for`](systems.md#only-for)
  system for that operating system instead, creating either one if it is
  missing.
* A directory in your home directory is written as `qc://home/<path>`, and
  others as they are. A relative directory is taken from the current one, and a
  leading `~` is your home directory even if the shell left it alone.
* The directory does not have to exist: like every entry of a `path` system,
  it is only added to `PATH` where it exists when `qc` runs.
* A directory already listed in that system is skipped. If all of them are,
  nothing is written or committed.

The rest of `quickcfg.toml` is kept as it is, comments and formatting
included. It refuses to run if `quickcfg.toml` has uncommitted changes, and a
directory containing `$` or `{` is refused, since it would be read as a
[path](configuration.md#paths) template. A commit needs a git author, from
`user.name` and `user.email`.

Of the options below, use it with `--root`, `--non-interactive` and `--debug`;
`--init`, `--paths`, `--self-update`, `--force`, `--reset-repos`,
`--updates-only` and the planning options are rejected.

## Verifying

`qc verify` compares every path in the [`files`
table](state.md#what-qc-remembers) with what is on disk. It prints nothing and
exits with status 0 when all of them are as `qc` wrote them. Otherwise it
prints one line for each problem, with the `qc://` URI, the path and what is
wrong, and exits with status 1:

* `missing`: nothing is at the path.
* `contents changed`: the file's SHA-256 checksum differs.
* `link target changed`: the symlink points elsewhere.
* `no longer a file` (or `symlink`, or `directory`): something else is there.
* `moved`: the URI now resolves to another path, such as when
  `XDG_CONFIG_HOME` has changed. The recorded path is still the one compared.

A changed text file is followed by a diff from what is on disk (`-`) to what
its source renders now (`+`), which also includes any changes to the
configuration not yet applied. `qc` keeps only the checksum of what it wrote;
if that does not match the `+` side either, the output says that `qc` does not
know what it wrote. There is no diff if the two sides are the same, for binary
files or if the system which writes the file cannot be planned.

It does not check for updates, apply anything, write state or run package
managers. Of the options below, use it with `--root`, `--full-diff` and
`--debug`; `--init`, `--paths`, `--self-update`, `--force`, `--reset-repos`,
`--updates-only`, `--plan` and `--plan-format` are rejected.

## Planning

* `--plan` (or `--dry-run`): print what would change without modifying
  anything. See [Plans, diffs and the unit graph](plan.md).
* `--plan-format <format>`: print the plan as `text` (default), `json` or
  `dot`. Implies `--plan`.
* `--full-diff`: show content diffs in the plan, in conflicts and from
  `qc verify` in full, instead of cutting them after 40 lines in a terminal.
  It also shows every step and what the programs which are run print, as
  verbose output does. Diffs are never cut when stdout is not a terminal.

## Running

* `--updates-only`: only apply the configuration if the update check found
  new commits. Useful in a shell startup file; see [Keeping up to
  date](updates.md#checking-on-every-shell).
* `--non-interactive`: skip prompts by taking the default answer (yes) and
  print progress as plain lines instead of the live terminal view (see [While
  it runs](plan.md#while-it-runs)). External
  programs `qc` invokes, such as `sudo`, may still prompt for input.
* `--force`: overwrite files and symlinks that were changed since `qc` wrote
  them or that `qc` did not write, and remove ones no system writes any more
  even though they were changed, still printing their diffs (see [Files
  changed outside qc](state.md#files-changed-outside-qc)). It never touches
  local commits or edits in a repository. Combined with `--self-update`,
  reinstalls the latest release even when already up to date.
* `--reset-repos`: check the configuration repository and every
  [`git-sync`](systems.md#git-sync) checkout for updates, even if that isn't
  due, and reset those that are behind to the fetched commit, discarding their
  local commits and edits (see [Keeping up to
  date](updates.md#how-the-update-check-works)).
* `--debug`: enable detailed log output.
* `-h`, `--help`: print help.
* `-V`, `--version`: print the version.

## Updating qc

* `--self-update`: replace the running `qc` binary with the latest release on
  GitHub, then exit without applying any configuration. Shows whether `qc` is
  already up to date, the download as it goes, and which versions it updated
  between. Add `--plan` to
  check without installing, or `--force` to reinstall even when up to date.
  See [Keeping up to date](updates.md#updating-qc-itself).

## Converting to TOML

`qc` reads its configuration as TOML. A configuration root with
`quickcfg.yml` and no `quickcfg.toml`, or a `hierarchy` entry naming a `.yml`
or `.yaml` file, stops `qc` with an error pointing here. If the repository
was converted on another machine, run `qc sync` to pull the conversion
instead; it does not read the configuration, so it works before converting.

`qc migrate` converts a YAML configuration to TOML in the configuration root
(`--root` picks another one). It converts `quickcfg.yml` to `quickcfg.toml`,
and every file the `hierarchy` names to a `.toml` file beside it. A `{name}`
or `$NAME` in a hierarchy entry matches every file that exists in its place,
so `db/distro/{distro}.yml` converts the files for every distribution, not
just the one on this machine. The entries in `quickcfg.toml`'s `hierarchy`
are renamed from `.yml` to `.toml`.

Comments and key order are kept where TOML allows: TOML puts a table's plain
keys before its sub-tables, so those move ahead of nested mappings and lists
of mappings. Lists of mappings, such as `systems`, become arrays of tables
(`[[systems]]`), and the `systems` of an `only-for` become
`[[systems.systems]]`.

Some YAML has no TOML equivalent: null values (such as `key:` with nothing
after it, or `~`), lists mixing kinds of values (such as a string and a
number), keys that are not strings, tagged values, and a file whose top level
is not a mapping. `qc migrate` lists every such value with its file and key
path, and changes nothing until they are all fixed.

The conversion is all or nothing: every file is converted in memory first,
and only when all of them succeed are the `.toml` files written and the
`.yml` files removed. It does not convert `.state.yml`, templates or their
`# quickcfg:` headers, and does not commit anything: review the result with
`git diff` and commit it yourself.

Each `.toml` file gets the permissions of the file it replaces, so a
`secrets.yml` only you can read becomes a `secrets.toml` only you can read.

A `.gitignore` naming `secrets.yml` does not cover `secrets.toml`. `qc migrate`
does not edit `.gitignore`, but warns about each file git ignores whose new name
it does not, with the line to add. Add it before you commit, or the secrets are
committed with everything else. `--dry-run` gives the same warnings, so the
lines can be added before converting.

* `--dry-run`: print the files that would be written, each with the file it
  is converted from, without changing anything.

Without `--dry-run`, a note names each file as it is written, and any
comment that could not be kept is a warning.

## Environment

* `VISUAL`, `EDITOR`: the editor used by `qc edit`.
* `QC_COLOR`: `always`, `never` or `auto` (the default) for coloured output.
  Colour is decided for stdout and stderr on their own: on `auto` it is used
  for each that is a terminal, so a plan piped to a file has none while what
  `qc` shows on the terminal does.
* `NO_COLOR`: disables coloured output. `CLICOLOR_FORCE` or `FORCE_COLOR`
  turns it on even without a terminal.
* `HOME` and the platform's standard config directory variables determine
  where your home directory and default configuration root live.
