//! `touchgate deck describe`, in a build with `--features deck`. It prints
//! the release of the checkout as the JSON of deck's plugin protocol. deck's
//! features follow the release's pull request, its run and its commits, and
//! its actions are touchgate commands, which deck runs on the terminal.
//!
//! Outside a checkout with a `CHANGELOG.md` at its root, it describes no
//! items.

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use crate::changelog::{self, Changelog};
use crate::github::{self, Repository};
use crate::version::{self, Date, Version};
use crate::{PUBLISH_TRACKING, approval, commit_of, fetch_release_refs, run};

/// The release of the default branch, as origin has it.
struct Release {
    repository: Repository,
    /// The commit of the default branch.
    commit: String,
    /// The commit of `publish`, which the release runs from.
    workflow_commit: String,
    stage: Stage,
}

/// Where the release of the default branch is.
enum Stage {
    /// Entries are under `## Unreleased`: their lines, with headings, and
    /// the versions to prepare with the index of the one they call for.
    Unreleased {
        lines: Vec<String>,
        versions: (Vec<(Version, &'static str)>, usize),
    },
    /// The newest version in the changelog is prepared, and no tag names
    /// it.
    Prepared {
        version: Version,
        date: Date,
        /// Why an approval would refuse the date, if it would.
        stale: Option<String>,
        /// When the commit was made, in seconds since the Unix epoch. A
        /// release run from after then is this release's.
        committed: i64,
    },
    /// The newest version in the changelog is tagged.
    Released(Version),
}

/// Prints where the release of the checkout is, for deck.
pub fn describe() -> Result<(), Vec<String>> {
    let items = match has_changelog().then(locate_release) {
        None => vec![],
        Some(Ok(release)) => vec![release.item()],
        Some(Err(errors)) => vec![json!({
            "id": "release",
            "title": "this checkout",
            "status": errors.join(" "),
            "tone": "failed",
        })],
    };
    let description = json!({
        "deck": 1,
        "title": "Release",
        // Each describe fetches, so deck asks again only every two minutes.
        "refresh_after": 120,
        "items": items,
    });
    println!("{description}");
    Ok(())
}

/// Returns whether the working directory is in a git checkout with a
/// `CHANGELOG.md` at its root.
fn has_changelog() -> bool {
    run(Command::new("git").args(["rev-parse", "--show-toplevel"]))
        .is_ok_and(|root| Path::new(root.trim_end()).join("CHANGELOG.md").is_file())
}

/// Fetches the default branch, its tags and `publish`, and returns where
/// the release of the default branch is.
fn locate_release() -> Result<Release, Vec<String>> {
    let one = |error| vec![error];
    let repository = Repository::of_checkout().map_err(one)?;
    let commit = commit_of(&fetch_release_refs(&repository)?)?;
    let text = run(Command::new("git").args(["show", &format!("{commit}:CHANGELOG.md")]))?;
    let changelog = Changelog::parse(&text)?;
    let unreleased = !changelog::unreleased_entries(&text).is_empty();
    let stage = match changelog.newest_release() {
        Some((version, _)) if !unreleased && github::is_released(version).map_err(one)? => {
            Stage::Released(version.clone())
        }
        Some((version, date)) if !unreleased => Stage::Prepared {
            version: version.clone(),
            date,
            stale: approval::check_release_date(version, date, version::unix_time().map_err(one)?)
                .err(),
            committed: run(Command::new("git").args(["show", "-s", "--format=%ct", &commit]))?
                .trim_end()
                .parse()
                .map_err(|_| vec![format!("git: no time for {commit}")])?,
        },
        newest => Stage::Unreleased {
            lines: changelog::unreleased_lines(&text)
                .into_iter()
                .map(str::to_owned)
                .collect(),
            versions: match newest {
                Some((version, _)) => version.clone(),
                None => Version::parse("0.0.0").map_err(one)?,
            }
            .next_versions(changelog::unreleased_change(&text)),
        },
    };
    Ok(Release {
        workflow_commit: commit_of(PUBLISH_TRACKING)?,
        repository,
        commit,
        stage,
    })
}

impl Release {
    /// Returns the item of the release: its state, its details, the features
    /// of deck that follow it, and the actions it waits for.
    fn item(&self) -> Value {
        let mut item = match &self.stage {
            Stage::Unreleased { lines, versions } => self.unreleased(lines, versions),
            Stage::Prepared {
                version,
                date,
                stale,
                committed,
            } => self.prepared(version, *date, stale.as_deref(), *committed),
            Stage::Released(version) => json!({
                "status": format!("{version} is released"),
                "tone": "passed",
                "details": [["Release   ", self.link(version, &format!("releases/tag/v{version}"))]],
            }),
        };
        item["id"] = json!("release");
        item["title"] = json!(self.repository.name);
        item["link"] = json!(self.page(""));
        item
    }

    fn unreleased(&self, lines: &[String], versions: &(Vec<(Version, &str)>, usize)) -> Value {
        let (versions, suggested) = versions;
        let options: Vec<Value> = versions
            .iter()
            .enumerate()
            .map(|(index, (version, kind))| {
                let note = if index == *suggested {
                    format!("{kind}, suggested")
                } else {
                    kind.to_string()
                };
                json!({ "value": version.to_string(), "note": note })
            })
            .collect();
        let details: Vec<Value> = lines
            .iter()
            .map(|line| match line.starts_with('#') {
                true => json!([{ "text": line, "style": "accent" }]),
                false => json!([line]),
            })
            .collect();
        let mut prepare = self.prepare_action(
            "prepare",
            "enter",
            "prepare and land",
            "{version}",
            &["plain"],
        );
        prepare["fields"] = json!([{
            "id": "version",
            "label": "Version",
            "options": options,
            "default": suggested,
        }]);
        json!({
            "status": "entries under ## Unreleased, to prepare",
            "details": details,
            // A release pull request takes the item over while it is open.
            "features": [{ "feature": "github.pull_request", "head_prefix": "release/" }],
            "actions": [prepare],
        })
    }

    fn prepared(
        &self,
        version: &Version,
        date: Date,
        stale: Option<&str>,
        committed: i64,
    ) -> Value {
        let changelog = self.link(
            "CHANGELOG.md",
            &format!("blob/{}/CHANGELOG.md", self.commit),
        );
        let mut details = vec![
            json!(["Release   ", { "text": version.to_string(), "style": "accent" }, format!("  dated {date} in "), changelog]),
            json!(["Commit    ", self.commit_link(&self.commit)]),
            json!([
                "Runs from ",
                self.link("publish", "tree/publish"),
                " at ",
                self.commit_link(&self.workflow_commit)
            ]),
        ];
        let mut actions = vec![json!({
            "id": "approve",
            "key": "enter",
            "label": "approve with the security key",
            "when": ["waiting", "failed"],
            "run": ["approve"],
            // deck looks for the release run every few seconds meanwhile.
            "watch": 120,
        })];
        if let Some(stale) = stale {
            details.extend([json!([]), json!([{ "text": stale, "style": "running" }])]);
            let label = format!("date {version} anew");
            actions.push(self.prepare_action(
                "again",
                "p",
                &label,
                &version.to_string(),
                &["waiting", "failed"],
            ));
        }
        json!({
            "status": format!("{version} waits for your approval"),
            "tone": "waiting",
            "waiting_for": "permission",
            "details": details,
            "features": [
                { "feature": "github.pull_request", "head_prefix": "release/" },
                {
                    "feature": "github.run",
                    "workflow": "release.yml",
                    "branch": "publish",
                    "event": "workflow_dispatch",
                    "since": committed.to_string(),
                    "label": format!("the release run of {version}"),
                },
                {
                    "feature": "git.commits",
                    "commit": self.commit,
                    "repository": self.repository.name,
                    "mark": "the commit to release",
                },
            ],
            "actions": actions,
        })
    }

    /// Returns an action that prepares `version` in a worktree of the
    /// release's commit, and lands it as `touchgate prepare --land` does.
    fn prepare_action(
        &self,
        id: &str,
        key: &str,
        label: &str,
        version: &str,
        when: &[&str],
    ) -> Value {
        json!({
            "id": id,
            "key": key,
            "label": label,
            "when": when,
            "run": ["prepare", version, "--land"],
            "worktree": self.commit,
        })
    }

    /// Returns a span of `text` that links to `path` among the repository's
    /// pages on GitHub.
    fn link(&self, text: impl ToString, path: &str) -> Value {
        json!({ "text": text.to_string(), "style": "accent", "link": self.page(path) })
    }

    fn commit_link(&self, commit: &str) -> Value {
        self.link(commit, &format!("commit/{commit}"))
    }

    /// Returns the URL of `path` among the repository's pages on GitHub.
    fn page(&self, path: &str) -> String {
        format!("https://github.com/{}/{path}", self.repository.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(stage: Stage) -> Release {
        Release {
            repository: Repository {
                name: "o/r".to_owned(),
                default_branch: "main".to_owned(),
            },
            commit: "c".repeat(40),
            workflow_commit: "w".repeat(40),
            stage,
        }
    }

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn prepared(stale: Option<&str>) -> Value {
        release(Stage::Prepared {
            version: version("0.4.0"),
            date: Date::parse("2026-11-14").unwrap(),
            stale: stale.map(str::to_owned),
            committed: 1_794_659_942,
        })
        .item()
    }

    #[test]
    fn offers_to_prepare_the_version_the_entries_call_for() {
        let item = release(Stage::Unreleased {
            lines: vec!["### Added".to_owned(), "- A flag.".to_owned()],
            versions: version("0.3.0").next_versions(version::Change::Addition),
        })
        .item();
        assert_eq!(item["id"], "release");
        assert_eq!(item["features"][0]["feature"], "github.pull_request");
        assert_eq!(item["details"][1], json!(["- A flag."]));
        let action = &item["actions"][0];
        assert_eq!(action["run"], json!(["prepare", "{version}", "--land"]));
        assert_eq!(action["worktree"], "c".repeat(40));
        let versions = &action["fields"][0];
        assert_eq!(
            versions["options"][1],
            json!({ "value": "0.4.0", "note": "minor, suggested" })
        );
        assert_eq!(versions["default"], 1);
    }

    #[test]
    fn a_prepared_release_waits_for_an_approval_and_its_run() {
        let item = prepared(None);
        assert_eq!(item["status"], "0.4.0 waits for your approval");
        assert_eq!(item["tone"], "waiting");
        assert_eq!(item["features"][1]["since"], "1794659942");
        assert_eq!(item["features"][2]["feature"], "git.commits");
        assert_eq!(item["actions"].as_array().unwrap().len(), 1);
        assert_eq!(item["actions"][0]["run"], json!(["approve"]));
        let stale = prepared(Some("CHANGELOG.md dates 0.4.0 2026-11-14"));
        assert_eq!(
            stale["details"][4][0]["text"],
            "CHANGELOG.md dates 0.4.0 2026-11-14"
        );
        assert_eq!(
            stale["actions"][1]["run"],
            json!(["prepare", "0.4.0", "--land"])
        );
    }

    #[test]
    fn describes_a_released_version() {
        let item = release(Stage::Released(version("0.4.0"))).item();
        assert_eq!(item["tone"], "passed");
        assert_eq!(item["actions"], Value::Null);
    }
}
