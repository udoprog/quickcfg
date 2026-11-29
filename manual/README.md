# The quickcfg manual

quickcfg (`qc`) brings a machine in line with a configuration kept in a git
repository: the files in your home directory, the packages you want installed,
the repositories you want checked out. You describe the end state in
`quickcfg.yml`, `qc --plan` shows you exactly what it would change, and `qc`
applies it, in parallel, touching only what has changed.

![qc applying a configuration](../gfx/example1.gif)

## Getting started

1. [Getting started](getting-started.md): install `qc`, set up a
   configuration repository and apply it for the first time.
2. [Keeping up to date](updates.md): how `qc` pulls changes to your
   configuration, and checking for them every time you open a shell.

## Concepts

* [Configuration](configuration.md): `quickcfg.yml`, the fields every system
  shares and how paths are written.
* [The hierarchy and facts](hierarchy.md): data files layered per machine,
  and the facts `qc` detects about the system it runs on.
* [Templates](templating.md): files filled in from the hierarchy.
* [Plans, diffs and the unit graph](plan.md): how `qc` turns systems into a
  graph of small units, and how to inspect it before anything changes.
* [State and change detection](state.md): what `qc` remembers between runs,
  and how it decides what needs doing.

## Reference

* [Systems](systems.md): every system type and all of its fields.
* [Command line](cli.md): every option `qc` takes.
* [Platforms](platforms.md): what differs between Linux, macOS and Windows.
