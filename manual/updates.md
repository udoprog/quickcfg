# Automatically applying updates

If you want quickcfg to periodically check your git repositories for updates,
you can add the following to your `.zshrc` or `.bashrc`:

```bash
if command -v qc > /dev/null 2>&1; then
    qc --updates-only
    alias upd="qc"
fi
```

Every time you open a shell quickcfg will now check if your dotfiles are
up-to-date.

You control how frequently by setting the `git_refresh` option in
[`quickcfg.yml`](configuration.md):

```yaml
git_refresh: 3d
```
