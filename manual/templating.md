# Templates

Templates let you share one config file across machines while filling in
per-machine values—such as your git email, username or a list of tools—from
the [hierarchy](hierarchy.md).

Enable templating on a [`copy-dir`](systems.md#copy-dir) system by setting
`templates`:

* `templates = true` (or `templates = "handlebars"`) renders every file as a
  [Handlebars](https://handlebarsjs.com/) template. Each file declares the
  keys it needs in a `quickcfg:` comment header.
* `templates = "jinja"` renders every file as a
  [Jinja template](#jinja-templates) using
  [minijinja](https://docs.rs/minijinja), looking up values directly with no
  header required.

Every template is checked and rendered while building the plan. If a template
has a syntax error or references a missing value, `qc --plan` and `qc` fail
before changing any files—even when the destination file looks up to date.

## The `quickcfg:` header

Handlebars templates (`templates = true` or `templates = "handlebars"`) declare
which values they read using a `quickcfg:` line somewhere in their first five
lines. Write it as a comment in the file's own syntax; only the text after
`quickcfg:` is parsed, up to the end of the line:

```text
# quickcfg: name, email, hobbies:array
[user]
    name = {{name}}
    email = {{email}}

# Hobbies:
{{#each hobbies}}
#   {{this}}
{{/each}}
```

In a language with only block comments, close the comment at the end of the same
line. A closing `*/`, `-->`, `--}}`, `#}` or `%>` is not taken as part of the
keys:

```text
/* quickcfg: font, theme.background */
```

The header is a comma-separated list of keys, each with an optional type
suffix:

* `name`: reads the first matching value for `name` in the hierarchy (fails if
  the key is missing).
* `hobbies:array`: collects every value for `hobbies` across the hierarchy as
  one list (empty if no file defines it).
* `HOME:env`: reads the environment variable `HOME` (fails if unset).

Dotted keys such as `git.email` are exposed under the same nested path in the
template: `{{git.email}}`.

Only keys listed in the header are passed to the template; a file without a
`quickcfg:` header is rendered with no variables at all. The header line
itself stays in the rendered output, which is why it should be written as a
comment.

## Rendering

Handlebars templates use default Handlebars behavior: an undefined variable
renders as empty text, and values are HTML-escaped (so `&` becomes `&amp;`).
Use triple braces when a value must be written literally: `{{{email}}}`.

Each rendered file receives the same permissions as its source template. It is
re-rendered when the template changes or when any of the values it uses
change; see [State and change detection](state.md). `qc --plan` displays the
rendered output as a diff against the file on disk.

## Jinja templates

A `copy-dir` with `templates = "jinja"` renders its files with
[minijinja](https://docs.rs/minijinja), which uses
[Jinja2](https://jinja.palletsprojects.com/en/stable/templates/) syntax. Jinja
templates need no header: values are looked up in the hierarchy on demand as
the template renders.

```text
[user]
    name = {{ name }}
    email = {{ git.email }}

# Hobbies:
{% for hobby in all.hobbies %}
#   {{ hobby }}
{% endfor %}
# Home: {{ env.HOME }}
```

* `{{ name }}`, `{{ git.email }}`: reads the first matching value in the
  hierarchy. Nested keys are searched across every layer, so `git.email` is
  still found even if an earlier file only sets `git.name`.
* `{{ all.hobbies }}`: collects every value for `hobbies` across the hierarchy
  as one list.
* `{{ env.HOME }}`, `{{ env["HOME"] }}`: reads the environment variable `HOME`.

A few details to keep in mind:

* **Reserved names:** `all` and `env` are reserved, so top-level hierarchy
  keys with those names cannot be accessed directly.
* **Strict lookups:** referencing a missing key (or a typo) is an error. Check
  optional keys with `{% if name is defined %}` or provide a fallback with
  `{{ name | default("none") }}`.
* **Dates:** a TOML date or time is a string, written as `2026-12-23`.
* **No HTML escaping:** values are written verbatim, without needing triple
  braces.
* **Whitespace:** the newline after a block tag such as `{% for %}` or
  `{% endif %}` is stripped so standalone tag lines don't leave blank lines
  behind, while the file's trailing newline is preserved.

Jinja templates are rendered on every run and written only when the result
differs from the file on disk; see [State and change detection](state.md).
