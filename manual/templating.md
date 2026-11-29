# Templating

Some systems treat files as templates, like
[`copy-dir`](systems.md#copy-dir) when the `templates` option is enabled. Any
file being copied is then treated as a [handlebars] template.

Any template file can make use of hierarchy data, by specifying their
dependencies using a `quickcfg:` tag at the top of the file, like this:

```text
# quickcfg: name, hobbies:array

Hi, my name is {{name}}

My hobbies are:
{{#each hobbies}}
- {{this}}
{{/each}}
```

This will load the `name` and `hobbies` variables out of the
[hierarchy](configuration.md#hierarchy). `hobbies` will be loaded as an array,
causing all values in the hierarchy for that value to be loaded.

[handlebars]: https://handlebarsjs.com/
