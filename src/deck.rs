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

use crate::approval;
use crate::changelog::{self, Changelog};
use crate::github::{self, Repository};
use crate::version::{Change, Date, Version};

/// The seconds after which deck describes the release again. Each
/// `describe` fetches.
const REFRESH_AFTER: u64 = 120;

/// The seconds after an approval during which deck looks for its release
/// run every few seconds.
const WATCH_AFTER_APPROVAL: u64 = 120;

/// The release of the default branch, as origin has it.
struct Release {
    repository: Repository,
    /// The commit of the default branch.
    commit: String,
    /// The commit of `publish`, which the release runs from.
    workflow_commit: String,
    position: ReleasePosition,
}

/// Where the release of the default branch is.
enum ReleasePosition {
    /// Entries are under `## Unreleased`, for a version after `current` to
    /// prepare.
    Unreleased {
        current: Option<Version>,
        /// The lines under `## Unreleased`, with their headings.
        lines: Vec<String>,
        requires_pull_request: bool,
    },
    /// The newest version in the changelog is prepared, and no tag names
    /// it.
    Prepared {
        version: Version,
        date: Date,
        /// Whether the date no longer admits an approval.
        stale: bool,
        /// When the commit was made, in seconds since the Unix epoch. A
        /// release run from after then is this release's.
        committed: i64,
        requires_pull_request: bool,
    },
    /// The newest version in the changelog is tagged.
    Released(Version),
}

/// Prints where the release of the checkout is, for deck.
pub fn describe() -> Result<(), Vec<String>> {
    let located = has_changelog().then(locate_release);
    println!("{}", description(located.as_ref()));
    Ok(())
}

/// Returns whether the working directory is in a git checkout with a
/// `CHANGELOG.md` at its root.
fn has_changelog() -> bool {
    Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .is_some_and(|root| Path::new(&root).join("CHANGELOG.md").is_file())
}

/// Fetches the default branch, its tags and `publish`, and returns where
/// the release of the default branch is.
fn locate_release() -> Result<Release, String> {
    let joined = |errors: Vec<String>| errors.join(" ");
    let git = |args: &[&str]| -> Result<String, String> {
        let text = crate::run(Command::new("git").args(args)).map_err(joined)?;
        Ok(text.trim().to_owned())
    };
    let repository = Repository::of_checkout()?;
    let tracking = crate::fetch_release_refs(&repository).map_err(joined)?;
    let text = git(&["show", &format!("{tracking}:CHANGELOG.md")])?;
    let commit = git(&["rev-parse", "--verify", &tracking])?;
    let changelog = Changelog::parse(&text).map_err(joined)?;
    let newest = changelog.newest_release();
    let unreleased = !changelog::unreleased_entries(&text).is_empty();
    let position = match newest {
        Some((version, _)) if !unreleased && github::is_released(version)? => {
            ReleasePosition::Released(version.clone())
        }
        Some((version, date)) if !unreleased => ReleasePosition::Prepared {
            version: version.clone(),
            date,
            stale: approval::check_release_date(version, date, unix_now()).is_err(),
            committed: git(&["show", "-s", "--format=%ct", &commit])?
                .parse()
                .map_err(|_| format!("git: no time for {commit}"))?,
            requires_pull_request: github::requires_pull_request(&repository.default_branch),
        },
        _ => ReleasePosition::Unreleased {
            current: newest.map(|(version, _)| version.clone()),
            lines: changelog::unreleased_lines(&text)
                .into_iter()
                .map(str::to_owned)
                .collect(),
            requires_pull_request: github::requires_pull_request(&repository.default_branch),
        },
    };
    Ok(Release {
        workflow_commit: git(&["rev-parse", "--verify", "refs/remotes/origin/publish"])?,
        repository,
        commit,
        position,
    })
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}

/// Returns the description of the release that `located` found, or of no
/// release if there is none to look for.
fn description(located: Option<&Result<Release, String>>) -> Value {
    let items = match located {
        None => vec![],
        Some(Err(error)) => vec![json!({
            "id": "release",
            "title": "this checkout",
            "status": error,
            "tone": "failed",
        })],
        Some(Ok(release)) => vec![release_item(release)],
    };
    json!({
        "deck": 1,
        "title": "Release",
        "refresh_after": REFRESH_AFTER,
        "items": items,
    })
}

