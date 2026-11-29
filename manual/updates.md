# Keeping up to date

Before it applies anything, `qc` checks whether your configuration repository
has new commits, so a change you push from one machine reaches the others the
next time they run `qc`.

## How the update check works

The check runs on the first run and then whenever `git_refresh` has passed
since the last check (three days unless configured in
[`quickcfg.yml`](configuration.md)):

```yaml
git_refresh: 1d
```

It takes a [humantime](https://docs.rs/humantime) duration such as `12h`,
`1d` or `1week`. When the check is due, `qc`:

1. asks whether to check for updates (`--non-interactive` answers yes);
2. fetches the current branch from the `origin` remote;
3. if the fetched commit is ahead of your branch, fast-forwards the checkout
   to it. It never creates a merge commit: if your branch has commits that
   aren't on `origin`, it warns that the branch has diverged, leaves the
   checkout as it is and carries on. Local changes that would be overwritten
   make the run fail without touching anything. With `--force` it resets the
   checkout to the fetched commit instead, throwing away local commits and
   changes (`git reset --hard`).

Then it applies the configuration as usual. The time of the check is
recorded in `.state.yml` (see [State and change detection](state.md)), also
when there was nothing new. Declining the prompt skips the check without
recording it, so you are asked again next time. A plan (`--plan`) never checks
for updates.

The check needs the configuration root to be a git repository with an `origin`
remote; without one it warns and applies the local configuration. If no
working git is found the check is skipped with a warning.

quickcfg talks to git through libgit2, built in by default. Built with
`--no-default-features` it runs your `git` command instead.

## Updating qc itself

`qc` never updates itself on its own. To replace it with the newest release
on [GitHub](https://github.com/udoprog/quickcfg/releases), run:

```bash
qc --self-update
```

It compares the running version with the latest release, and if that is
newer downloads the archive for your platform and puts the new `qc` in place
of the running one. `qc --self-update --plan` only reports the running and
latest versions; `qc --self-update --force` reinstalls the latest release
even when you already have it.

It refuses to replace a `qc` installed by a package manager or installer
(under `/usr` but not `/usr/local`, or under `Program Files` on Windows):
update that one through whatever installed it. A `qc` built with
`cargo install` is replaced by the prebuilt release.

## Checking on every shell

`--updates-only` runs the check and applies the configuration only if it found
an update; otherwise it exits right away. That makes it cheap enough to put in
your `.zshrc` or `.bashrc`:

```bash
if command -v qc > /dev/null 2>&1; then
    qc --updates-only
    alias upd="qc"
fi
```

Every new shell now checks your dotfiles once `git_refresh` has passed, and
`upd` applies them on demand.

Repositories other than the configuration root are kept up to date the same
way by the [`git-sync`](systems.md#git-sync) system, each on its own
`refresh` interval.
