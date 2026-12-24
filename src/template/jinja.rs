//! Jinja templates, rendered with minijinja.
//!
//! The hierarchy is exposed lazily: `{{ git.email }}` takes the first value
//! in the hierarchy, `{{ all.hobbies }}` every value as one list and
//! `{{ env.HOME }}` an environment variable. Missing values are errors.
//!
//! Like Ansible, the newline after a block tag is dropped (`trim_blocks`), so
//! `{% for %}` on a line of its own doesn't leave blank lines behind.

use crate::environment::{Environment, Shared};
use crate::error::{Message, Result};
use crate::hierarchy::{self, Data, Table};
use because::Context as _;
use minijinja::syntax::SyntaxConfig;
use minijinja::value::{Enumerator, Object, ObjectRepr, Value};
use minijinja::{AutoEscape, ErrorKind, UndefinedBehavior};
use std::collections::BTreeMap;
use std::fmt;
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

    let root = Root {
        layers: data.layers().clone(),
        env: Value::from_object(Env(environment.to_shared())),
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

/// Convert a value by hand, since dates serialize as a table private to `toml`.
fn convert(value: &hierarchy::Value) -> Value {
    match value {
        hierarchy::Value::String(s) => Value::from(s),
        hierarchy::Value::Integer(n) => Value::from(*n),
        hierarchy::Value::Float(f) => Value::from(*f),
        hierarchy::Value::Boolean(b) => Value::from(*b),
        hierarchy::Value::Datetime(d) => Value::from(d.to_string()),
        hierarchy::Value::Array(values) => values.iter().map(convert).collect(),
        hierarchy::Value::Table(table) => Value::from(
            table
                .iter()
                .map(|(key, value)| (key.clone(), convert(value)))
                .collect::<BTreeMap<_, _>>(),
        ),
    }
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

/// Environment variables, looked up when they are asked for.
struct Env(Shared);

impl fmt::Debug for Env {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(ENV)
    }
}

impl Object for Env {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        match (self.0)(key.as_str()?) {
            Ok(value) => value.map(Value::from),
            // An invalid value fails the template where it is looked up.
            Err(error) => Some(Value::from(
                minijinja::Error::new(ErrorKind::InvalidOperation, "bad environment variable")
                    .with_source(error),
            )),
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

        Some(convert(value))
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
                    all.extend(seq.iter().map(convert));
                }
                value => all.push(convert(value)),
            }
        }

        Some(Value::from(all))
    }
}

#[cfg(test)]
mod tests {
    use super::render;
    use crate::environment::{Environment, Shared};
    use crate::error::{Message, Result};
    use crate::hierarchy::{Data, Table};
    use std::collections::HashMap;
    use std::sync::Arc;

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
    fn dates_are_strings() {
        let data = data(&[
            "when = 2026-12-23\nat = 2026-12-23T10:00:00Z\ndays = [2026-12-24]\n\
             [[events]]\non = 2026-12-25\n",
        ]);

        let out = render(
            "t",
            "{{ when }} {{ at }} {{ days[0] }} {{ all.days[0] }} {{ all.when[0] }} \
             {{ events[0].on }}",
            &data,
            &env(),
        )
        .unwrap();

        assert_eq!(
            out,
            "2026-12-23 2026-12-23T10:00:00Z 2026-12-24 2026-12-24 2026-12-23 2026-12-25"
        );
    }

    #[test]
    fn values_keep_their_types() {
        let data = data(&["n = 1\nf = 1.5\nyes = true\nseq = [[1, 2], [\"a\"]]\n"]);

        let out = render(
            "t",
            "{{ n + 1 }} {{ f + 1 }} {% if yes %}y{% endif %} {{ seq }}",
            &data,
            &env(),
        )
        .unwrap();

        assert_eq!(out, "2 2.5 y [[1, 2], ['a']]");
    }

    #[test]
    fn environment_is_looked_up_on_demand() {
        let data = data(&["key = \"HOME\"\n"]);

        for source in [
            "{{ env.HOME }}",
            "{{ env[\"HOME\"] }}",
            "{{ env[key] }}",
            "{% set e = env %}{{ e.HOME }}",
        ] {
            let out = render("t", source, &data, &env()).unwrap();
            assert_eq!(out, "/home/me", "{source}");
        }

        assert!(render("t", "{{ env[\"NOPE\"] }}", &data, &env()).is_err());

        let out = render("t", "{{ env.NOPE | default('x') }}", &data, &env()).unwrap();
        assert_eq!(out, "x");
    }

    /// An environment where no variable can be read.
    #[derive(Clone, Copy)]
    struct Unreadable;

    impl Environment for Unreadable {
        fn var(&self, key: &str) -> Result<Option<String>> {
            Err(Message::ReadingEnvironment(key.to_owned()).into())
        }

        fn to_shared(&self) -> Shared {
            Arc::new(|key| Unreadable.var(key))
        }
    }

    #[test]
    fn unreadable_variables_are_errors() {
        for source in [
            "{{ env.BAD }}",
            "{{ env[\"BAD\"] }}",
            "{{ env.BAD | default('x') }}",
            "{% if env.BAD is defined %}{% endif %}",
        ] {
            let error = render("t", source, &data(&[]), Unreadable).unwrap_err();
            let error = format!("{error:#}");
            assert!(
                error.contains("reading environment variable `BAD`"),
                "{source}: {error}"
            );
        }

        let out = render(
            "t",
            "{% if false %}{{ env.BAD }}{% endif %}",
            &data(&[]),
            Unreadable,
        );
        assert_eq!(out.unwrap(), "");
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