/// Returns the item of `release`: its state, its details, the features of
/// deck that follow it, and the action it waits for.
fn release_item(release: &Release) -> Value {
    let name = &release.repository.name;
    let default = &release.repository.default_branch;
    let page = |path: &str| format!("https://github.com/{name}/{path}");
    let commit = &release.commit;
    // A release pull request takes the item over while it is open.
    let pull_request = json!({ "feature": "github.pull_request", "head_prefix": "release/" });
    let mut item = json!({
        "id": "release",
        "title": name,
        "link": format!("https://github.com/{name}"),
    });
    let fields = match &release.position {
        ReleasePosition::Unreleased {
            current,
            lines,
            requires_pull_request,
        } => {
            let mut details = vec![json!([
                { "text": "Unreleased", "style": "bold" },
                { "text": " in ", "style": "dim" },
                { "text": "CHANGELOG.md", "style": "dim", "link": page(&format!("blob/{default}/CHANGELOG.md")) },
                { "text": format!(" on {default}"), "style": "dim" },
            ])];
            details.extend(lines.iter().map(|line| {
                let style = if line.starts_with('#') {
                    "accent"
                } else {
                    "plain"
                };
                json!([{ "text": "  " }, { "text": line, "style": style }])
            }));
            json!({
                "status": "entries under ## Unreleased, to prepare",
                "tone": "plain",
                "details": details,
                "features": [pull_request],
                "actions": [prepare_action(current.as_ref(), lines, *requires_pull_request, release)],
            })
        }
        ReleasePosition::Prepared {
            version,
            date,
            stale,
            committed,
            requires_pull_request,
        } => {
            let mut details = vec![
                json!([
                    { "text": "Release   " },
                    { "text": version.to_string(), "style": "accent" },
                    { "text": format!("  dated {date} in "), "style": "dim" },
                    { "text": "CHANGELOG.md", "style": "dim", "link": page(&format!("blob/{commit}/CHANGELOG.md")) },
                ]),
                json!([
                    { "text": "Commit    " },
                    { "text": commit, "style": "accent", "link": page(&format!("commit/{commit}")) },
                ]),
                json!([
                    { "text": "Runs from " },
                    { "text": "publish", "link": page("tree/publish") },
                    { "text": " at " },
                    { "text": release.workflow_commit, "style": "accent", "link": page(&format!("commit/{}", release.workflow_commit)) },
                ]),
            ];
            let mut actions = vec![json!({
                "id": "approve",
                "key": "enter",
                "label": "approve with the security key",
                "when": ["waiting", "failed"],
                "run": ["approve"],
                "watch": WATCH_AFTER_APPROVAL,
            })];
            if *stale {
                details.push(json!([]));
                details.push(json!([{
                    "text": format!("CHANGELOG.md dates {version} {date}, and an approval must come that day or the next, in UTC. Press p to date it anew."),
                    "style": "running",
                }]));
                actions.push(json!({
                    "id": "again",
                    "key": "p",
                    "label": format!("date {version} anew"),
                    "when": ["waiting", "failed"],
                    "run": ["prepare", version.to_string(), "--{landing}"],
                    "worktree": commit,
                    "fields": [landing_field(*requires_pull_request, default)],
                }));
            }
            json!({
                "status": format!("{version} waits for your approval"),
                "tone": "waiting",
                "waiting_for": "permission",
                "details": details,
                "features": [
                    pull_request,
                    {
                        "feature": "github.run",
                        "workflow": "release.yml",
                        "branch": "publish",
                        "event": "workflow_dispatch",
                        "since": committed.to_string(),
                        "label": format!("the release run of {version}"),
                    },
                    { "feature": "git.commits", "commit": commit, "repository": name, "mark": "the commit to release" },
                ],
                "actions": actions,
            })
        }
        ReleasePosition::Released(version) => json!({
            "status": format!("{version} is released"),
            "tone": "passed",
            "details": [[
                { "text": "Release   " },
                { "text": version.to_string(), "style": "accent", "link": page(&format!("releases/tag/v{version}")) },
            ]],
        }),
    };
    if let (Value::Object(item), Value::Object(fields)) = (&mut item, fields) {
        item.extend(fields);
    }
    item
}

