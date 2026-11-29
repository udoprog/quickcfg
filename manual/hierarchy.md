# The hierarchy and facts

The same repository usually configures several machines which mostly agree:
the same editor settings everywhere, but different packages on Fedora and
Debian, and a work email on the work laptop. quickcfg keeps those values in
the *hierarchy*, a list of YAML files layered on top of each other, and keeps
what you configure in `quickcfg.yml` and your templates the same everywhere.

## Hierarchy files

`hierarchy` in [`quickcfg.yml`](configuration.md) lists the files, most
specific first:

```yaml
hierarchy:
  - secrets.yml
  - db/{distro}.yml
  - db/common.yml
```

Each file holds a YAML mapping:

```yaml
# db/common.yml
name: John Doe
email: john@example.com
packages:
  - git
  - zsh
```

```yaml
# db/fedora.yml
packages:
  - git
  - zsh
  - dnf-plugins-core
```

The entries are [paths](configuration.md#paths) relative to the configuration
root. Files which don't exist are skipped, and so are entries naming a
[fact](#facts) this machine doesn't have, so `db/{distro}.yml` is simply left
out where no distribution is detected.

## Looking values up

Systems and templates look values up by key, in one of two ways:

* **The first match**: the value from the first file in the list which has
  the key. Earlier files override later ones, so on Fedora the file above
  gives `packages` from `db/fedora.yml`, and `email` from `db/common.yml`
  unless `secrets.yml` has one. [`install`](systems.md#install) reads its
  packages this way, and so do plain template variables.
* **Every match, as one list**: the values from every file which has the key,
  in order, with lists flattened into one. Template variables marked
  `:array` and the [`from-db`](systems.md#from-db) system read values this
  way.

Keys can reach into nested mappings with dots: `git.email` is `email` inside
`git`:

```yaml
git:
  email: john@example.com
```

A key can also contain other characters, like the `pip3::packages` keys the
[`install`](systems.md#install) system uses: `::` is just part of the name.

## Secrets

Keep values which must not be committed, like tokens and private email
addresses, in a file like `secrets.yml` which `.gitignore` excludes, and list
it first in `hierarchy`. It is then read like any other file on the machines
which have it, and skipped on those which don't.

## Facts

Facts are what `qc` detects about the machine it runs on. They fill in
`{name}` in [paths](configuration.md#paths), including the entries of
`hierarchy`.

* `os`: the operating system, as Rust names it: `linux`, `macos`, `windows`,
  `freebsd` and so on.
* `distro`: the Linux distribution, detected from release files:
  * `fedora` when `/etc/redhat-release` exists (Fedora, RHEL and
    derivatives),
  * `gentoo` when `/etc/gentoo-release` exists,
  * `debian` when `/etc/debian_version` exists (Debian, Ubuntu and
    derivatives).

  It is not set anywhere else, including macOS and Windows.

Facts are only used in paths and in the `args` of
[`download-and-run`](systems.md#download-and-run). Templates get their values
from the hierarchy (see [Templates](templating.md)).
