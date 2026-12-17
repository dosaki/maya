//! My Work: the to-do list of action items shared across the user's Mayas.

pub mod action;
pub mod due;
pub mod reminder;
pub mod store;
pub mod inbox;
pub mod origin;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What the main sends its assistants and the phone for their To do
/// section (`Down::Work`): its action items, its pull request and
/// deployment lists with the To do filters applied, what was finished
/// lately, and the forges that failed.
///
/// A main of another version still reads: a missing field is empty, an
/// unknown field is ignored, and a row this Maya cannot read (a newer
/// main's new reason, wait or forge, a field it no longer sends) is left
/// out of its list, not the whole snapshot. How many were left out is
/// logged once per snapshot.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase", from = "RawWorkSnapshot")]
pub struct WorkSnapshot {
    pub actions: Vec<action::ActionItem>,
    pub prs: Vec<crate::reviews::ReviewPr>,
    pub deployments: Vec<crate::deployments::DeploymentRun>,
    pub recent: Vec<action::RecentDone>,
    pub errors: Vec<crate::forge::ForgeError>,
    /// The main has checked its deployments at least once, so an empty
    /// list means none wait.
    pub deployments_checked: bool,
}

/// A snapshot as it came, each list still unread.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct RawWorkSnapshot {
    actions: Value,
    prs: Value,
    deployments: Value,
    recent: Value,
    errors: Value,
    deployments_checked: bool,
}

/// The rows of `list` this Maya can read; `skipped` counts the rest. A
/// value that is not a list reads as none, its absence too.
fn readable<T: DeserializeOwned>(list: Value, skipped: &mut usize) -> Vec<T> {
    let Value::Array(rows) = list else {
        *skipped += usize::from(!list.is_null());
        return vec![];
    };
    let total = rows.len();
    let read: Vec<T> = rows.into_iter().filter_map(|r| serde_json::from_value(r).ok()).collect();
    *skipped += total - read.len();
    read
}

impl RawWorkSnapshot {
    /// The snapshot, and how many rows (or lists) it left out.
    fn read(self) -> (WorkSnapshot, usize) {
        let mut skipped = 0;
        let snap = WorkSnapshot {
            actions: readable(self.actions, &mut skipped),
            prs: readable(self.prs, &mut skipped),
            deployments: readable(self.deployments, &mut skipped),
            recent: readable(self.recent, &mut skipped),
            errors: readable(self.errors, &mut skipped),
            deployments_checked: self.deployments_checked,
        };
        (snap, skipped)
    }
}

