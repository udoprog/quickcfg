//! Helpers for accessing environment variables.
use because::Context as _;
use std::collections::HashMap;
use std::env;

use crate::error::{Message, Result};

pub trait Environment: Copy {
    /// Access the given environment variables.
    fn var(&self, key: &str) -> Result<Option<String>>;
}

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
}

/// A custom environment.
impl<S: std::hash::BuildHasher> Environment for &HashMap<String, String, S> {
    fn var(&self, key: &str) -> Result<Option<String>> {
        Ok(self.get(key).map(|s| s.to_string()))
    }
}
