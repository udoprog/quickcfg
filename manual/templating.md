# Templates

A [`copy-dir`](systems.md#copy-dir) with `templates: true` treats every file
it copies as a [handlebars](https://handlebarsjs.com/) template, filled in
with values from the [hierarchy](hierarchy.md). With `templates: jinja` they
are [jinja templates](#jinja-templates) instead, which need no header.

Every template is rendered when the plan is built, so a template which fails
to render fails `qc --plan` and the run, even when its file is up to date.

## The `quickcfg:` header

A template says which hierarchy values it uses with a `quickcfg:` line among
its first five lines. Write it as a comment in the file's own syntax; only the
text after `quickcfg:` matters:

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

The header is a comma-separated list of keys, each optionally with a type:

* `name`: the first value for `name` in the hierarchy. A key missing from the
  hierarchy is an error.
* `hobbies:array`: every value for `hobbies` across the hierarchy, as one list
  (empty when there is none).
* `HOME:env`: the environment variable `HOME`. Unset is an error.

Keys can be dotted (`git.email`), and the value is then available under the
same nested name in the template: `{{git.email}}`.

Only the values the header names are available to the template; a template
without a header is rendered with no values at all. The header line itself is
kept in the output, which is why it should be a comment.

## Rendering

Templates are rendered with the default handlebars settings: a variable which
isn't there renders as nothing, and values are HTML-escaped, so `&` becomes
`&amp;`. Use triple braces for a value to be written as is: `{{{email}}}`.

The rendered file gets the permissions of the template. It is rendered again
when the template changes or when any of the values it uses change; see
[State and change detection](state.md). `qc --plan` shows the rendered result
as a diff against the file on disk.

## Jinja templates

A `copy-dir` with `templates: jinja` renders its files with
[minijinja](https://docs.rs/minijinja), which uses
[Jinja2](https://jinja.palletsprojects.com/en/stable/templates/) syntax. A
jinja template needs no header: values are looked up in the hierarchy as the
template uses them.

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

* `{{ name }}`, `{{ git.email }}`: the first value for the key in the
  hierarchy. Nested keys are looked up across every hierarchy file, so
  `git.email` is found even when an earlier file sets only `git.name`.
* `{{ all.hobbies }}`: every value for `hobbies` across the hierarchy, as one
  list.
* `{{ env.HOME }}`: the environment variable `HOME`.

The names `all` and `env` are taken, so top-level hierarchy keys with those
names can't be used. A value which isn't there is an error, including a typo
in a name; test for an optional one with `{% if name is defined %}` or give it
a fallback with `{{ name | default("none") }}`. Values are written as they
are, with no HTML escaping. The newline after a block tag such as
`{% for %}` or `{% endif %}` is dropped, so a tag on a line of its own leaves
no blank line behind; the file's trailing newline is kept.

A jinja template is rendered on every run and written when the result differs
from the file on disk; see [State and change detection](state.md).