/// Returns the action that prepares a version after `current` in a worktree
/// of the release's commit, and lands it: a field for the version, with the
/// one that the `lines` under `## Unreleased` call for picked, and one for
/// the landing.
fn prepare_action(
    current: Option<&Version>,
    lines: &[String],
    requires_pull_request: bool,
    release: &Release,
) -> Value {
    let has = |heading: &str| lines.iter().any(|line| line.trim() == heading);
    let change = if has("### Removed") || has("### Changed") {
        Change::Break
    } else if has("### Added") || has("### Deprecated") {
        Change::Addition
    } else {
        Change::Fix
    };
    let first = Version::parse("0.0.0").expect("0.0.0 is a version");
    let (versions, suggested) = current.unwrap_or(&first).next_versions(change);
    let options: Vec<Value> = versions
        .iter()
        .enumerate()
        .map(|(index, (version, kind))| {
            json!({
                "value": version.to_string(),
                "label": format!("{version}  {kind}"),
                "note": (index == suggested).then_some("suggested"),
            })
        })
        .collect();
    json!({
        "id": "prepare",
        "key": "enter",
        "label": "prepare and land",
        "when": ["plain"],
        "run": ["prepare", "{version}", "--{landing}"],
        "worktree": release.commit,
        "fields": [
            { "id": "version", "label": "Version", "options": options, "default": suggested },
            landing_field(requires_pull_request, &release.repository.default_branch),
        ],
    })
}

/// Returns the field of the way to land: a push to `default`, or a pull
/// request, picked at first if the branch requires one.
fn landing_field(requires_pull_request: bool, default: &str) -> Value {
    json!({
        "id": "landing",
        "label": "Lands by",
        "options": [
            { "value": "push", "label": format!("a push to {default}") },
            { "value": "pull-request", "label": "a pull request from release/<version>" },
        ],
        "default": usize::from(requires_pull_request),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(position: ReleasePosition) -> Release {
        Release {
            repository: Repository {
                name: "o/r".to_owned(),
                default_branch: "main".to_owned(),
            },
            commit: "c".repeat(40),
            workflow_commit: "w".repeat(40),
            position,
        }
    }

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn describes_no_release_outside_a_checkout() {
        assert_eq!(
            description(None),
            json!({ "deck": 1, "title": "Release", "refresh_after": 120, "items": [] })
        );
    }

    #[test]
    fn offers_to_prepare_the_version_the_entries_call_for() {
        let item = release_item(&release(ReleasePosition::Unreleased {
            current: Some(version("0.3.0")),
            lines: vec!["### Added".to_owned(), "- A flag.".to_owned()],
            requires_pull_request: true,
        }));
        assert_eq!(item["tone"], "plain");
        assert_eq!(item["features"][0]["feature"], "github.pull_request");
        assert_eq!(item["details"][2][1]["text"], "- A flag.");
        let action = &item["actions"][0];
        assert_eq!(
            action["run"],
            json!(["prepare", "{version}", "--{landing}"])
        );
        assert_eq!(action["worktree"], "c".repeat(40));
        let versions = &action["fields"][0];
        assert_eq!(versions["options"][1]["value"], "0.4.0");
        assert_eq!(versions["options"][1]["note"], "suggested");
        assert_eq!(versions["default"], 1);
        assert_eq!(action["fields"][1]["default"], 1);
    }

    #[test]
    fn a_prepared_release_waits_for_an_approval_and_its_run() {
        let prepared = |stale| {
            release_item(&release(ReleasePosition::Prepared {
                version: version("0.4.0"),
                date: Date::parse("2026-11-14").unwrap(),
                stale,
                committed: 1_794_659_942,
                requires_pull_request: false,
            }))
        };
        let item = prepared(false);
        assert_eq!(item["status"], "0.4.0 waits for your approval");
        assert_eq!(item["waiting_for"], "permission");
        assert_eq!(item["features"][1]["since"], "1794659942");
        assert_eq!(item["features"][2]["feature"], "git.commits");
        assert_eq!(
            item["actions"],
            json!([{
                "id": "approve",
                "key": "enter",
                "label": "approve with the security key",
                "when": ["waiting", "failed"],
                "run": ["approve"],
                "watch": 120,
            }])
        );
        let stale = prepared(true);
        assert_eq!(
            stale["actions"][1]["run"],
            json!(["prepare", "0.4.0", "--{landing}"])
        );
    }

    #[test]
    fn describes_a_released_version_and_a_failure() {
        let released = release_item(&release(ReleasePosition::Released(version("0.4.0"))));
        assert_eq!(released["tone"], "passed");
        assert_eq!(released.get("actions"), None);
        let failed = description(Some(&Err("gh: not logged in".to_owned())));
        assert_eq!(failed["items"][0]["tone"], "failed");
        assert_eq!(failed["items"][0]["status"], "gh: not logged in");
    }
}
