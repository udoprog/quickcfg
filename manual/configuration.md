# Configuration

Create a repository with a `quickcfg.yml` in its root:

```yaml
git_refresh: 1d

hierarchy:
  - secrets.yml
  - db/common.yml
  - db/{distro}.yml

systems:
  # System to ensure that a set of packages are installed.
  - type: install
```

You also want to add a `.gitignore` file that looks like this:

```gitignore
/secrets.yml
/.state.yml
/.state
```

Then populate `secrets.yml` with your secret information - this you **DO NOT**
check into git. Any variables you put in here can be used in future templates
since they are part of the hierarchy.

The [hierarchy](#hierarchy) specifies a set of files that should be looked for.
These can use variables like `{distro}`, which will be expanded based on the
facts known of the system you are running on.

You can use my [dotfiles](https://github.com/udoprog/dotfiles) repository as
inspiration.

The [systems](systems.md) page details all the systems which are available.

## Hierarchy

The hierarchy is a collection of files which contain data.

Some systems query the hierarchy for information, like the `key` setting in
[`install`](systems.md#install). This then determines which packages should be
installed.

Hierarchy variables can also be made available in
[templates](templating.md) by adding a `quickcfg:` tag at the top of the
template.
