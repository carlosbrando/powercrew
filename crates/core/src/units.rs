//! Sizes and durations, as people write them.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Millis;

pub const MB: u64 = 1 << 20;
pub const GB: u64 = 1 << 30;

/// A text that should have been a size or a duration. This crate has no language, so whoever shows it to people says it
/// in theirs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    Size,
    Duration,
}

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Unreadable::Size => "not a size",
            Unreadable::Duration => "not a duration",
        })
    }
}

/// A size in a settings file: `"8GB"`, `"512MB"` or a plain number of bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Size(pub u64);

impl Serialize for Size {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Size {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(u64),
            Text(String),
        }
        let bytes = match Raw::deserialize(deserializer) {
            Ok(Raw::Number(bytes)) => Some(bytes),
            Ok(Raw::Text(text)) => size(&text),
            Err(_) => None,
        };
        bytes.map(Size).ok_or_else(|| serde::de::Error::custom(Unreadable::Size))
    }
}

/// A duration in a settings file: `"90s"`, `"5m"` or a plain number of seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Span(pub Millis);

impl<'de> Deserialize<'de> for Span {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Seconds(u64),
            Text(String),
        }
        let span = match Raw::deserialize(deserializer) {
            Ok(Raw::Seconds(seconds)) => seconds.checked_mul(1_000),
            Ok(Raw::Text(text)) => duration(&text),
            Err(_) => None,
        };
        span.map(Span).ok_or_else(|| serde::de::Error::custom(Unreadable::Duration))
    }
}

impl Serialize for Span {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("{}ms", self.0))
    }
}

impl fmt::Display for Size {
    /// Exact, so a value written to a file reads back as the same value.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            0 => write!(f, "0"),
            bytes if bytes % GB == 0 => write!(f, "{}GB", bytes / GB),
            bytes if bytes % MB == 0 => write!(f, "{}MB", bytes / MB),
            bytes => write!(f, "{bytes}"),
        }
    }
}

/// Reads `8GB`, `1.5 gb`, `512M` or `1048576`.
pub fn size(text: &str) -> Option<u64> {
    let text = text.trim();
    let split = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: f64 = number.parse().ok()?;
    let scale = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1 << 10,
        "m" | "mb" | "mib" => MB,
        "g" | "gb" | "gib" => GB,
        "t" | "tb" | "tib" => 1 << 40,
        _ => return None,
    };
    let bytes = number * scale as f64;
    (bytes.is_finite() && bytes < u64::MAX as f64).then_some(bytes as u64)
}

/// Reads `90s`, `5m`, `2h` or a plain number of seconds.
pub fn duration(text: &str) -> Option<Millis> {
    let text = text.trim();
    let split = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: u64 = number.parse().ok()?;
    let scale = match unit.trim() {
        "ms" => 1,
        "" | "s" => 1_000,
        "m" | "min" => 60_000,
        "h" => 3_600_000,
        _ => return None,
    };
    number.checked_mul(scale)
}

/// `7.8 GB`, for people.
pub fn show(bytes: u64) -> String {
    if bytes >= GB { format!("{:.1} GB", bytes as f64 / GB as f64) } else { format!("{} MB", bytes.div_ceil(MB)) }
}

/// `2h 05m`, `3m 20s` or `12s`, for people.
pub fn show_time(ms: Millis) -> String {
    let seconds = ms / 1_000;
    match (seconds / 3_600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s:02}s"),
        (h, m, _) => format!("{h}h {m:02}m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_as_people_write_them() {
        assert_eq!(size("8GB"), Some(8 * GB));
        assert_eq!(size(" 1.5 gb "), Some(3 * GB / 2));
        assert_eq!(size("512M"), Some(512 * MB));
        assert_eq!(size("1048576"), Some(MB));
        for wrong in ["", "GB", "8 cats", "-1GB", "1e999GB"] {
            assert_eq!(size(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn durations_are_read_as_people_write_them() {
        assert_eq!(duration("90s"), Some(90_000));
        assert_eq!(duration("90"), Some(90_000));
        assert_eq!(duration("5m"), Some(300_000));
        assert_eq!(duration("2h"), Some(7_200_000));
        assert_eq!(duration("250ms"), Some(250));
        assert_eq!(duration("soon"), None);
        assert_eq!(duration("99999999999999999999h"), None);
    }

    #[test]
    fn a_size_survives_a_settings_file() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct File {
            memory: Size,
        }
        for bytes in [0, 1, MB, 3 * GB, 3 * GB / 2, 12_345] {
            let text = toml::to_string(&File { memory: Size(bytes) }).unwrap();
            assert_eq!(toml::from_str::<File>(&text).unwrap().memory.0, bytes, "{text}");
        }
        for wrong in ["\"lots\"", "true"] {
            let error = toml::from_str::<File>(&format!("memory = {wrong}")).unwrap_err();
            assert_eq!(error.message(), Unreadable::Size.to_string(), "{wrong}");
        }
    }

    #[test]
    fn times_are_short() {
        assert_eq!(show_time(12_900), "12s");
        assert_eq!(show_time(200_000), "3m 20s");
        assert_eq!(show_time(7_500_000), "2h 05m");
    }
}
