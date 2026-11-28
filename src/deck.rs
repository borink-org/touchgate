//! `touchgate deck describe` and `touchgate deck run`, in a build with
//! `--features deck`. They report the release of the checkout to deck, and
//! run the command that the release waits for.
//!
//! `describe` prints one JSON document: a title, the seconds after which to
//! ask again, and one item with an ID, a title, a link, a status, a tone and
//! its actions. Outside a checkout with a `CHANGELOG.md` at its root, it
//! prints no items.

use std::io::Write;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use crate::changelog::{self, Changelog};
use crate::github::{self, Repository};
use crate::version::Version;

/// The ID of the one item, the release of the checkout.
const RELEASE_ITEM: &str = "release";

/// The ID of the action that prepares a release, as `touchgate prepare`.
const PREPARE_ACTION: &str = "prepare";

/// The ID of the action that approves a release, as `touchgate approve`.
const APPROVE_ACTION: &str = "approve";

/// The seconds after which deck asks again. Each `describe` fetches.
const REFRESH_AFTER: u64 = 120;

/// Where the release of the default branch is, as origin has it.
#[derive(Debug, PartialEq)]
enum ReleasePosition {
    /// Entries are under `## Unreleased`, for a release to prepare.
    Unreleased,
    /// The newest version in the changelog is prepared, and no tag names
    /// it. It waits for an approval.
    Prepared(Version),
    /// The newest version in the changelog is tagged.
    Released(Version),
}

/// Prints where the release of the checkout is, for deck.
pub fn describe() -> Result<(), Vec<String>> {
    let located = has_changelog().then(locate_release);
    println!("{}", description(located.as_ref()));
    Ok(())
}

/// Runs the action `action` of the item `item`, which deck asks for.
pub fn run(item: &str, action: &str) -> Result<(), Vec<String>> {
    match (item, action) {
        (RELEASE_ITEM, PREPARE_ACTION) => prepare_asked_version(),
        (RELEASE_ITEM, APPROVE_ACTION) => crate::approve(&[]),
        _ => Err(vec![format!("touchgate has no action {action} on {item}")]),
    }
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

/// Fetches the default branch and its tags, and returns the repository and
/// where its release is.
fn locate_release() -> Result<(Repository, ReleasePosition), String> {
    let joined = |errors: Vec<String>| errors.join(" ");
    let repository = Repository::of_checkout()?;
    let tracking = crate::fetch_release_refs(&repository).map_err(joined)?;
    let text = crate::run(Command::new("git").args(["show", &format!("{tracking}:CHANGELOG.md")]))
        .map_err(joined)?;
    if !changelog::unreleased_entries(&text).is_empty() {
        return Ok((repository, ReleasePosition::Unreleased));
    }
    let changelog = Changelog::parse(&text).map_err(joined)?;
    let (version, _) = changelog
        .newest_release()
        .ok_or("CHANGELOG.md has no released section")?;
    let position = if github::is_released(version)? {
        ReleasePosition::Released(version.clone())
    } else {
        ReleasePosition::Prepared(version.clone())
    };
    Ok((repository, position))
}

/// Returns the description of the release that `located` found, or of no
/// release if there is none to look for.
fn description(located: Option<&Result<(Repository, ReleasePosition), String>>) -> Value {
    let items = match located {
        None => vec![],
        Some(Err(error)) => vec![json!({
            "id": RELEASE_ITEM,
            "title": "this checkout",
            "status": error,
            "tone": "failed",
        })],
        Some(Ok((repository, position))) => vec![release_item(repository, position)],
    };
    json!({
        "deck": 1,
        "title": "Release",
        "refresh_after": REFRESH_AFTER,
        "items": items,
    })
}

/// Returns the item of the release of `repository` at `position`, with the
/// action that it waits for.
fn release_item(repository: &Repository, position: &ReleasePosition) -> Value {
    let (status, tone, actions) = match position {
        ReleasePosition::Unreleased => (
            "entries under ## Unreleased, to prepare".to_owned(),
            "plain",
            vec![action(PREPARE_ACTION, "prepare a version")],
        ),
        ReleasePosition::Prepared(version) => (
            format!("{version} waits for your approval"),
            "waiting",
            vec![action(APPROVE_ACTION, "approve with the security key")],
        ),
        ReleasePosition::Released(version) => (format!("{version} is released"), "passed", vec![]),
    };
    let mut item = json!({
        "id": RELEASE_ITEM,
        "title": repository.name,
        "link": format!("https://github.com/{}", repository.name),
        "status": status,
        "tone": tone,
        "actions": actions,
    });
    // A prepared release waits for an approval, which deck passes on to the
    // terminal.
    if let ReleasePosition::Prepared(_) = position {
        item["waiting_for"] = json!("permission");
    }
    item
}

fn action(id: &str, label: &str) -> Value {
    json!({ "id": id, "key": "enter", "label": label })
}

/// Asks for the version to prepare on the terminal, and prepares it in the
/// checkout as `touchgate prepare` does.
fn prepare_asked_version() -> Result<(), Vec<String>> {
    eprint!("The version to prepare, such as 0.4.0: ");
    let _ = std::io::stderr().flush();
    let mut version = String::new();
    std::io::stdin()
        .read_line(&mut version)
        .map_err(|error| vec![format!("reading the version: {error}")])?;
    let version = version.trim();
    if version.is_empty() {
        return Err(vec!["no version given".to_owned()]);
    }
    crate::prepare(version, &[])?;
    eprintln!("Prepared {version}. Commit it and push it to the default branch.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> Repository {
        Repository {
            name: "o/r".to_owned(),
            default_branch: "main".to_owned(),
        }
    }

    fn located(position: ReleasePosition) -> Value {
        description(Some(&Ok((repository(), position))))
    }

    #[test]
    fn describes_no_release_outside_a_checkout() {
        assert_eq!(
            description(None),
            json!({ "deck": 1, "title": "Release", "refresh_after": 120, "items": [] })
        );
    }

    #[test]
    fn offers_what_each_release_waits_for() {
        let version = Version::parse("0.3.0").unwrap();
        let prepared = located(ReleasePosition::Prepared(version.clone()));
        assert_eq!(
            prepared["items"][0],
            json!({
                "id": "release",
                "title": "o/r",
                "link": "https://github.com/o/r",
                "status": "0.3.0 waits for your approval",
                "tone": "waiting",
                "waiting_for": "permission",
                "actions": [{ "id": "approve", "key": "enter", "label": "approve with the security key" }],
            })
        );
        let unreleased = located(ReleasePosition::Unreleased);
        assert_eq!(unreleased["items"][0]["actions"][0]["id"], "prepare");
        assert_eq!(unreleased["items"][0].get("waiting_for"), None);
        let released = located(ReleasePosition::Released(version));
        assert_eq!(released["items"][0]["tone"], "passed");
        assert_eq!(released["items"][0]["actions"], json!([]));
    }

    #[test]
    fn reports_a_failure_as_an_item() {
        let failed = description(Some(&Err("gh: not logged in".to_owned())));
        assert_eq!(failed["items"][0]["tone"], "failed");
        assert_eq!(failed["items"][0]["status"], "gh: not logged in");
    }
}
