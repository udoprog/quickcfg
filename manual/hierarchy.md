# The hierarchy and facts

One repository often configures several machines that are mostly the same,
with a few differences: the same editor settings everywhere, different
packages on Fedora and Debian, and a separate email address on a work laptop.

quickcfg stores those per-machine values in the *hierarchy*—an ordered list of
TOML files layered on top of each other. Your `quickcfg.toml` and templates
stay the same on every machine and read whichever values apply there.

## Hierarchy files

`hierarchy` in [`quickcfg.toml`](configuration.md) lists the data files from
most specific to most general:

```toml
hierarchy = [
    "secrets.toml",
    "db/{distro}.toml",
    "db/common.toml",
]
```

Each file holds TOML keys and values:

```toml
# db/common.toml
name = "John Doe"
email = "john@example.com"
packages = ["git", "zsh"]
```

```toml
# db/fedora.toml
packages = ["git", "zsh", "dnf-plugins-core"]
```

Each entry is a [path](configuration.md#paths) relative to the configuration
root. Files that don't exist are skipped, and entries referencing a
[fact](#facts) this machine doesn't have are skipped too—so `db/{distro}.toml`
is simply ignored where no Linux distribution is detected.

## Looking values up

Systems and templates look up keys in the hierarchy in one of two ways:

* **First match:** returns the value from the first file in the list that
  defines the key. Earlier files override later ones, so on Fedora the example
  above gets `packages` from `db/fedora.toml` and `email` from `db/common.toml`
  (unless `secrets.toml` sets one). [`install`](systems.md#install) and plain
  template variables work this way.
* **Every match, as one list:** collects values from every file that defines
  the key, in order, flattening lists into one. Multi-value template lookups
  (`:array` in Handlebars, `all.<key>` in Jinja) and the
  [`from-db`](systems.md#from-db) system work this way.

Dotted keys reach into nested tables. For example, `git.email` reads `email`
inside `git`:

```toml
[git]
email = "john@example.com"
```

Key names can also contain other characters, such as the `pip3::packages` keys
used by [`install`](systems.md#install): `::` is just part of the key name,
which TOML needs quoted (`"pip3::packages" = ["httpie"]`).

## Secrets

Keep values that must not be committed—such as API tokens or private email
addresses—in a git-ignored file like `secrets.toml`, and list it first in
`hierarchy`. Machines that have the file read its values first; machines
without it skip it.

## Facts

Facts are small pieces of information `qc` detects about the machine it runs
on. They fill in `{name}` placeholders in [paths](configuration.md#paths),
including entries in `hierarchy`.

* `os`: the operating system, using Rust's platform names (`linux`, `macos`,
  `windows`, `freebsd`, and so on).
* `distro`: the Linux distribution, detected from release files:
  * `fedora` when `/etc/redhat-release` exists (Fedora, RHEL and
    derivatives),
  * `gentoo` when `/etc/gentoo-release` exists,
  * `debian` when `/etc/debian_version` exists (Debian, Ubuntu and
    derivatives).

  `distro` is not set on other systems, including macOS and Windows.

Facts are only available in paths and in the `args` of
[`download-and-run`](systems.md#download-and-run). Templates get their values
from the hierarchy (see [Templates](templating.md)).
