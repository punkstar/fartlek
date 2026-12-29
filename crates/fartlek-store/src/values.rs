//! How values are written in the database.

use std::time::{Duration, SystemTime};

use rusqlite::types::Type;

/// A name in the database that this version does not know.
pub fn unknown(column: usize, value: &str) -> rusqlite::Error {
    let why = format!("this version of Fartlek does not know {value:?}");
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, why.into())
}

pub fn milliseconds(time: SystemTime) -> i64 {
    let since = time.duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as i64)
}

pub fn time(milliseconds: i64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(milliseconds.max(0) as u64)
}
