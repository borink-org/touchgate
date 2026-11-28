//! `touchgate status --json`, which prints where the release of the default
//! branch is, as origin has it, for another program to read.

use std::process::Command;

use serde_json::{Value, json};

use crate::approval;
use crate::changelog::{self, Changelog};
use crate::github::{self, Repository};
use crate::version::{Date, Version};

/// Where the release of the default branch is.
struct ReleaseStatus {
    repository: Repository,
    /// The commit of the default branch, as fetched.
    commit: String,
    /// The commit of `publish`, as fetched.
    workflow_commit: String,
    /// The non-blank lines under `## Unreleased`, with their headings.
    unreleased: Vec<String>,
    /// The newest release in the changelog, if there is one.
    newest: Option<NewestRelease>,
}

/// The newest release in the changelog.
struct NewestRelease {
    version: Version,
    date: Date,
    /// Whether the tag of its release exists.
    released: bool,
    /// Whether its date admits an approval now, as `touchgate approve` and
    /// `touchgate verify` check it.
    approvable: bool,
}

/// Fetches the default branch, its tags and `publish`, and prints where the
/// release of the default branch is, as one JSON document.
pub fn print_status_json() -> Result<(), Vec<String>> {
    println!("{}", status_value(&read_status()?));
    Ok(())
}

fn read_status() -> Result<ReleaseStatus, Vec<String>> {
    let repository = Repository::of_checkout().map_err(|error| vec![error])?;
    let tracking = crate::fetch_release_refs(&repository)?;
    let text = crate::run(Command::new("git").args(["show", &format!("{tracking}:CHANGELOG.md")]))?;
    let changelog = Changelog::parse(&text)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| vec![error.to_string()])?
        .as_secs() as i64;
    let newest = match changelog.newest_release() {
        Some((version, date)) => Some(NewestRelease {
            version: version.clone(),
            date,
            released: github::is_released(version).map_err(|error| vec![error])?,
            approvable: approval::check_release_date(version, date, now).is_ok(),
        }),
        None => None,
    };
    let revision = |name: &str| -> Result<String, Vec<String>> {
        Ok(
            crate::run(Command::new("git").args(["rev-parse", "--verify", name]))?
                .trim()
                .to_owned(),
        )
    };
    Ok(ReleaseStatus {
        commit: revision(&tracking)?,
        workflow_commit: revision("refs/remotes/origin/publish")?,
        unreleased: changelog::unreleased_lines(&text)
            .into_iter()
            .map(str::to_owned)
            .collect(),
        newest,
        repository,
    })
}

/// Returns `status` as the JSON document that `touchgate status --json`
/// prints.
fn status_value(status: &ReleaseStatus) -> Value {
    json!({
        "repository": status.repository.name,
        "default_branch": status.repository.default_branch,
        "commit": status.commit,
        "workflow_commit": status.workflow_commit,
        "unreleased": status.unreleased,
        "newest": status.newest.as_ref().map(|newest| json!({
            "version": newest.version.to_string(),
            "date": newest.date.to_string(),
            "released": newest.released,
            "approvable": newest.approvable,
        })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_status_as_json() {
        let status = ReleaseStatus {
            repository: Repository {
                name: "o/r".to_owned(),
                default_branch: "main".to_owned(),
            },
            commit: "c".repeat(40),
            workflow_commit: "w".repeat(40),
            unreleased: vec!["### Added".to_owned(), "- A flag.".to_owned()],
            newest: Some(NewestRelease {
                version: Version::parse("0.3.0").unwrap(),
                date: Date::parse("2026-11-14").unwrap(),
                released: true,
                approvable: false,
            }),
        };
        assert_eq!(
            status_value(&status),
            json!({
                "repository": "o/r",
                "default_branch": "main",
                "commit": "c".repeat(40),
                "workflow_commit": "w".repeat(40),
                "unreleased": ["### Added", "- A flag."],
                "newest": {
                    "version": "0.3.0",
                    "date": "2026-11-14",
                    "released": true,
                    "approvable": false,
                },
            })
        );
        let first = ReleaseStatus {
            newest: None,
            ..status
        };
        assert_eq!(status_value(&first)["newest"], Value::Null);
    }
}
