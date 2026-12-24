//! Dealing with the hierarchy of data.

use because::Context as _;
use serde::Deserialize;
use std::env;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::error::{Message, Result};
use crate::{Template, environment as e, facts::Facts};

/// A table of hierarchy data.
pub type Table = toml::Table;
/// A value in the hierarchy.
pub type Value = toml::Value;

const HEADER: &str = "quickcfg:";

/// What may end the comment around a header.
const COMMENT_ENDS: [&str; 5] = ["*/", "--}}", "-->", "#}", "%>"];

/// Hashes a table of hierarchy data, which `toml` does not implement `Hash`
/// for.
#[derive(Clone, Copy)]
pub(crate) struct HashTable<'a>(pub(crate) &'a Table);

impl Hash for HashTable<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_table(self.0, state);
    }
}

fn hash_table<H: Hasher>(table: &Table, state: &mut H) {
    state.write_usize(table.len());

    for (key, value) in table {
        key.hash(state);
        hash_value(value, state);
    }
}

fn hash_value<H: Hasher>(value: &Value, state: &mut H) {
    match value {
        Value::String(s) => {
            state.write_u8(0);
            s.hash(state);
        }
        Value::Integer(n) => {
            state.write_u8(1);
            n.hash(state);
        }
        Value::Float(f) => {
            state.write_u8(2);
            f.to_bits().hash(state);
        }
        Value::Boolean(b) => {
            state.write_u8(3);
            b.hash(state);
        }
        Value::Datetime(d) => {
            state.write_u8(4);
            d.to_string().hash(state);
        }
        Value::Array(values) => {
            state.write_u8(5);
            state.write_usize(values.len());

            for value in values {
                hash_value(value, state);
            }
        }
        Value::Table(table) => {
            state.write_u8(6);
            hash_table(table, state);
        }
    }
}

/// Wrapper for hierarchy data.
pub struct Data {
    /// The last modification timestamp for a file in the hierarchy.
    pub last_modified: Option<SystemTime>,
    /// The hierarchy with data.
    hierarchy: Arc<[Table]>,
}

impl Data {
    /// Construct a new set of hierarchical data.
    pub fn new(last_modified: Option<SystemTime>, data: impl IntoIterator<Item = Table>) -> Self {
        Data {
            last_modified,
            hierarchy: data.into_iter().collect(),
        }
    }

    /// The layers of the hierarchy, first to last.
    pub(crate) fn layers(&self) -> &Arc<[Table]> {
        &self.hierarchy
    }

    /// Load all matching values from all elements in the hierarchy as a
    /// flattened array.
    pub fn load_array<T>(&self, key: &str) -> Result<Vec<T>>
    where
        T: for<'de> Deserialize<'de>,
    {
        let mut all = Vec::new();

        self.load(key, |v| {
            match v {
                Value::Array(values) => {
                    for value in values {
                        all.push(T::deserialize(value.clone())?);
                    }
                }
                _ => {
                    all.push(T::deserialize(v.clone())?);
                }
            }

            Ok(())
        })?;

        Ok(all)
    }

    /// Load the first matching value from the hierarchy.
    pub fn load_first<T>(&self, key: &str) -> Result<Option<T>>
    where
        T: for<'de> Deserialize<'de>,
    {
        let mut loaded = None;

        self.load(key, |v| {
            if loaded.is_none() {
                loaded = Some(T::deserialize(v.clone())?);
            }

            Ok(())
        })?;

        Ok(loaded)
    }

    /// Load the given key, if it doesn't exist, use a default value.
    pub fn load_first_or_default<T>(&self, key: &str) -> Result<T>
    where
        T: Default + for<'de> Deserialize<'de>,
    {
        self.load_first(key).map(|v| v.unwrap_or_default())
    }

    /// Load the given key.
    fn load(
        &self,
        key: &str,
        mut found: impl FnMut(&Value) -> Result<(), toml::de::Error>,
    ) -> Result<()> {
        for m in self.hierarchy.iter() {
            let mut it = key.split('.');
            let last = it.next_back();
            let mut value = Some::<&Table>(m);

            for step in it {
                let Some(m) = value.take() else {
                    break;
                };

                let Some(next) = m.get(step) else {
                    break;
                };

                let Some(next) = next.as_table() else {
                    break;
                };

                value = Some(next);
            }

            if let (Some(last), Some(m)) = (last, value)
                && let Some(value) = m.get(last)
            {
                found(value).with_context(|| Message::LoadingKey(key.to_owned()))?;
            }
        }

        Ok(())
    }

