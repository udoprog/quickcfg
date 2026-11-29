# Getting started

**WARNING**: This project is currently in development. I've tried my best to
make all operations non-destructive, but beware of bugs!

To get started, you can have quickcfg clone the configuration for you in the
default location:

```bash
qc --init <git-url>
```

This will put the checked out configuration in the default config location for
your platform. For example:

* Windows - `%APPDATA%\quickcfg`
* Linux - `$HOME/.config/quickcfg`

To find out where the various quickcfg directories are, use:

```bash
qc --paths
```

## Features

**Zero dependencies**, All you need is the `quickcfg` binary and your
configuration repo.

**Blazingly fast**, multi-threaded and uses a simple dependency graph to
determine when things can run in parallel.

**Flexible but opinionated manifests**, There are a couple of powerful
primitives available (e.g. [`copy-dir`](systems.md#copy-dir)), which does _a
lot_ of work with very little configuration.

**Uses fast checksumming**, to reduce the amount of unnecessary work. Only
applies changes when it has to.
