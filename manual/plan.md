# Plans, diffs and the unit graph

`qc` never applies a system directly. It first *plans* every system: each
inspects the filesystem and the [state](state.md) and turns into a set of
small *units*, each doing one thing to one path (create a directory, copy a
file, render a template, make a link, install a batch of packages, clone a
repository). Paths which are already as they should be get no unit at all.

The units form a dependency graph, and the graph is ordered into *stages*
before anything runs. `qc` applies exactly that plan, and `qc --plan` shows
it to you instead.

## The graph

A unit depends on whatever has to happen before it:

* the unit creating the directory a file goes in, whichever system creates it;
* the other units of the same system it builds on (a downloaded program is
  made executable before it runs);
* through `requires` (see [Configuration](configuration.md#fields-every-system-has)),
  every unit of the required systems. Each system with an `id` gets a
  *system boundary* unit that finishes after all of its units, and the units
  of a system which requires it wait for that boundary.

A stage is the set of units whose dependencies have all been met by earlier
stages. The units within a stage run in parallel, except those which may need
your attention (a package manager asking for your `sudo` password, a
downloaded installer marked `interactive`): they run in a stage of their own,
one at a time, after the parallel work which is ready has run.

If a unit fails, the units depending on it are skipped, everything else still
runs, and `qc` exits with an error listing what failed.

## Looking at the plan

```bash
qc --plan
```

prints what would change, per system, followed by the stages:

```text
system #0 link `home://.vimrc` to `home://.config/nvim/init.vim` (requires: dotfiles)
  > link        /home/john/.vimrc -> .config/nvim/init.vim
system #1 dotfiles: copy directory from `home` to `home://` [id: dotfiles]
  ~ update      /home/john/.gitconfig (76 -> 77 bytes)
      │ @@ -2,4 +2,4 @@
      │  [user]
      │      name = John Doe
      │  [core]
      │ -    editor = vim
      │ +    editor = nvim
  + create      /home/john/.config/nvim
  + create      /home/john/.config/nvim/init.vim (11 bytes, mode 644)
      │ @@ -0,0 +1 @@
      │ +set number

stages
├─ 1 parallel (2 unit(s))
│  ├─ #2 update /home/john/.gitconfig
│  └─ #4 create /home/john/.config/nvim
├─ 2 parallel (1 unit(s))
│  └─ #5 create /home/john/.config/nvim/init.vim <- #4
├─ 3 system boundary
│  └─ #8 system boundary: dotfiles: copy directory from `home` to `home://` <- #2, #4, #5
├─ 4 system boundary
│  └─ #7 system boundary: link `home://.vimrc` to `home://.config/nvim/init.vim` <- #8
└─ 5 parallel (1 unit(s))
   └─ #0 link /home/john/.vimrc <- #7

summary: 4 unit(s) in 5 stage(s); 2 create, 1 update, 1 link
```

Each change is marked with what happens to the path:

| Mark | Action        | Meaning                                                   |
|------|---------------|-----------------------------------------------------------|
| `+`  | `create`      | The path doesn't exist and is created.                    |
| `~`  | `update`      | The contents of an existing file change.                  |
| `.`  | `touch`       | The contents stay; timestamps and permissions are synced. |
| `%`  | `permissions` | Only the permissions change.                              |
| `>`  | `link`        | A symlink is created.                                     |
| `>`  | `relink`      | An existing symlink is pointed elsewhere (`--force`).     |
| `=`  | `unchanged`   | The paths a system manages which are already up to date.  |

Units which don't change a path, like installing packages or cloning a
repository, are marked `*` and listed by what they do. Stages are labelled
`parallel`, `thread-local` (one unit at a time) or `system boundary`. `<- #4` names the units a unit waits
for. Units which could never run, because something they need is never
provided, are listed as unscheduled.

Content diffs are shown for text files and cut off after 40 lines; pass
`--full-diff` to see them whole. Binary files and files over 1 MiB are listed
without a diff. Templates are rendered for the diff, so you see the file as it
would be written. Every template is rendered while planning, also those
which are up to date, so a broken template fails the plan (and the run)
before anything changes.

A plan changes nothing: it doesn't check for configuration updates, write
state or run package managers' install or list commands (an `install` lists
the packages it would install without checking which are already there). It
reads the filesystem and the hierarchy the same way a run does.

## Machine-readable plans

`--plan-format` picks the format, and implies `--plan`:

* `text`: the view above. It is coloured on a terminal, and plain when
  piped or when `NO_COLOR` is set.
* `json`: the same information as a JSON document: `systems`, `stages` (each
  with its units, their dependencies and the change to their path, with
  sizes, modes, checksums and old and new contents), `unscheduled` and a
  `summary` of how many paths each action touches.
* `dot`: the unit graph for [Graphviz](https://graphviz.org/), one cluster per
  system, coloured by action. Render it with
  `qc --plan-format dot | dot -Tsvg > plan.svg`.

## While it runs

A run shows the same stages as they happen. On a terminal it is a live view: a
progress bar over all units and a line for each unit running, replaced by
`done`, `failed` or `skipped` and how long it took. When the output isn't a
terminal, or with `--non-interactive`, the same lines are printed one after
another instead. Either way it ends with a summary: how many units ran,
failed and were skipped, how long each stage took and the slowest units.

`--debug` adds quickcfg's detailed log to the output.
