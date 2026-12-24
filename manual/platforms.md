# Platforms

quickcfg runs on Linux, macOS and Windows. Prebuilt binaries are published for
x86_64 Linux, Apple silicon macOS and x86_64 Windows; on other platforms,
build from source with `cargo install quickcfg`.

## Linux

* The [`distro` fact](hierarchy.md#facts) is detected for Fedora (and other
  distributions with `/etc/redhat-release`), Debian (including Ubuntu and
  other derivatives with `/etc/debian_version`) and Gentoo.
* [`install`](systems.md#install) uses `apt` on Debian-based distributions and
  `dnf` on Fedora as the primary package manager, invoked through `sudo`.
  Gentoo is detected, but has no built-in package manager integration.
* [`path`](systems.md#path) writes `environment.d` and Plasma files, which
  take effect at the next login.
* The default configuration root is `~/.config/quickcfg` (or
  `$XDG_CONFIG_HOME/quickcfg`).

## macOS

* There is no `distro` fact and no built-in primary package manager: pass an
  explicit `provider` to `install`, such as `cargo` or `pip3`.
* `only-for` with `os = "unix"` matches macOS as well as Linux.
* [`path`](systems.md#path) does nothing on macOS.
* The default configuration root is
  `~/Library/Application Support/quickcfg`.

## Windows

* The shell install script does not support Windows: download the zip from the
  [releases page](https://github.com/udoprog/quickcfg/releases), or build from
  source with `cargo install quickcfg`.
* [`install`](systems.md#install) uses `winget` as the primary package
  manager, installing one package at a time. List packages by their exact
  identifier, such as `Git.Git`: what is installed is recognised by it, using
  `winget export`. If a source has terms you haven't accepted yet, run
  `winget list` once and accept them.
* [`download-and-run`](systems.md#download-and-run) saves downloads with an
  `.exe` extension, ignores `shell`, and runs programs marked `root` through
  an elevation prompt.
* [`path`](systems.md#path) sets the user `Path` in the registry, and tells
  running programs, so new processes see it without logging out.
* Creating symlinks ([`link`](systems.md#link),
  [`link-dir`](systems.md#link-dir)) may require Developer Mode or an
  administrator account, as Windows requires.
* The default configuration root is `%APPDATA%\quickcfg`.
