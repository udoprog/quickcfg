# State and change detection

quickcfg is fast on a second run because it does next to nothing: every
system works out what is already in place and plans units only for what
isn't. Some of that it can see on disk; the rest it remembers in the
configuration root.

## What `qc` remembers

`qc --paths` shows where both of these are. Keep them out of git (see
[Getting started](getting-started.md#your-configuration-repository)).

`.state.yml` holds:

* `last_update`: when something was last checked for updates, by name: `git`
  for the configuration repository ([Keeping up to date](updates.md)) and
  `git-sync/<id>` for each [`git-sync`](systems.md#git-sync).
* `once`: the ids of the [`download-and-run`](systems.md#download-and-run)
  systems which have run.
* `hashes`: a checksum of what was last applied, with when: one per rendered
  [template](templating.md) and one per [`install`](systems.md#install)
  system (by its id), of the package list it installed.

Timestamps are milliseconds since the Unix epoch. The file is only written
when something in it changed, and never by `qc --plan`.

`.state/` holds the programs [`download-and-run`](systems.md#download-and-run)
downloads.

If `.state.yml` can't be read, `qc` says so and asks whether to remove it
(`--non-interactive` answers yes) and starts over with an empty state.

## How each kind of change is detected

* **Files** ([`copy-dir`](systems.md#copy-dir)): a file is copied when the
  destination is missing or its modification time differs from the
  source's. After copying, `qc` gives the destination the source's
  modification time, so it is left alone until either of them changes. The
  contents aren't compared to decide this, which keeps a run cheap. When only
  the permissions differ, only they are synced.
* **Templates**: the same, except that the time compared is the newer of the
  template's and the newest hierarchy file's, so editing a hierarchy file
  brings every template up for checking. A template is then rendered and
  written, unless its checksum in `hashes` says this template was already
  rendered with these values for this destination; then only the timestamp
  and permissions are synced. That is why an edit made by hand to a rendered
  file isn't always overwritten: change the template or its values to have
  it rendered again.
* **Jinja templates** are rendered on every run and written when the result
  differs from the destination's contents; otherwise only permissions are
  synced. Neither timestamps nor `hashes` are used for them.
* **Directories** are created when missing.
* **Symlinks** ([`link`](systems.md#link), [`link-dir`](systems.md#link-dir),
  symlinks inside a `copy-dir`) are created when missing and left alone when
  they point where they should. One pointing elsewhere is an error, unless
  `--force` is given to point it at the new target.
* **Packages** ([`install`](systems.md#install)): when the package list is the
  same as the last successful install and that was less than
  `package_refresh` ago, nothing is asked of the package manager. Otherwise
  it lists the installed packages and installs what is missing.
* **Repositories** ([`git-sync`](systems.md#git-sync)) are checked once
  every `refresh`.
* **Downloads** ([`download`](systems.md#download)) happen while the target
  file doesn't exist.
* **Programs** ([`download-and-run`](systems.md#download-and-run)) run once
  per id.

A path which exists but is the wrong kind of thing (a directory where a file
should be, a file where a symlink should be) is an error; `qc` doesn't remove
anything to make room.

## Doing something again

* To run a `download-and-run` again, remove its id from `once` in
  `.state.yml`.
* To download a `download` again, delete the downloaded file.
* To have `install` ask the package manager right away, remove its entry from
  `hashes`, or wait for `package_refresh`.
* To check a repository for updates right away, remove its entry from
  `last_update`.

Removing `.state.yml` altogether does all of these at once.
