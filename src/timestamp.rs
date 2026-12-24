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

    /// Whether at least `age` has passed between this and `now`.
    ///
    /// A time after `now`, recorded while the clock was ahead, says nothing
    /// about how long ago it was, so it counts as older.
    pub fn is_older_than(self, now: Self, age: Duration) -> bool {
        !now.0
            .duration_since(self.0)
            .is_ok_and(|passed| passed < age)
    }

    /// Whether this is before `time`.
    pub(crate) fn is_before(self, time: terrarium::SystemTime) -> bool {
        self.0 < time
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

#[cfg(test)]
mod tests {
    use super::Timestamp;
    use std::time::Duration;

    #[test]
    fn is_older_than() {
        let now = Timestamp::from_millis(10_000).unwrap();
        let age = Duration::from_secs(5);

        for (millis, expected) in [
            (0, true),
            (5_000, true),
            (5_001, false),
            (10_000, false),
            (10_001, true),
            (100_000, true),
        ] {
            let then = Timestamp::from_millis(millis).unwrap();
            assert_eq!(then.is_older_than(now, age), expected, "{millis}");
        }
    }
}
