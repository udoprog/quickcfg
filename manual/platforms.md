# Platforms

quickcfg runs on Linux, macOS and Windows. Prebuilt binaries are published
for x86_64 Linux, Apple silicon macOS and x86_64 Windows; elsewhere, build it
with `cargo install quickcfg`.

## Linux

* The [`distro` fact](hierarchy.md#facts) is detected for Fedora (and other
  distributions with `/etc/redhat-release`), Debian (and Ubuntu, and others
  with `/etc/debian_version`) and Gentoo.
* [`install`](systems.md#install) uses `apt` on Debian-based systems and `dnf`
  on Fedora as the primary package manager, through `sudo`. Gentoo is
  detected but has no package manager integration.
* The default configuration root is `~/.config/quickcfg` (or
  `$XDG_CONFIG_HOME/quickcfg`).

## macOS

* There is no `distro` fact and no primary package manager: give `install`
  an explicit `provider` like `cargo` or `pip3`.
* `only-for` with `os: unix` applies on macOS as well as Linux.
* The default configuration root is
  `~/Library/Application Support/quickcfg`.

## Windows

* The install script doesn't support Windows: download the zip from the
  [releases](https://github.com/udoprog/quickcfg/releases), or use
  `cargo install quickcfg`.
* [`install`](systems.md#install) uses `winget` as the primary package
  manager, installing one package at a time.
* [`download-and-run`](systems.md#download-and-run) saves programs with an
  `.exe` extension, ignores `shell`, and runs programs marked `root` through
  an elevation prompt.
* Creating symlinks ([`link`](systems.md#link),
  [`link-dir`](systems.md#link-dir)) may need Developer Mode or an
  administrator account, as Windows requires.
* The default configuration root is `%APPDATA%\quickcfg`.
