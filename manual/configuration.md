# Configuration

`quickcfg.yml` sits at the root of your configuration repository and
describes everything `qc` applies:

```yaml
git_refresh: 1d
package_refresh: 1h

hierarchy:
  - secrets.yml
  - db/common.yml
  - db/{distro}.yml

systems:
  - type: copy-dir
    id: dotfiles
    from: home
    to: home://
    templates: true
  - type: link
    requires: [dotfiles]
    path: home://.vimrc
    link: home://.config/nvim/init.vim
  - type: install
```

Unknown fields are an error, here and in every system, so a typo is reported
rather than ignored.

## Fields

* `hierarchy` (required): the data files to read, in order of priority. Each
  entry is a [path](#paths) relative to the configuration root and may use
  facts like `{distro}`; files which don't exist are skipped. See [The
  hierarchy and facts](hierarchy.md).
* `systems` (required): what to apply, each an entry with a `type`. See
  [Systems](systems.md) for every type.
* `git_refresh` (default `3d`): how often to check the configuration
  repository for updates. See [Keeping up to date](updates.md).
* `package_refresh` (default `1h`): how long an unchanged package list counts
  as installed before [`install`](systems.md#install) asks the package
  manager again. See [State and change detection](state.md).

Durations are written the way [humantime](https://docs.rs/humantime) reads
them: `30m`, `12h`, `1d`, `2weeks`.

## Fields every system has

Besides its own fields, every system takes:

* `id`: a name for the system, which other systems can `require`. Some
  systems also use it to remember what they have done (see each system).
* `requires`: a list of system ids which must have finished, successfully,
  before anything in this system runs.

```yaml
systems:
  - type: git-sync
    id: oh-my-zsh
    path: home://.oh-my-zsh
    remote: https://github.com/ohmyzsh/ohmyzsh.git
  - type: copy-dir
    requires: [oh-my-zsh]
    from: zsh-custom
    to: home://.oh-my-zsh/custom
```

Ids that name no system are ignored. Systems without a `requires` run in no
particular order, except where they touch the same paths: a file is always
written after the directory it goes in is created, whichever system creates
it. Two systems which do different things to the same path (one copying a
file where another links it) are an error. [Plans, diffs and the unit
graph](plan.md) shows how this ordering works.

## Paths

Paths in `quickcfg.yml` (`from`, `to`, `path`, `link` and the entries of
`hierarchy`) are relative to the configuration root, and can use:

* `home://` at the start, to be relative to your home directory instead:
  `home://.config/nvim`.
* `{name}`, replaced with the [fact](hierarchy.md#facts) `name`:
  `db/{distro}.yml`.
* `$NAME`, replaced with the environment variable `NAME` (upper case letters
  and `_`): `db/users/$USER.yml`.

An empty `{}`, a missing `}`, or a `$` not followed by such a name makes the
configuration fail to load.

Paths can't be absolute: they always land under the configuration root or
your home directory, even when a variable holds an absolute path.

If a fact or environment variable used in a path is not set, the path is
skipped: a hierarchy file is not read, and a system using it does nothing.
That is how `db/{distro}.yml` drops out on a system whose distribution isn't
detected. (The exception is [`download`](systems.md#download), which fails.)
