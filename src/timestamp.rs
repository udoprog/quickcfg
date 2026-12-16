use anyhow::Error;
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timestamp(SystemTime);

impl Timestamp {
    /// Construct a timestamp for now.
    pub fn now() -> Self {
        Self(SystemTime::now())
    }

    /// Get the duration since another duration.
    pub fn duration_since(self, other: Self) -> Result<Duration, std::time::SystemTimeError> {
        self.0.duration_since(other.0)
    }

    /// The timestamp `millis` milliseconds after the Unix epoch.
    pub(crate) fn from_millis(millis: u64) -> Option<Self> {
        UNIX_EPOCH
            .checked_add(Duration::from_millis(millis))
            .map(Self)
    }

    /// Milliseconds since the Unix epoch.
    pub(crate) fn as_millis(self) -> Result<u64, Error> {
        let duration = self.0.duration_since(UNIX_EPOCH)?;
        Ok(u64::try_from(duration.as_millis())?)
    }
}

impl Serialize for Timestamp {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.as_millis()
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let millis = u64::deserialize(deserializer)?;
        Self::from_millis(millis).ok_or_else(|| serde::de::Error::custom("timestamp out of range"))
    }
}
