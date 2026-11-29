use crate::{
    environment as e,
    hierarchy::Data,
    system::{System, SystemInput, SystemUnit, Translation},
    unit,
};
use anyhow::Result;
use std::fmt;

system_struct! {
    #[doc = "Read a system from the database."]
    FromDb {
        #[doc="The type of the system to instantiate."]
        pub system: String,
        #[doc="The key to use when instantiating from the database."]
        pub key: String,
    }
}

impl FromDb {
    system_defaults!(translate);

    /// Load the list of systems from the hierarchy key `key`.
    ///
    /// For compatibility with configurations written against the old lookup,
    /// which read the key named by `system`, fall back to that key if `key` is
    /// not present in the hierarchy.
    fn load(&self, data: &Data) -> Result<Vec<serde_yaml::Mapping>> {
        let systems = data.load_array::<serde_yaml::Mapping>(&self.key)?;

        if !systems.is_empty() || self.key == self.system {
            return Ok(systems);
        }

        let fallback = data.load_array::<serde_yaml::Mapping>(&self.system)?;

        if !fallback.is_empty() {
            log::warn!(
                "from-db: hierarchy key `{}` not found, falling back to `{}` (the `system` name); \
                 this fallback is deprecated, put the list under `{}`",
                self.key,
                self.system,
                self.key
            );
        }

        Ok(fallback)
    }

    /// Instantiate the systems from the database.
    pub fn apply<E>(&self, input: SystemInput<E>) -> Result<Vec<SystemUnit>>
    where
        E: Copy + e::Environment,
    {
        use serde_yaml::Value;

        let SystemInput {
            allocator, data, ..
        } = input;

        let mut unit = allocator.unit(unit::FromDb {
            system: self.system.clone(),
            key: self.key.clone(),
        });

        let systems = self.load(data)?;
        let mut out = Vec::new();

        for mut system in systems {
            system.insert("type".into(), self.system.clone().into());
            let system = serde_yaml::from_value::<System>(Value::Mapping(system))?;

            match system.translate() {
                Translation::Discard => continue,
                Translation::Keep => {
                    for s in system.apply(input)? {
                        unit.dependencies.push(unit::Dependency::Unit(s.id));
                        out.push(s);
                    }
                }
                Translation::Expand(systems) => {
                    for system in systems {
                        for s in system.apply(input)? {
                            unit.dependencies.push(unit::Dependency::Unit(s.id));
                            out.push(s);
                        }
                    }

                    continue;
                }
            }
        }

        out.push(unit);
        Ok(out)
    }
}

impl fmt::Display for FromDb {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(
            fmt,
            "system `{}` from database key `{}`",
            self.system, self.key
        )
    }
}

#[cfg(test)]
mod tests {
    use super::FromDb;
    use crate::hierarchy::Data;
    use serde_yaml::Mapping;

    fn data(yaml: &str) -> Data {
        let m: Mapping = serde_yaml::from_str(yaml).unwrap();
        Data::new(None, vec![m])
    }

    fn from_db() -> FromDb {
        FromDb {
            id: None,
            requires: Vec::new(),
            system: "git-sync".to_string(),
            key: "my-repos".to_string(),
        }
    }

    #[test]
    fn reads_key() {
        let d =
            data("my-repos:\n  - path: a\n    remote: b\ngit-sync:\n  - path: c\n    remote: d\n");
        let l = from_db().load(&d).unwrap();
        assert_eq!(1, l.len());
        assert_eq!("a", l[0].get("path").unwrap().as_str().unwrap());
    }

    #[test]
    fn falls_back_to_system() {
        let d = data("git-sync:\n  - path: c\n    remote: d\n");
        let l = from_db().load(&d).unwrap();
        assert_eq!("c", l[0].get("path").unwrap().as_str().unwrap());
    }
}
