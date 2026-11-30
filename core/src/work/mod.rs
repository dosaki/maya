//! My Work: the to-do list of action items shared across the user's Mayas.

pub mod action;
pub mod store;
pub mod inbox;
pub mod origin;

use serde::{Deserialize, Serialize};

/// What the main sends its assistants and the phone for their To do
/// section (`Down::Work`): its action items, its pull request and
/// deployment lists with the To do filters applied, what was finished
/// lately, and the forges that failed. Every field may be missing, so a
/// main of another version still reads.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkSnapshot {
    #[serde(default)]
    pub actions: Vec<action::ActionItem>,
    #[serde(default)]
    pub prs: Vec<crate::reviews::ReviewPr>,
    #[serde(default)]
    pub deployments: Vec<crate::deployments::DeploymentRun>,
    #[serde(default)]
    pub recent: Vec<action::RecentDone>,
    #[serde(default)]
    pub errors: Vec<crate::forge::ForgeError>,
    /// The main has checked its deployments at least once, so an empty
    /// list means none wait.
    #[serde(default)]
    pub deployments_checked: bool,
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
            created_at: 1_764_500_000_000 + i as u64,
            updated_at: 1_764_500_000_000 + i as u64,
            closed: None,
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