impl From<RawWorkSnapshot> for WorkSnapshot {
    fn from(raw: RawWorkSnapshot) -> Self {
        let (snap, skipped) = raw.read();
        if skipped > 0 {
            crate::log::line("network", format!("main: left out {skipped} My Work rows this Maya cannot read"));
        }
        snap
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{pr, run, snapshot};
    use super::*;

    fn read(text: &str) -> (WorkSnapshot, usize) {
        serde_json::from_str::<RawWorkSnapshot>(text).unwrap().read()
    }

    /// `snap` encoded, with `field`'s rows replaced by `rows`.
    fn with_rows(snap: &WorkSnapshot, field: &str, rows: Vec<Value>) -> String {
        let mut v = serde_json::to_value(snap).unwrap();
        v[field] = Value::Array(rows);
        v.to_string()
    }

    #[test]
    fn a_pr_with_a_reason_this_maya_does_not_know_is_left_out_alone() {
        let good = serde_json::to_value(pr(451)).unwrap();
        let mut newer = serde_json::to_value(pr(452)).unwrap();
        newer["reasons"] = serde_json::json!(["mentioned"]);
        let text = with_rows(&snapshot(2), "prs", vec![good, newer]);
        let (snap, skipped) = read(&text);
        assert_eq!(snap.prs, [pr(451)]);
        assert_eq!(snap.actions.len(), 2, "the other lists are kept");
        assert_eq!(skipped, 1);
        // The same through the frame's own decoding.
        let frame = format!(r#"{{"type":"work",{}"#, &text[1..]);
        let Ok(crate::net::protocol::Down::Work(got)) = crate::net::protocol::decode_down(&frame) else { panic!("the frame decodes") };
        assert_eq!(got.prs, [pr(451)]);
    }

    #[test]
    fn a_deployment_with_a_wait_this_maya_does_not_know_is_left_out_alone() {
        let good = serde_json::to_value(run(99)).unwrap();
        let mut newer = serde_json::to_value(run(100)).unwrap();
        newer["wait"] = serde_json::json!({"kind": "scheduled", "at": "2026-12-01T09:00:00Z"});
        let text = with_rows(&snapshot(1), "deployments", vec![good, newer]);
        let (snap, skipped) = read(&text);
        assert_eq!(snap.deployments, [run(99)]);
        assert_eq!(skipped, 1);
        // The same through the frame's own decoding.
        assert_eq!(serde_json::from_str::<WorkSnapshot>(&text).unwrap().deployments, [run(99)]);
    }

    #[test]
    fn unknown_and_missing_fields_and_a_list_that_is_not_one() {
        let mut v = serde_json::to_value(snapshot(1)).unwrap();
        v["somethingNew"] = serde_json::json!({"x": 1});
        let (snap, skipped) = read(&v.to_string());
        assert_eq!(snap, snapshot(1), "an unknown field is ignored");
        assert_eq!(skipped, 0);
        assert_eq!(read("{}"), (WorkSnapshot::default(), 0), "missing fields are empty");
        let (snap, skipped) = read(r#"{"prs":{"not":"a list"},"deploymentsChecked":true}"#);
        assert!(snap.prs.is_empty() && snap.deployments_checked);
        assert_eq!(skipped, 1);
    }

    #[test]
    fn a_snapshot_round_trips_unchanged() {
        let snap = snapshot(3);
        assert_eq!(serde_json::from_str::<WorkSnapshot>(&serde_json::to_string(&snap).unwrap()).unwrap(), snap);
    }
}

/// Snapshots for the protocol's tests: `n` action items with realistic
/// sizes, plus a pull request, a deployment, a finished line and an error.
#[cfg(test)]
pub(crate) mod testing {
    use super::action::{ActionItem, CreatedBy, RecentDone, RecentKind, Source};
    use super::WorkSnapshot;
    use crate::config::GitProvider;
    use crate::deployments::{DeploymentRun, Environment, RunWait};
    use crate::forge::ForgeError;
    use crate::model::Harness;
    use crate::reviews::{Reason, ReviewPr};

    pub(crate) fn pr(number: u64) -> ReviewPr {
        ReviewPr { number, forge: GitProvider::Github, repo: "Org/bedrock".into(), title: "Make the deploy key rotate".into(), author: "jane".into(), url: format!("https://github.com/Org/bedrock/pull/{number}"), is_draft: false, updated_at: "2026-11-30T10:00:00Z".into(), reasons: vec![Reason::Review], my_review: None, pr_review: None, pr_reviewers: vec![], reviewers: vec![], copilot: None, behind_by: Some(2), base_ref: "main".into(), head_oid: "abc123".into(), ssh_url: None, https_url: None }
    }

    pub(crate) fn run(run_id: u64) -> DeploymentRun {
        DeploymentRun { repo: "Org/bedrock".into(), run_id, run_number: 7, workflow: "Deploy".into(), branch: "main".into(), sha: "abc123".into(), title: "fix: rotate the key".into(), actor: "jane".into(), url: format!("https://github.com/Org/bedrock/actions/runs/{run_id}"), since: "2026-11-30T10:00:00Z".into(), wait: RunWait::Approval { environments: vec![Environment { id: 11, name: "production".into() }] } }
    }

    pub(crate) fn item(i: usize) -> ActionItem {
        ActionItem {
            id: format!("item-{i:04}-aaaaaaaaaaaa"),
            title: format!("Check the rotated deploy key works on staging before Friday ({i})"),
            detail: Some("The old key stops working at midnight. Run the smoke tests against staging, then confirm in the channel that the new key is in the vault and the old one is revoked. ".repeat(2)),
            link: Some(format!("https://github.com/Org/bedrock/pull/{i}")),
            source: Some(Source { machine: "desk".into(), dir: "/Users/someone/dev/bedrock".into(), harness: Harness::ClaudeCode, session: Some("0f8d2c1e-5b7a-4c3d-9e2f-1a2b3c4d5e6f".into()), label: Some("bedrock: key rotation".into()) }),
            created_by: CreatedBy::Agent { harness: Harness::ClaudeCode, label: Some("bedrock: key rotation".into()) },
            title_by: CreatedBy::Agent { harness: Harness::ClaudeCode, label: Some("bedrock: key rotation".into()) },
            created_at: 1_764_500_000_000 + i as u64,
            updated_at: 1_764_500_000_000 + i as u64,
            closed: None,
            due: None,
        }
    }

    pub(crate) fn snapshot(n: usize) -> WorkSnapshot {
        WorkSnapshot {
            actions: (0..n).map(item).collect(),
            prs: vec![pr(451)],
            deployments: vec![run(99)],
            recent: vec![RecentDone { kind: RecentKind::Review, key: "github:Org/bedrock#450".into(), title: "Old PR".into(), line: "Org/bedrock#450".into(), why: "merged".into(), at: 1_764_500_000_000 }],
            errors: vec![ForgeError { forge: GitProvider::Gitlab, message: "GitLab refused the token.".into() }],
            deployments_checked: true,
        }
    }
}
