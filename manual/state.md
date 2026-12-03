# State and change detection

Repeated runs of `qc` are fast because every system checks what is already in
place and only plans work for what needs updating. Some checks look directly
at the filesystem; the rest rely on state stored inside the configuration
root.

## What `qc` remembers

quickcfg keeps its state in two places inside the configuration root: a
`.state.yml` file and a `.state/` directory. Run `qc --paths` to see their
exact locations, and keep both out of git (see [Getting
started](getting-started.md#your-configuration-repository)).

`.state.yml` records:

* `last_update`: when each repository was last checked for updates—`git` for
  the configuration repository ([Keeping up to date](updates.md)) and
  `git-sync/<id>` for each [`git-sync`](systems.md#git-sync) system.
* `once`: the ids of [`download-and-run`](systems.md#download-and-run)
  systems that have already run.
* `hashes`: checksums of what was last applied, along with timestamps—one per
  rendered Handlebars [template](templating.md) and one per
  [`install`](systems.md#install) system (by id) covering the package list it
  installed.

Timestamps are stored in milliseconds since the Unix epoch. `.state.yml` is
only written when something in it changes, and never during `qc --plan`.

`.state/` stores the executables downloaded by
[`download-and-run`](systems.md#download-and-run).

If `.state.yml` cannot be parsed, `qc` reports the error, asks whether to
remove it (`--non-interactive` answers yes), and starts over with an empty
state.

## How each kind of change is detected

* **Files** ([`copy-dir`](systems.md#copy-dir)): copied when the destination
  is missing or its modification time differs from the source. After copying,
  `qc` sets the destination's modification time to match the source so it is
  skipped on future runs until either file changes. Contents aren't read to
  make this decision, which keeps runs cheap. If only permissions differ, only
  permissions are updated.
* **Handlebars templates** (`templates: true` or `templates: handlebars`):
  compared against the newer of the template's modification time and the
  newest hierarchy file's modification time, so editing any hierarchy file
  triggers a check. When re-checked, `qc` compares the template and its
  referenced values against the checksum in `hashes`. If the checksum still
  matches, only timestamps and permissions are synced—which is why a manual
  edit to a rendered file isn't overwritten until the template or its values
  change.
* **Jinja templates** (`templates: jinja`): rendered on every run and written
  when the output differs from the destination file's contents; otherwise only
  permissions are synced. Neither timestamps nor `hashes` are used.
* **Directories**: created when missing.
* **Symlinks** ([`link`](systems.md#link), [`link-dir`](systems.md#link-dir),
  and symlinks inside `copy-dir`): created when missing and left alone when
  they already point to the right target. A symlink pointing elsewhere is an
  error unless `--force` is passed to repoint it.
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

## Doing something again

* To run a `download-and-run` program again, remove its id from `once` in
  `.state.yml`.
* To download a `download` file again, delete the target file.
* To make `install` query the package manager immediately, remove its entry
  from `hashes` (or wait for `package_refresh`).
* To check a repository for updates immediately, remove its entry from
  `last_update`.

Deleting `.state.yml` resets all of these at once.
