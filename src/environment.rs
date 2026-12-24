//! Helpers for accessing environment variables.
use because::Context as _;
use std::collections::HashMap;
use std::env;
use std::sync::Arc;

use crate::error::{Message, Result};

pub trait Environment: Copy {
    /// Access the given environment variables.
    fn var(&self, key: &str) -> Result<Option<String>>;

    /// The same environment, for use where it cannot be borrowed.
    fn to_shared(&self) -> Shared;
}

/// Looks up a variable like [`Environment::var`].
pub type Shared = Arc<dyn Fn(&str) -> Result<Option<String>> + Send + Sync>;

/// The real environment.
#[derive(Clone, Copy)]
pub struct Real;

impl Environment for Real {
    fn var(&self, key: &str) -> Result<Option<String>> {
        let out = match env::var(key) {
            Ok(value) => Some(value),
            Err(env::VarError::NotPresent) => None,
            Err(e) => {
                return Err(e).with_context(|| Message::ReadingEnvironment(key.to_owned()));
            }
        };

        Ok(out)
    }

    fn to_shared(&self) -> Shared {
        Arc::new(|key| Real.var(key))
    }
}

/// A custom environment.
impl<S: std::hash::BuildHasher> Environment for &HashMap<String, String, S> {
    fn var(&self, key: &str) -> Result<Option<String>> {
        Ok(self.get(key).map(|s| s.to_string()))
    }

    fn to_shared(&self) -> Shared {
        let vars = self
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<HashMap<_, _>>();

        Arc::new(move |key| (&vars).var(key))
    }
}
