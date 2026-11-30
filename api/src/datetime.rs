use std::fmt;
use std::ops::{Add, Sub};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sqlx::{mysql::MySqlTypeInfo, MySql, Type};
use time::macros::format_description;
use time::{Duration, OffsetDateTime, PrimitiveDateTime};

/// A MySQL date and time without an offset, interpreted as UTC by the API.
/// Keep the API's existing text formats independent of SQLx's underlying time library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, sqlx::Encode, sqlx::Decode)]
#[sqlx(transparent)]
pub struct DatabaseDateTime(PrimitiveDateTime);

impl Type<MySql> for DatabaseDateTime {
    fn type_info() -> MySqlTypeInfo {
        <PrimitiveDateTime as Type<MySql>>::type_info()
    }

    fn compatible(column: &MySqlTypeInfo) -> bool {
        // Both column types contain offset-free date/time fields in the MySQL wire value.
        <OffsetDateTime as Type<MySql>>::compatible(column)
    }
}

impl DatabaseDateTime {
    pub fn now_utc() -> Self {
        Self::from(OffsetDateTime::now_utc())
    }

    pub fn unix_timestamp(self) -> i64 {
        self.0.assume_utc().unix_timestamp()
    }

    pub fn truncate_seconds(self) -> Self {
        Self(
            self.0
                .replace_nanosecond(0)
                .expect("zero is a valid nanosecond value"),
        )
    }

    fn format(self, f: &mut fmt::Formatter<'_>, separator: char) -> fmt::Result {
        let (year, month, day) = self.0.to_calendar_date();
        let (hour, minute, second, nanos) = self.0.as_hms_nano();
        write!(
            f,
            "{year:04}-{:02}-{day:02}{separator}{hour:02}:{minute:02}:{second:02}",
            u8::from(month)
        )?;
        if nanos == 0 {
            Ok(())
        } else if nanos % 1_000_000 == 0 {
            write!(f, ".{:03}", nanos / 1_000_000)
        } else if nanos % 1_000 == 0 {
            write!(f, ".{:06}", nanos / 1_000)
        } else {
            write!(f, ".{nanos:09}")
        }
    }
}

impl From<PrimitiveDateTime> for DatabaseDateTime {
    fn from(value: PrimitiveDateTime) -> Self {
        Self(value)
    }
}

impl From<OffsetDateTime> for DatabaseDateTime {
    fn from(value: OffsetDateTime) -> Self {
        let utc = value.to_utc();
        Self(PrimitiveDateTime::new(utc.date(), utc.time()))
    }
}

impl Add<Duration> for DatabaseDateTime {
    type Output = Self;

    fn add(self, duration: Duration) -> Self {
        Self(self.0 + duration)
    }
}

impl Sub for DatabaseDateTime {
    type Output = Duration;

    fn sub(self, earlier: Self) -> Duration {
        self.0 - earlier.0
    }
}

impl fmt::Display for DatabaseDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.format(f, ' ')
    }
}

struct IsoDateTime(DatabaseDateTime);

impl fmt::Display for IsoDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.format(f, 'T')
    }
}

impl Serialize for DatabaseDateTime {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&IsoDateTime(*self))
    }
}

impl<'de> Deserialize<'de> for DatabaseDateTime {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = String::deserialize(deserializer)?;
        PrimitiveDateTime::parse(
            &input,
            format_description!(
                "[year]-[month]-[day]T[hour]:[minute]:[second][optional [.[subsecond]]]"
            ),
        )
        .map(Self)
        .map_err(serde::de::Error::custom)
    }
}

pub fn utc_rfc3339() -> String {
    format!("{}+00:00", IsoDateTime(DatabaseDateTime::now_utc()))
}

pub fn utc_seconds() -> String {
    format!(
        "{}Z",
        IsoDateTime(DatabaseDateTime::now_utc().truncate_seconds())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn preserves_database_timestamp_text_formats() {
        let cases = [
            (datetime!(2026-11-30 04:05:06), "2026-11-30T04:05:06"),
            (datetime!(2026-11-30 04:05:06.1), "2026-11-30T04:05:06.100"),
            (
                datetime!(2026-11-30 04:05:06.100_01),
                "2026-11-30T04:05:06.100010",
            ),
            (
                datetime!(2026-11-30 04:05:06.100_010_001),
                "2026-11-30T04:05:06.100010001",
            ),
        ];
        for (datetime, iso) in cases {
            let value = DatabaseDateTime::from(datetime);
            assert_eq!(value.to_string(), iso.replace('T', " "));
            assert_eq!(serde_json::to_string(&value).unwrap(), format!("\"{iso}\""));
            assert_eq!(
                serde_json::from_str::<DatabaseDateTime>(&format!("\"{iso}\"")).unwrap(),
                value
            );
        }
    }
}
