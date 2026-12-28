//! The pull request of each branch, from GitHub's own `gh` command. Without it,
//! or outside GitHub, there are none to show.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    number: u64,
    head_ref_name: String,
    state: String,
    is_draft: bool,
    /// From a fork, where a branch of the same name is another branch.
    is_cross_repository: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Pull {
    pub number: u64,
    pub state: &'static str,
}

/// By the name of the branch. None when GitHub could not be asked.
pub fn read(root: &Path) -> Option<BTreeMap<String, Pull>> {
    // The latest of all of them, and the open ones however old they are.
    let (open, all) = std::thread::scope(|scope| {
        let open = scope.spawn(|| list(root, "open"));
        let all = list(root, "all");
        (open.join().ok().flatten(), all)
    });
    let mut found = open?;
    found.extend(all?);
    Some(by_branch(found))
}

fn list(root: &Path, state: &str) -> Option<Vec<Found>> {
    let output = Command::new("gh")
        .args(["pr", "list", "--limit", "100", "--state", state, "--json"])
        .arg("number,headRefName,state,isDraft,isCrossRepository")
        .current_dir(root)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

/// A branch can have had several: the open one counts, or else the latest.
fn by_branch(mut found: Vec<Found>) -> BTreeMap<String, Pull> {
    found.retain(|pull| !pull.is_cross_repository);
    found.sort_by_key(|pull| (pull.state == "OPEN", pull.number));
    found
        .into_iter()
        .map(|pull| {
            let state = match pull.state.as_str() {
                "OPEN" if pull.is_draft => "draft",
                "OPEN" => "open",
                "MERGED" => "merged",
                _ => "closed",
            };
            let number = pull.number;
            (pull.head_ref_name, Pull { number, state })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_one_counts_or_else_the_latest() {
        let found = r#"[
          {"number": 9, "headRefName": "again", "state": "CLOSED", "isDraft": false, "isCrossRepository": false},
          {"number": 4, "headRefName": "again", "state": "OPEN", "isDraft": true, "isCrossRepository": false},
          {"number": 7, "headRefName": "done", "state": "MERGED", "isDraft": false, "isCrossRepository": false},
          {"number": 5, "headRefName": "done", "state": "CLOSED", "isDraft": false, "isCrossRepository": false},
          {"number": 8, "headRefName": "main", "state": "OPEN", "isDraft": false, "isCrossRepository": true}
        ]"#;
        let pulls = by_branch(serde_json::from_str(found).unwrap());
        let pulls: Vec<_> = pulls
            .iter()
            .map(|(branch, pull)| (branch.as_str(), pull.number, pull.state))
            .collect();
        assert_eq!(pulls, [("again", 4, "draft"), ("done", 7, "merged")]);
    }
}
