//! Versions and dates, as the changelog and the manifests write them.

use std::cmp::Ordering;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

/// A SemVer version without build metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    /// The pre-release identifiers, such as `rc` and `1` in `1.0.0-rc.1`.
    /// Empty for a release.
    pre: Vec<Identifier>,
}

/// A pre-release identifier. SemVer orders a numeric one below any
/// alphanumeric one, which is the order of the variants.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Identifier {
    Number(u64),
    Text(String),
}

impl Version {
    pub fn parse(text: &str) -> Result<Self, String> {
        let invalid = || format!("`{text}` is not a version such as 0.4.0 or 1.0.0-rc.1");
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let numbers: Vec<u64> = core
            .split('.')
            .map(|part| number(part).ok_or_else(invalid))
            .collect::<Result<_, _>>()?;
        let [major, minor, patch] = numbers[..] else {
            return Err(invalid());
        };
        let pre = match pre {
            None => Vec::new(),
            Some(pre) => pre
                .split('.')
                .map(|part| {
                    if part.is_empty()
                        || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    {
                        Err(invalid())
                    } else if part.bytes().all(|b| b.is_ascii_digit()) {
                        number(part).map(Identifier::Number).ok_or_else(invalid)
                    } else {
                        Ok(Identifier::Text(part.to_owned()))
                    }
                })
                .collect::<Result<_, _>>()?,
        };
        Ok(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

/// What a release changes, which decides the version it gets.
#[cfg(any(test, feature = "deck"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    /// It fixes what was there.
    Fix,
    /// It adds to the interface.
    Addition,
    /// It breaks compatibility.
    Break,
}

impl Version {
    /// Returns the versions that can follow this one, each with its kind,
    /// and the index of the one that `change` calls for. A pre-release is
    /// followed first by its final release, which it calls for whatever the
    /// change. As in Cargo's caret requirements, a break raises the leftmost
    /// part that is not zero: the minor part before 1.0.0, and the patch
    /// before 0.1.0. An addition raises at most the minor part.
    #[cfg(any(test, feature = "deck"))]
    pub fn next_versions(&self, change: Change) -> (Vec<(Version, &'static str)>, usize) {
        let release = |major, minor, patch| Version {
            major,
            minor,
            patch,
            pre: Vec::new(),
        };
        let (major, minor, patch) = (self.major, self.minor, self.patch);
        let mut next = Vec::new();
        if self.is_pre_release() {
            next.push((release(major, minor, patch), "final release"));
        }
        next.extend([
            (release(major, minor, patch + 1), "patch"),
            (release(major, minor + 1, 0), "minor"),
            (release(major + 1, 0, 0), "major"),
        ]);
        if self.is_pre_release() {
            return (next, 0);
        }
        // The index in `next` of the part that a break raises.
        let breaking = match (major, minor) {
            (0, 0) => 0,
            (0, _) => 1,
            _ => 2,
        };
        let suggested = match change {
            Change::Fix => 0,
            Change::Addition => breaking.min(1),
            Change::Break => breaking,
        };
        (next, suggested)
    }

    /// Returns whether this is a pre-release, such as `1.0.0-rc.1`.
    pub fn is_pre_release(&self) -> bool {
        !self.pre.is_empty()
    }
}

/// Parses a decimal number without leading zeros.
fn number(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if text.len() > 1 && text.starts_with('0') {
        return None;
    }
    text.parse().ok()
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let core =
            (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch));
        // A release sorts above its pre-releases.
        core.then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => self.pre.cmp(&other.pre),
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        for (index, identifier) in self.pre.iter().enumerate() {
            f.write_str(if index == 0 { "-" } else { "." })?;
            match identifier {
                Identifier::Number(number) => write!(f, "{number}")?,
                Identifier::Text(text) => f.write_str(text)?,
            }
        }
        Ok(())
    }
}

/// Returns the time in seconds since the Unix epoch.
///
/// # Errors
///
/// Returns an error if the clock is before 1970.
pub fn unix_time() -> Result<i64, String> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs() as i64)
}

/// A calendar date, `YYYY-MM-DD`. The field order is the date order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    year: u16,
    month: u8,
    day: u8,
}

impl Date {
    pub fn parse(text: &str) -> Result<Self, String> {
        let invalid = || format!("`{text}` is not a date such as 2026-10-04");
        let bytes = text.as_bytes();
        if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
            return Err(invalid());
        }
        let field = |range: std::ops::Range<usize>| {
            let part = &text[range];
            part.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| part.parse::<u16>().ok())
                .flatten()
                .ok_or_else(invalid)
        };
        let (year, month, day) = (field(0..4)?, field(5..7)?, field(8..10)?);
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return Err(invalid());
        }
        Ok(Self {
            year,
            month: month as u8,
            day: day as u8,
        })
    }

    /// Returns today's date in UTC.
    pub fn today() -> Self {
        Self::of_unix_time(unix_time().expect("the clock is after 1970"))
    }

    /// Returns the UTC date of a time in seconds since the Unix epoch.
    pub fn of_unix_time(seconds: i64) -> Self {
        // Howard Hinnant's `civil_from_days`, for days since 1970-01-01.
        let z = seconds.div_euclid(86_400) + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        Self {
            year: year as u16,
            month: month as u8,
            day: day as u8,
        }
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_the_version_a_change_calls_for() {
        let suggested = |current: &str, change| {
            let (next, index) = Version::parse(current).unwrap().next_versions(change);
            let next: Vec<String> = next
                .iter()
                .map(|(version, _)| version.to_string())
                .collect();
            (next.join(" "), next[index].clone())
        };
        assert_eq!(
            suggested("0.3.1", Change::Fix),
            ("0.3.2 0.4.0 1.0.0".to_owned(), "0.3.2".to_owned())
        );
        assert_eq!(suggested("0.3.1", Change::Break).1, "0.4.0");
        assert_eq!(suggested("0.3.1", Change::Addition).1, "0.4.0");
        assert_eq!(suggested("0.0.2", Change::Break).1, "0.0.3");
        assert_eq!(suggested("0.0.2", Change::Addition).1, "0.0.3");
        assert_eq!(suggested("1.2.0", Change::Break).1, "2.0.0");
        assert_eq!(suggested("1.2.0", Change::Addition).1, "1.3.0");
        assert_eq!(
            suggested("1.0.0-rc.1", Change::Break),
            ("1.0.0 1.0.1 1.1.0 2.0.0".to_owned(), "1.0.0".to_owned())
        );
    }

    #[test]
    fn versions_order_as_semver() {
        let order = [
            "0.0.3",
            "0.0.4-alpha",
            "0.0.4-alpha.1",
            "0.0.4-alpha.beta",
            "0.0.4-rc.2",
            "0.0.4-rc.10",
            "0.0.4",
            "0.1.0",
        ];
        for pair in order.windows(2) {
            let (lower, higher) = (Version::parse(pair[0]), Version::parse(pair[1]));
            assert!(
                lower.unwrap() < higher.unwrap(),
                "{} < {}",
                pair[0],
                pair[1]
            );
        }
        for invalid in ["0.0", "00.1.0", "0.0.4-", "0.0.4-rc..1", "0.0.4+build"] {
            assert!(Version::parse(invalid).is_err(), "{invalid}");
        }
    }
}
