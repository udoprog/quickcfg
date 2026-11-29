# Templates

A [`copy-dir`](systems.md#copy-dir) with `templates: true` treats every file
it copies as a [handlebars](https://handlebarsjs.com/) template, filled in
with values from the [hierarchy](hierarchy.md).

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
