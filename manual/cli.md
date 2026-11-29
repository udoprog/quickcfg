# Command line

```text
qc [OPTIONS]
```

Without options, `qc` checks the configuration repository for updates when
they are due and applies the configuration. It exits with status 1 if
anything failed.

## Choosing a configuration

* `--root <dir>`: use `<dir>` as the configuration root, instead of the
  default (see [Getting started](getting-started.md#set-up-a-machine)).
* `--init <url>`: clone the repository at `<url>` into the configuration root
  first, then apply it. Can't be combined with `--plan`.
* `--paths`: print the operating system, the configuration root, and where the
  configuration file and the state are, then exit.

## Planning

* `--plan` (or `--dry-run`): print what would be done, without changing
  anything. See [Plans, diffs and the unit graph](plan.md).
* `--plan-format <format>`: print the plan as `text` (the default), `json` or
  `dot`. Implies `--plan`.
* `--full-diff`: show content diffs in the plan whole, rather than cut off
  after 40 lines.

## Running

* `--updates-only`: only apply the configuration if the update check found
  new commits. Meant for a shell's startup file; see [Keeping up to
  date](updates.md#checking-on-every-shell).
* `--non-interactive`: never ask anything, taking the default answer to every
  question (which is yes), and print progress as plain lines instead of the
  live view. Programs `qc` runs, like `sudo`, may still ask for input.
* `--force`: when updating a repository, reset it to the fetched commit,
  throwing away local changes; and point existing symlinks which point
  elsewhere at their new target.
* `--debug`: show detailed logging.
* `-h`, `--help`: print help.
* `-V`, `--version`: print the version.

## Updating qc

* `--self-update`: replace the running `qc` with the latest release on
  GitHub, then exit without applying any configuration. It prints whether
  `qc` is up to date or what it updated from and to. With `--plan` it only
  checks and reports whether a newer release is available; with `--force` it
  reinstalls the latest release even when up to date. See [Keeping up to
  date](updates.md#updating-qc-itself).

## Environment

* `NO_COLOR`: when set, output is never coloured. Colour is also left out when
  the output isn't a terminal; `CLICOLOR_FORCE` turns it back on.
* `HOME` and the platform's usual variables decide where your home directory
  and the default configuration root are.
