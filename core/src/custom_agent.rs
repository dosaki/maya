//! An agent the user runs through their own shell command, such as
//! `claude-max`, and the kind of agent it is.

use crate::model::Harness;
use serde::{Deserialize, Serialize};

/// The kinds a custom agent can be: the agents Maya can drive from a command.
pub const KINDS: [Harness; 5] = [Harness::ClaudeCode, Harness::Codex, Harness::Grok, Harness::Kiro, Harness::Antigravity];

/// A shell command (an alias, a function or a script) that starts an agent
/// of `kind`. Kept per machine in that machine's config.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgent {
    /// `agent-<n>`: what a session or the brain names it by.
    #[serde(default)]
    pub id: String,
    /// Run through the user's interactive shell, with the agent's arguments after it.
    #[serde(default)]
    pub command: String,
    pub kind: Harness,
    /// The config folder the command points the agent at, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
}

impl CustomAgent {
    /// The command and its kind, as `claude-max · Claude Code`.
    pub fn label(&self) -> String {
        format!("{} · {}", self.command, crate::launch::label(self.kind))
    }
}
