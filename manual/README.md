# The quickcfg manual

quickcfg (`qc`) sets up and updates a machine from a single git repository.
That repository holds your config files, package lists, templates, and any
extra repositories you want cloned.

You describe what to apply in a `quickcfg.toml` file. Running `qc --plan`
previews every file change and diff without modifying the machine, and `qc`
applies only what needs updating, in parallel.

See it in action on the [site](https://udoprog.github.io/quickcfg/).

## Getting started

1. [Getting started](getting-started.md): install `qc`, create a small
   configuration repository, preview its plan and apply it.
2. [Keeping up to date](updates.md): how `qc` pulls updates to your
   configuration repository, and how to check for them when you open a shell.

## Concepts

* [Configuration](configuration.md): `quickcfg.toml`, the steps (`systems`) it
  runs, the fields they share and how paths are written.
* [The hierarchy and facts](hierarchy.md): TOML data files layered per
  machine, and the facts `qc` detects about the machine it runs on.
* [Templates](templating.md): sharing config files across machines while
  filling in per-machine values from the hierarchy.
* [Plans, diffs and the unit graph](plan.md): how `qc` turns systems into
  small units, runs them in parallel stages and previews diffs before anything
  changes.
* [State and change detection](state.md): what `qc` remembers between runs so
  unchanged files and packages are skipped.

## Reference

* [Systems](systems.md): every system type and all of its fields.
* [Command line](cli.md): every option `qc` takes.
* [Platforms](platforms.md): what differs between Linux, macOS and Windows.
