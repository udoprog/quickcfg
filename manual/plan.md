# Plans, diffs and the unit graph

Before changing anything on disk, `qc` builds a *plan*. Each system inspects
the filesystem and [state](state.md) and breaks its work into small
*units*—one unit per action, such as creating a directory, copying a file,
rendering a template, making a symlink, installing a batch of packages,
cloning a repository or removing a file `qc` wrote that no system writes any
more. Paths that already match the desired state produce no unit at all.

`qc` arranges these units into a dependency graph and groups them into
*stages* before running anything. `qc --plan` prints that plan without
executing it; `qc` runs the exact same plan.

## The graph

Each unit depends on whatever must finish before it:

* the unit that creates a file's parent directory, regardless of which system
  creates it;
* earlier steps within the same system (for example, making a downloaded
  program executable before running it);
* every unit of any system listed in `requires` (see
  [Configuration](configuration.md#fields-every-system-has)). Each system with
  an `id` gets a *system boundary* marker that finishes once all of its units
  complete, and any system requiring that id waits for that boundary.

A stage is a group of units whose dependencies were all satisfied by earlier
stages. Units in a stage run in parallel. Steps that may need terminal input
(such as a package manager prompting for your `sudo` password, or a downloaded
installer marked `interactive`) run in a stage of their own, one at a time,
after the ready parallel work finishes.

If a unit fails, any unit that depends on it is skipped. Everything else keeps
running, and `qc` exits with an error listing what failed.

## Looking at the plan

```bash
qc --plan
```

prints what would change, grouped by system, followed by the execution stages.
Systems are numbered from `#0` in the order they are configured, with those
inside an `only-for` or read by a `from-db` taking its place:

```text
system #0 dotfiles: copy directory from `home` to `qc://home` [id: dotfiles]
  ~ update      /home/john/.gitconfig (76 -> 77 bytes)
/home/john/.gitconfig
   1   [user]
   2       name = John Doe
   3   [core]
   4 -     editor = vim
   4 +     editor = nvim
  + create      /home/john/.config/nvim
  + create      /home/john/.config/nvim/init.vim (11 bytes, mode 644)
/home/john/.config/nvim/init.vim · new file
   1 + set number
system #1 link `qc://home/.vimrc` to `qc://home/.config/nvim/init.vim` (requires: dotfiles)
  > link        /home/john/.vimrc -> .config/nvim/init.vim

stages
├─ 1 parallel (2 unit(s))
│  ├─ #2 update /home/john/.gitconfig
│  └─ #4 create /home/john/.config/nvim
├─ 2 parallel (1 unit(s))
│  └─ #5 create /home/john/.config/nvim/init.vim <- #4
├─ 3 system boundary
│  └─ #8 system boundary: dotfiles: copy directory from `home` to `qc://home` <- #2, #4, #5
├─ 4 system boundary
│  └─ #7 system boundary: link `qc://home/.vimrc` to `qc://home/.config/nvim/init.vim` <- #8
└─ 5 parallel (1 unit(s))
   └─ #0 link /home/john/.vimrc <- #7

summary: 4 unit(s) in 5 stage(s); 2 create, 1 update, 1 link
```

Each path change is marked with what happens to it:

| Mark | Action        | Meaning                                                   |
|------|---------------|-----------------------------------------------------------|
| `+`  | `create`      | The path doesn't exist and is created.                    |
| `~`  | `update`      | The contents of an existing file change.                  |
| `.`  | `touch`       | The contents stay; timestamps and permissions are synced. |
| `%`  | `permissions` | Only the permissions change.                              |
| `>`  | `link`        | A symlink is created.                                     |
| `>`  | `relink`      | An existing symlink is pointed elsewhere.                 |
| `-`  | `remove`      | A path `qc` wrote, which no system writes any more.       |
| `=`  | `unchanged`   | A managed path that is already up to date.                |

Removals belong to no system, and are listed after the systems under
`removed`, each with what is removed as a diff (see [Removing what is no
longer written](state.md#removing-what-is-no-longer-written)):

```text
removed (written by qc, but no longer by any system)
  - remove      /home/john/.config/nvim/init.vim (11 bytes)
/home/john/.config/nvim/init.vim · removed
   1 - set number
  - remove      /home/john/.config/nvim
```

Units that don't modify a single path—such as installing packages or cloning a
repository—are marked `*` and described by action. Stages are labelled
`parallel`, `thread-local` (serial steps that run one at a time on the main
thread) or `system boundary`. In the stage tree, `<- #4` lists the unit ids
that must finish first. Any units that could never run because a dependency is
never provided are listed as unscheduled.

Text files show a content diff after the line which names them. In a terminal
a diff is cut after 40 lines, ending with how many more lines there are; pass
`--full-diff` to see all of it. When stdout is not a terminal, such as when it
is piped to a file, each diff is printed whole as a patch instead. Binary files
and files over 1 MiB are listed without a diff.

## Conflicts

A path is marked `! modified` when the plan would overwrite or remove a file or
symlink that was changed since `qc` wrote it, and `! untracked` when `qc` did not
write it and it differs from what `qc` would write. A warning after the plan
counts them:

```text
system #0 copy directory from `home` to `qc://home`
  ~ update      /home/john/.gitconfig (76 -> 77 bytes) ! modified (changed since qc wrote it)
/home/john/.gitconfig
   1   [user]
   2       name = John Doe
   3   [core]
   4 -     editor = emacs
   4 +     editor = nvim
...
summary: 1 unit(s) in 1 stage(s); 1 update
```

```text
!   warn 1 path(s) marked `!` would be overwritten or removed
Hint: a run stops before changing anything unless `--force` is given
```

A run checks the same before changing anything: with a conflict it prints
each path with a diff from what is there (`-`) to what `qc` would write
(`+`), applies nothing and exits with status 1. Take the change into your
configuration, or pass `--force` to overwrite or remove it anyway, which
warns about how many paths it overwrites. See [Files changed outside
qc](state.md#files-changed-outside-qc).

Every template is rendered while planning—including files that look up to
date—so `qc --plan` shows the rendered output as a diff and catches broken
templates before anything changes on disk.

Planning makes no changes: it skips repository update checks, writes no state,
and does not run package managers' install or list commands (so an `install`
system lists its full package list without checking which packages are already
installed). It reads the filesystem and the hierarchy the same way a normal
run does.

## Shared paths

Each file or symlink is written by one system. Systems that don't require each
other may run in the same stage, so if two of them write the same file, what
ends up there depends on which finishes last. Planning fails instead, listing
every shared path and the systems that write it, and changes nothing, even
with `--force`:

```text
✗  error 1 path(s) are written by more than one system, so what ends up there would depend on which runs last (change the configuration so that one system writes each)
shared paths (each path must be written by one system only)
  ! /home/john/.config/environment.d/00-paths.conf
      system #1 `dots` (copy-dir) from home/.config/environment.d/00-paths.conf
      system #2 (path)
```

Here a `copy-dir` of `home` holds an old copy of the file the `path` system
generates; removing it from `home` fixes the plan. The same goes for a system
writing below a file or symlink another system writes, such as copying files
into a directory that another system links. Directories are shared, so any
number of systems may write different files into one, and other systems may
write into a `git-sync` checkout. Systems that fail to plan are reported
beside the shared paths, so one run shows everything that is wrong.

## Machine-readable plans

`--plan-format` picks the output format and implies `--plan`:

* `text`: the human-readable view above, on stdout. Coloured on a terminal,
  and plain when piped or when `NO_COLOR` is set (see
  [Environment](cli.md#environment)). Warnings, such as about conflicts or
  units that can never be scheduled, go to stderr.
* `json`: the same data as a JSON document, containing `systems`, `stages`
  (with each unit's dependencies, path changes, sizes, modes, checksums and
  old/new contents; a removal's `new` is `null`), `unscheduled`, a `summary`
  count per action and
  `conflicts`, each with its `unit`, `path` and `reason` (`modified` or
  `untracked`).
* `dot`: the unit graph in [Graphviz](https://graphviz.org/) format, with one
  cluster per system coloured by action. Render it with
  `qc --plan-format dot | dot -Tsvg > plan.svg`.

## While it runs

A real run checks the plan for [conflicts](#conflicts), then executes the
same stages in order, each unit as a task of `apply`. Every unit gets a line
once it is over, marked `✓` when it went well, `✗` when it failed (with why)
and `○` when it was skipped because a unit it depends on failed, along with
how long it took. On a terminal, `qc` also shows the units which are running
and a progress bar of how many are over. When stderr is not a terminal—or with
`--non-interactive`—only the lines of units which are over are printed. The
run ends with a line counting how many units were ok, skipped and failed.

A program a unit runs, such as a package manager, is shown with what it
printed if the unit fails. It is given the terminal while it runs, so that it
can ask for a password.

Pass `--debug` to include quickcfg's detailed log output.
