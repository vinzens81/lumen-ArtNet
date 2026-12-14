use std::cmp::Ordering;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{DomainError, DomainResult};

/// Cue number of a scene, e.g. `1`, `2.5` or `10.25`. Scenes are ordered by their number; decimals allow inserting a
/// scene without renumbering the others. Numbers are normalized, so `2.50` and `2.5` are the same.
///
/// Stored as thousandths, since at most three decimals are allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SceneNumber(u32);

impl SceneNumber {
    pub fn parse(text: &str) -> DomainResult<Self> {
        let invalid =
            || DomainError::single(format!("number '{text}' must look like 1, 2.5 or 10.25 (up to 4 digits, 3 decimals)"));
        let trimmed = text.trim();
        let (whole, fraction) = match trimmed.split_once('.') {
            Some((w, f)) => (w, Some(f)),
            None => (trimmed, None),
        };
        let digits = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit());
        if !digits(whole, 4) || fraction.is_some_and(|f| !digits(f, 3)) {
            return Err(invalid());
        }
        let whole: u32 = whole.parse().map_err(|_| invalid())?;
        let fraction: u32 = match fraction {
            Some(f) => format!("{f:0<3}").parse().map_err(|_| invalid())?,
            None => 0,
        };
        Self::from_thousandths(whole * 1000 + fraction)
    }

    pub fn of(number: u32) -> Self {
        Self(number.max(1) * 1000)
    }

    pub fn from_thousandths(value: u32) -> DomainResult<Self> {
        if value == 0 {
            return Err(DomainError::single("number must be greater than 0"));
        }
        Ok(Self(value))
    }

    pub fn thousandths(self) -> u32 {
        self.0
    }

    /// The next whole number after this one: 2 → 3, 2.5 → 3.
    pub fn next_whole(self) -> Self {
        Self((self.0 / 1000 + 1) * 1000)
    }

    pub fn as_f64(self) -> f64 {
        f64::from(self.0) / 1000.0
    }
}

impl Ord for SceneNumber {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl PartialOrd for SceneNumber {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for SceneNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let whole = self.0 / 1000;
        let fraction = self.0 % 1000;
        if fraction == 0 {
            write!(f, "{whole}")
        } else {
            let text = format!("{fraction:03}");
            write!(f, "{whole}.{}", text.trim_end_matches('0'))
        }
    }
}

impl Serialize for SceneNumber {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for SceneNumber {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        SceneNumber::parse(&text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalizes() {
        assert_eq!(SceneNumber::parse("2.50").unwrap(), SceneNumber::parse("2.5").unwrap());
        assert_eq!(SceneNumber::parse("10.25").unwrap().to_string(), "10.25");
        assert_eq!(SceneNumber::parse("3.0").unwrap().to_string(), "3");
        assert_eq!(SceneNumber::parse("0.005").unwrap().to_string(), "0.005");
        assert!(SceneNumber::parse("0").is_err());
        assert!(SceneNumber::parse("12345").is_err());
        assert!(SceneNumber::parse("1.2345").is_err());
        assert!(SceneNumber::parse("-1").is_err());
        assert!(SceneNumber::parse("1.").is_err());
    }

    #[test]
    fn orders_and_steps() {
        assert!(SceneNumber::parse("2.5").unwrap() < SceneNumber::parse("10").unwrap());
        assert_eq!(SceneNumber::parse("2.5").unwrap().next_whole().to_string(), "3");
        assert_eq!(SceneNumber::of(2).next_whole().to_string(), "3");
    }
}
