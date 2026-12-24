# State and change detection

Repeated runs of `qc` are fast because every system checks what is already in
place and only plans work for what needs updating. Some checks look directly
at the filesystem; the rest rely on state stored inside the configuration
root.

## What `qc` remembers

quickcfg keeps its state in the `.state/` directory inside the configuration
root. Run `qc --paths` to see its exact location, and keep it out of git (see
[Getting started](getting-started.md#your-configuration-repository)).

`.state/qc.db` is an [SQLite](https://sqlite.org) database with a table for
each kind of thing `qc` remembers:

* `last_update`: when each repository was last checked for updates—`git` for
  the configuration repository ([Keeping up to date](updates.md)) and
  `git-sync/<id>` for each [`git-sync`](systems.md#git-sync) system.
  `git-pulled` is when an update was last pulled into the configuration
  repository, and `git-applied` has the same time once it has been applied.
* `once`: the ids of [`download-and-run`](systems.md#download-and-run)
  systems that have already run.
* `hashes`: checksums of what was last applied, along with timestamps—one per
  rendered Handlebars [template](templating.md) and one per
  [`install`](systems.md#install) system (by id) covering the package list it
  installed.
* `files`: every file, symlink and directory `qc` has written with
  [`copy-dir`](systems.md#copy-dir) (templates included),
  [`link-dir`](systems.md#link-dir), [`link`](systems.md#link) and
  [`path`](systems.md#path), and every directory it creates.
  Each is stored by where it went, as a `qc://<what>/<path>`
  [path](configuration.md#directories) by the innermost of your directories it
  is in, or its absolute path if it is in none of them. Beside it are the
  absolute path it was written to, whether it is a file, symlink or directory,
  a SHA-256 checksum of a file's contents or a symlink's target, the system
  that wrote it (its number as `qc --plan` shows it, its `id` and its `type`)
  and the file it came from, relative to the configuration root when it is in
  there. A row is added or updated each time `qc` writes the path, and
  deleted once no system writes it any more (see [Removing what is no longer
  written](#removing-what-is-no-longer-written)). A path that is already up
  to date but has no row, such as every file `qc` wrote before it kept this
  record, is recorded as it is by the next run. So is one whose row has another
  checksum although the path is what the configuration writes, for example
  because you took an edit into the configuration, or because a run was killed
  after writing it. If the system writing an up to date path no longer matches
  its row, for example after `[[systems]]` entries were reordered, the next run
  updates the system and source in the row, unless the path was changed since
  `qc` wrote it. A directory which was only created to hold other paths follows
  the systems which write inside of it in the same way.

Timestamps are stored in milliseconds since the Unix epoch. One in the future,
stored while the clock was ahead, counts as if its interval has passed. The
database is created on the first run and only written when something in it
changes, never during `qc --plan`. What a run did is stored after each of its
[stages](plan.md), so the next run after one which was killed only repeats what
was running at that moment.

`.state/` also stores the executables downloaded by
[`download-and-run`](systems.md#download-and-run).

### Upgrading from `.state.yml`

Earlier versions of quickcfg kept the same state in a `.state.yml` file in the
configuration root. When `qc` finds one, it imports it into the database and
deletes it (`qc --plan` reads it without changing anything). If it cannot be
parsed, `qc` reports the error and asks whether to remove it
(`--non-interactive` answers yes).

## How each kind of change is detected

* **Files** ([`copy-dir`](systems.md#copy-dir)): copied when the destination
  is missing or its modification time differs from the source. After copying,
  `qc` sets the destination's modification time to match the source so it is
  skipped on future runs until either file changes. Contents aren't read to
  make this decision, which keeps runs cheap. Only a destination modified after
  its row was last updated is read, to correct a checksum which is out of date. If only permissions differ, only
  permissions are updated.
* **Handlebars templates** (`templates = true` or `templates = "handlebars"`):
  compared against the newer of the template's modification time and the
  newest hierarchy file's modification time, so editing any hierarchy file
  triggers a check. When re-checked, `qc` compares the template and its
  referenced values against the checksum in `hashes`. If the checksum still
  matches, only timestamps and permissions are synced—which is why a manual
  edit to a rendered file isn't overwritten until the template or its values
  change.
* **Jinja templates** (`templates = "jinja"`): rendered on every run and written
  when the output differs from the destination file's contents; otherwise only
  permissions are synced. Neither timestamps nor `hashes` are used.
* **Directories**: created when missing.
* **Symlinks** ([`link`](systems.md#link), [`link-dir`](systems.md#link-dir),
  and symlinks inside `copy-dir`): created when missing and left alone when
  they already point to the right target. For `link` and `link-dir` it does not
  matter how the target is written, only where it leads to. A symlink pointing
  elsewhere is repointed, once checked as below.
* **Packages** ([`install`](systems.md#install)): skipped if the package list
  matches the last successful install and that install happened less than
  `package_refresh` ago. Otherwise `qc` queries installed packages and
  installs anything missing.
* **Repositories** ([`git-sync`](systems.md#git-sync)): checked once per
  `refresh` interval.
* **Downloads** ([`download`](systems.md#download)): downloaded whenever the
  target file does not exist.
* **Programs** ([`download-and-run`](systems.md#download-and-run)): run once
  per id.

If a path already exists as the wrong kind of entry (for example, a directory
where a file should go, or a regular file where a symlink should go), `qc`
reports an error rather than deleting it.

## How files are written

`qc` writes a new file beside the one it replaces, named `.qc-<hash>.tmp`, and
moves it into place once it is complete. If the disk is full or `qc` is killed,
what was there stays as it was; a temporary file left behind is replaced the
next time the same file is written. Until it is complete, only you can read a
file whose permissions are copied from its source. A symlink is replaced in the
same way.

Since the result is a new file:

* **Contents, permissions and, for files which are copied as they are, the
  modification time** are those of the source. The files of the
  [`path`](systems.md#path) system, which have no source, keep the permissions
  they have.
* **Hard links** to the old file keep the old contents.
* **The owner** is the user who runs `qc`, even if the old file belonged to
  someone else. Its group is what a new file in that directory gets.
* **Extended attributes**, access control lists among them, are those of a new
  file. Any set on the old one are gone.

You need to be allowed to create files in the directory, not only to write to
the file. A file which is only readable, such as one copied from a source with
mode 444, is replaced like any other.

## Removing what is no longer written

A row in `files` whose path no system writes any more is undone at the
absolute path it was recorded at, and the row deleted. That happens when its
source was deleted, its system was dropped from the configuration, or its
`qc://` path now resolves somewhere else—for example after `XDG_CONFIG_HOME`
changed, in which case the file is removed from the old place and written to
the new one in the same run.

It also happens when a system is skipped because a fact, hierarchy variable or
environment variable in one of its [paths](configuration.md#paths) is unset.
Its unchanged files are removed, and the next run which has the variable writes
them back. A [`path`](systems.md#path) system only drops the directory which
uses the variable, and its files are removed if no directory is left to add.

A run with fewer environment variables than your shell, such as from a systemd
timer or cron, therefore removes these files. Set the variables for such runs,
or don't use environment variables in paths.

* **Files and symlinks** are removed, once checked like anything `qc`
  overwrites (see below): one that was changed since `qc` wrote it is a
  conflict, and `--force` removes it anyway.
* **Already gone:** the row is deleted. So it is when a directory above the path
  is now a file.
* **No longer the same file:** only the row is deleted when a directory above
  the path was replaced by a symlink, and the path now leads to the file it was
  copied from, into the configuration root, or through a symlink a system
  writes. A symlink above the path is otherwise followed, so files in a
  `~/.config` which is a symlink are removed like any other.
* **Directories** `qc` created are removed once everything in them is. One
  that still holds anything else is left where it is and its row deleted; it
  is yours from then on. A directory with anything a system writes inside of
  it stays.
* **Still written, under another `qc://` path** or by another name for the same
  file, through a symlink or in another case where that makes no difference: the
  file stays, and only the old row is deleted.

Nothing that `qc` did not record is removed, so neither is anything written
before the `files` table was kept or after `.state/qc.db` was deleted. A run
that fails to plan a system removes nothing, and a missing `quickcfg.toml` is
an error: to remove everything `qc` wrote, leave `systems = []` in it.
`qc --plan` lists the removals under `removed` (see [Looking at the
plan](plan.md#looking-at-the-plan)).

## Files changed outside qc

Before changing anything, `qc` checks every file and symlink it is about to
overwrite or remove against the `files` table:

* **Missing:** it is written.
* **Recorded, and still as `qc` wrote it** (same SHA-256 checksum): it is
  written.
* **Already what `qc` would write:** it is written, and recorded.
* **Recorded, but changed since** (edited by hand, or a symlink pointed
  elsewhere): a conflict.
* **Not recorded, and different from what `qc` would write:** a conflict.

With any conflict, `qc` prints each path with a diff from what is there to
what it would write, applies nothing and exits with status 1. Take the change
into your configuration (`qc edit <path>` opens its source), or run
`qc --force` to overwrite or remove it: the diffs are still printed. `qc --plan` marks
conflicts with `!` (see [Conflicts](plan.md#conflicts)).

A file that is not rewritten is not checked. A Handlebars template whose
template and values are unchanged is only touched, so an edit to its output
stays until they change, and is a conflict then.

To see whether what is recorded still matches what is on disk, run
[`qc verify`](cli.md#verifying).

## Doing something again

Entries are removed with the `sqlite3` command line tool, run from the
configuration root:

* To run a `download-and-run` program again, remove its id from `once`:
  `sqlite3 .state/qc.db "DELETE FROM once WHERE id = '<id>'"`.
* To download a `download` file again, delete the target file.
* To make `install` query the package manager immediately, remove its entry
  from `hashes` (or wait for `package_refresh`).
* To check a repository for updates immediately, remove its entry from
  `last_update`.

Deleting `.state/qc.db` resets all of these at once, and makes `qc` forget
which files it wrote, so they are no longer removed when no system writes
them.
