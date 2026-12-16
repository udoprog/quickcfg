# Keeping up to date

Before applying anything, `qc` can check whether your configuration repository
has new commits, so changes you push from one machine reach the others the
next time you run `qc`.

## How the update check works

The check runs on the first run and then whenever `git_refresh` has elapsed
since the last check (three days by default, configured in
[`quickcfg.yml`](configuration.md)):

```yaml
git_refresh: 1d
```

`git_refresh` accepts a [humantime](https://docs.rs/humantime) duration such
as `12h`, `1d` or `1week`. When a check is due, `qc`:

1. prompts whether to check for updates (`--non-interactive` answers yes);
2. fetches the current branch from the `origin` remote;
3. updates the checkout if `origin` has new commits:
   * **Clean fast-forward:** advances your branch to the fetched commit.
   * **Diverged branch:** never creates a merge commit—if your branch has
     local commits that aren't on `origin`, `qc` logs a warning, leaves the
     checkout untouched and continues applying.
   * **Uncommitted changes:** refuses to overwrite modified files, failing the
     run before changing anything.
   * **With `--force`:** resets the checkout hard to the fetched commit
     (`git reset --hard`), discarding local commits and edits.

After the check, `qc` applies the configuration as usual. The timestamp is
saved in the state database (see [State and change detection](state.md)), even when
nothing was new. Declining the prompt skips the check without recording a
timestamp, so you are asked again on the next run. `qc --plan` never checks
for updates.

The update check expects the configuration root to be a git repository with an
`origin` remote. Without one, `qc` logs a warning and applies the local
configuration. If no working git backend is available, the check is skipped
with a warning.

By default, quickcfg talks to git through [gitoxide](https://github.com/GitoxideLabs/gitoxide),
a git implementation built into `qc`. Only cloning or fetching from a local
path runs `git upload-pack`, and SSH remotes run `ssh`, from your `PATH`. When
compiled with `--no-default-features`, it runs the `git` command on your `PATH`
instead.

## Updating qc itself

`qc` never updates its own binary automatically. To replace it with the newest
release on [GitHub](https://github.com/udoprog/quickcfg/releases), run:

```bash
qc --self-update
```

It compares the running version with the latest release; if a newer one is
available, it downloads the archive for your platform and replaces the running
`qc` binary. Use `qc --self-update --plan` to check without installing, or
`qc --self-update --force` to reinstall the latest release even when you
already have it.

`--self-update` refuses to overwrite a `qc` installed by a system package
manager or installer (under `/usr` outside `/usr/local`, or under
`Program Files` on Windows)—update those through whatever installed them. A
`qc` built with `cargo install` is replaced by the prebuilt release.

## Checking on every shell

`--updates-only` runs the update check and applies the configuration only if
it found new commits; otherwise it exits immediately. That makes it fast
enough to run in `.zshrc` or `.bashrc`:

```bash
if command -v qc > /dev/null 2>&1; then
    qc --updates-only
    alias upd="qc"
fi
```

Every new shell checks your dotfiles once `git_refresh` has passed, and `upd`
applies them on demand.

Other git repositories you manage alongside your dotfiles are updated the same
way by the [`git-sync`](systems.md#git-sync) system, each on its own
`refresh` interval.
