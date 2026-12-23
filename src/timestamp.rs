use crate::error::{Message, Result};
use because::Context as _;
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

    /// Get the duration since another timestamp.
    pub fn duration_since(
        self,
        other: Self,
    ) -> core::result::Result<Duration, std::time::SystemTimeError> {
        self.0.duration_since(other.0)
    }

    /// The timestamp `millis` milliseconds after the Unix epoch.
    pub(crate) fn from_millis(millis: u64) -> Option<Self> {
        UNIX_EPOCH
            .checked_add(Duration::from_millis(millis))
            .map(Self)
    }

    /// Milliseconds since the Unix epoch.
    pub(crate) fn as_millis(self) -> Result<u64> {
        let duration = self
            .0
            .duration_since(UNIX_EPOCH)
            .context(Message::ConvertingTimestamp)?;

        u64::try_from(duration.as_millis()).context(Message::ConvertingTimestamp)
    }
}

impl Serialize for Timestamp {
    fn serialize<S>(&self, serializer: S) -> core::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.as_millis()
            .map_err(|e| serde::ser::Error::custom(format_args!("{e:#}")))?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D>(deserializer: D) -> core::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let millis = u64::deserialize(deserializer)?;
        Self::from_millis(millis).ok_or_else(|| serde::de::Error::custom("timestamp out of range"))
    }
}