    /// Load data based on a file spec.
    /// This is typically in the first couple of lines in a file.
    pub fn load_from_spec(&self, content: &str) -> Result<Table> {
        let mut m = Table::new();

        // look at the first 5 lines.
        for line in content.split('\n').take(5) {
            let Some((_, spec)) = line.split_once(HEADER) else {
                continue;
            };

            let spec = spec.trim();
            let spec = COMMENT_ENDS
                .iter()
                .find_map(|end| spec.strip_suffix(end))
                .unwrap_or(spec);

            for part in spec.split(',') {
                let part = part.trim();

                if part.is_empty() {
                    continue;
                }

                let mut it = part.splitn(2, ':');

                let key = match it.next() {
                    Some(key) => key,
                    None => return Err(Message::MissingSpecificationKey(part.to_owned()).into()),
                };

                let value = match it.next() {
                    Some("array") => Value::Array(self.load_array::<Value>(key)?),
                    Some("env") => {
                        let value = env::var(key)
                            .with_context(|| Message::ReadingEnvironment(key.to_owned()))?;

                        Value::String(value)
                    }
                    None => self
                        .load_first::<Value>(key)?
                        .with_context(|| Message::MissingKey(key.to_owned()))?,
                    Some(other) => {
                        return Err(Message::BadSpecificationType {
                            part: part.to_owned(),
                            kind: other.to_owned(),
                        }
                        .into());
                    }
                };

                let mut it = key.split('.');
                let last = it.next_back();

                let mut current = &mut m;

                for step in it {
                    let value = current
                        .entry(step)
                        .or_insert_with(|| Value::Table(Table::new()));

                    match value {
                        Value::Table(map) => {
                            current = map;
                        }
                        value => {
                            return Err(Message::ExpectedMapping {
                                key: key.to_owned(),
                                found: format!("{value:?}"),
                            }
                            .into());
                        }
                    }
                }

                if let Some(last) = last {
                    current.insert(last.to_string(), value);
                }
            }

            break;
        }

        Ok(m)
    }
}

/// Load a hierarchy.
pub fn load<'a>(
    it: impl IntoIterator<Item = &'a Template>,
    root: &Path,
    facts: &Facts,
    environment: impl e::Environment,
) -> Result<Data> {
    let mut stages = Vec::new();
    let mut last_modified = None;

    for h in it {
        let relative = h
            .as_relative_path(facts, environment)
            .with_context(|| Message::Resolving(h.to_string()))?;

        let path = match relative {
            None => continue,
            Some(path) => path,
        };

        let path = path.to_path(root);

        let reading = || Message::ReadingMetadata(path.clone());

        let m = match path.metadata() {
            Ok(m) => m,
            Err(e) => match e.kind() {
                io::ErrorKind::NotFound => {
                    log::trace!("skipping missing file: {}", path.display());
                    continue;
                }
                _ => return Err(e).with_context(reading),
            },
        };

        let modified = m.modified().with_context(reading)?;

        last_modified = Some(match last_modified {
            Some(previous) if previous > modified => previous,
            _ => modified,
        });

        stages.push(load_mapping(&path)?);
    }

    return Ok(Data::new(last_modified, stages));

    fn load_mapping(path: &Path) -> Result<Table> {
        let source =
            fs::read_to_string(path).with_context(|| Message::Reading(PathBuf::from(path)))?;

        toml::from_str(&source).with_context(|| Message::ParsingToml(PathBuf::from(path)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Data, Table, Value};

    #[test]
    fn invalid_values_name_the_key() {
        let data = Data::new(None, [toml::from_str::<Table>("seq = [1]").unwrap()]);
        let error = data.load_array::<String>("seq").unwrap_err();
        assert_eq!(error.to_string(), "loading hierarchy key `seq`");
    }

    #[test]
    fn header_in_a_block_comment() {
        let data = Data::new(
            None,
            [toml::from_str::<Table>("name = \"Me\"\nseq = [1]").unwrap()],
        );

        let expected = toml::from_str::<Table>("name = \"Me\"\nseq = [1]").unwrap();

        for header in [
            "# quickcfg: name, seq:array",
            "/* quickcfg: name, seq:array */",
            "/* quickcfg: name, seq:array*/\r",
            "<!-- quickcfg: name, seq:array -->",
            "{{!-- quickcfg: name, seq:array --}}",
            "{# quickcfg: name, seq:array #}",
            "<% quickcfg: name, seq:array %>",
            "/* quickcfg: name, seq:array, */",
        ] {
            let m = data.load_from_spec(&format!("{header}\nbody")).unwrap();
            assert_eq!(m, expected, "{header}");
        }

        let m = data.load_from_spec("/* quickcfg: */").unwrap();
        assert!(m.is_empty());

        // Only the end of the line is dropped.
        assert!(data.load_from_spec("/* quickcfg: name */ body").is_err());
    }

    #[test]
    fn test_hiera_lookup() {
        let mut layer1 = Table::new();
        let mut layer2 = Table::new();

        layer1.insert("foo".into(), "foo value".into());
        layer1.insert("seq".into(), vec![Value::from("item1")].into());
        layer2.insert("bar".into(), "bar value".into());
        layer2.insert("seq".into(), vec![Value::from("item2")].into());

        let data = Data::new(None, vec![layer1, layer2]);

        assert_eq!(
            data.load_first::<String>("foo")
                .expect("layer1 key as string"),
            Some("foo value".into()),
        );

        assert_eq!(
            data.load_first::<String>("bar")
                .expect("layer2 key as string"),
            Some("bar value".into()),
        );

        assert_eq!(
            data.load_first_or_default::<String>("missing")
                .expect("missing key to default"),
            "",
        );

        assert_eq!(
            data.load_array::<String>("seq")
                .expect("merged array from layers"),
            vec![String::from("item1"), String::from("item2")],
        );
    }
}
