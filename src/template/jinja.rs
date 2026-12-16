//! Jinja templates, rendered with minijinja.
//!
//! The hierarchy is exposed lazily: `{{ git.email }}` takes the first value
//! in the hierarchy, `{{ all.hobbies }}` every value as one list and
//! `{{ env.HOME }}` an environment variable. Missing values are errors.
//!
//! Like Ansible, the newline after a block tag is dropped (`trim_blocks`), so
//! `{% for %}` on a line of its own doesn't leave blank lines behind.

use crate::environment::Environment;
use crate::error::{Message, Result};
use crate::hierarchy::{self, Data, Table};
use because::Context as _;
use minijinja::syntax::SyntaxConfig;
use minijinja::value::{Enumerator, Object, ObjectRepr, Serde, Value};
use minijinja::{AutoEscape, UndefinedBehavior};
use std::collections::BTreeMap;
use std::sync::Arc;

const ENV: &str = "env";
const ALL: &str = "all";

/// Render the jinja template `source`, named `name` in errors.
pub(crate) fn render(
    name: &str,
    source: &str,
    data: &Data,
    environment: impl Environment,
) -> Result<String> {
    let mut env = minijinja::Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_auto_escape_callback(|_| AutoEscape::None);
    env.set_syntax(
        SyntaxConfig::builder()
            .keep_trailing_newline(true)
            .trim_blocks(true)
            .build()
            .context(Message::ParsingJinja)?,
    );

    let template = env
        .template_from_named_str(name, source)
        .context(Message::ParsingJinja)?;

    // Environment variables are resolved up front, since the template only
    // sees owned values.
    let mut vars = BTreeMap::new();

    for var in template.undeclared_variables(true) {
        let Some(key) = var.strip_prefix("env.") else {
            continue;
        };

        if let Some(value) = environment.var(key)? {
            vars.insert(key.to_owned(), value);
        }
    }

    let root = Root {
        layers: data.layers().clone(),
        env: Value::from(vars),
    };

    template
        .render(Value::from_object(root))
        .context(Message::EvaluatingJinja)
}

/// Every value at `path`, one per layer that has it.
fn values<'a>(
    layers: &'a [Table],
    path: &'a [String],
) -> impl Iterator<Item = &'a hierarchy::Value> + 'a {
    layers.iter().filter_map(move |m| {
        let (last, steps) = path.split_last()?;
        let mut m = m;

        for step in steps {
            m = m.get(step.as_str())?.as_table()?;
        }

        m.get(last.as_str())
    })
}

fn child(path: &[String], key: &str) -> Vec<String> {
    let mut path = path.to_vec();
    path.push(key.to_owned());
    path
}

#[derive(Debug)]
struct Root {
    layers: Arc<[Table]>,
    env: Value,
}

impl Object for Root {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        match key.as_str()? {
            ENV => Some(self.env.clone()),
            ALL => Some(Value::from_object(All {
                layers: self.layers.clone(),
                path: Vec::new(),
            })),
            key => First::lookup(&self.layers, vec![key.to_owned()]),
        }
    }
}

/// The first value of every key below `path`.
#[derive(Debug)]
struct First {
    layers: Arc<[Table]>,
    path: Vec<String>,
}

impl First {
    fn lookup(layers: &Arc<[Table]>, path: Vec<String>) -> Option<Value> {
        let value = values(layers, &path).next()?;

        if value.is_table() {
            // Nested keys are looked up across every layer, not only the first
            // one which has this mapping.
            return Some(Value::from_object(First {
                layers: layers.clone(),
                path,
            }));
        }

        Some(Value::from(Serde(value)))
    }
}

impl Object for First {
    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        First::lookup(&self.layers, child(&self.path, key.as_str()?))
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        let mut keys = Vec::<Value>::new();

        for m in values(&self.layers, &self.path).filter_map(|v| v.as_table()) {
            for key in m.keys() {
                let key = Value::from(key);

                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }

        Enumerator::Values(keys)
    }
}

/// Every value of keys below `path`, as one list.
#[derive(Debug)]
struct All {
    layers: Arc<[Table]>,
    path: Vec<String>,
}

impl Object for All {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        let path = child(&self.path, key.as_str()?);
        if values(&self.layers, &path).next()?.is_table() {
            return Some(Value::from_object(All {
                layers: self.layers.clone(),
                path,
            }));
        }

        let mut all = Vec::new();

        for value in values(&self.layers, &path) {
            match value {
                hierarchy::Value::Array(seq) => {
                    all.extend(seq.iter().map(|v| Value::from(Serde(v))));
                }
                value => all.push(Value::from(Serde(value))),
            }
        }

        Some(Value::from(all))
    }
}

#[cfg(test)]
mod tests {
    use super::render;
    use crate::hierarchy::{Data, Table};
    use std::collections::HashMap;

    fn data(layers: &[&str]) -> Data {
        Data::new(
            None,
            layers.iter().map(|l| toml::from_str::<Table>(l).unwrap()),
        )
    }

    fn env() -> HashMap<String, String> {
        HashMap::from([("HOME".to_string(), "/home/me".to_string())])
    }

    #[test]
    fn renders_hierarchy() {
        let data = data(&[
            "hobbies = [\"a\"]\nsite = \"a & b\"\n\n[git]\nname = \"Me\"\n",
            "hobbies = [\"b\", \"c\"]\n\n[git]\nname = \"Other\"\nemail = \"me@example.com\"\n",
        ]);

        let out = render(
            "t",
            "{{ git.name }} <{{ git.email }}> {{ env.HOME }}\n\
             {% for h in all.hobbies %}{{ h }},{% endfor %} {{ site }}\n",
            &data,
            &env(),
        )
        .unwrap();

        assert_eq!(out, "Me <me@example.com> /home/me\na,b,c, a & b\n");
    }

    #[test]
    fn missing_values_are_errors() {
        let data = data(&["name = \"Me\"\n"]);

        for source in ["{{ nmae }}", "{{ env.NOPE }}", "{{ all.nope }}", "{% if %}"] {
            assert!(render("t", source, &data, &env()).is_err(), "{source}");
        }

        let error = render("t", "{{ nmae }}", &data, &env()).unwrap_err();
        let error = format!("{error:#}");
        assert!(
            error.starts_with("evaluating jinja template: undefined value"),
            "{error}"
        );

        let out = render(
            "t",
            "{{ nope | default('x') }}{% if nope is defined %}y{% endif %}\
             {% for h in all.nope | default([]) %}{{ h }}{% endfor %}",
            &data,
            &env(),
        )
        .unwrap();

        assert_eq!(out, "x");
    }
}
