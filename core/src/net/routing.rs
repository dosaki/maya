//! What a main does with a session command bound for an assistant: the
//! helpers the desktop app and the phone share. Sending itself is
//! `server::send_command_with`; this is what wraps the arguments.

use super::protocol::Attachment;
use super::NetworkStatus;
use crate::agents::{self, AgentInfo};
use crate::config::NewSessionTerminal;
use crate::custom_agent::CustomAgent;
use crate::launch::LaunchOptions;
use crate::terminal_choice::{check_pick, TerminalChoices};
use crate::model::Harness;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How long a main waits for a command's result from an assistant.
pub const ROUTE_TIMEOUT: Duration = Duration::from_secs(30);

/// What a session's command list answers when its machine never sent its
/// commands: its Maya predates them and would not know `ListCommands`.
pub const NO_COMMANDS: &str = "That machine's Maya is too old to list its commands.";

/// What an image request answers when its machine's Maya predates images.
pub const NO_IMAGES: &str = "That machine's Maya is too old to show images.";
/// What a replies request answers when its machine's Maya predates replies.
pub const NO_REPLIES: &str = "That Maya is too old to send replies.";

/// The command must fit in one frame: one file, and all of them together.
const MAX_BYTES: u64 = 20 * 1024 * 1024;

/// What the Machine pickers show: each paired assistant's display name,
/// host and platform, and whether it is connected now.
#[derive(Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MachineInfo {
    pub name: String,
    pub hostname: String,
    pub platform: String,
    pub connected: bool,
}

/// The agents a machine can start, whether its Maya takes a session name
/// (an older one ignores names), and whether it starts a session in a
/// worktree when asked.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentsReply {
    pub agents: Vec<AgentInfo>,
    pub names: bool,
    /// An older main sends none: it cannot start a worktree.
    #[serde(default)]
    pub worktrees: bool,
    /// The terminals the machine opens a session in; an older Maya sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminals: Option<TerminalChoices>,
    /// The machine's custom agents; an older Maya sends none, and cannot start one.
    #[serde(default)]
    pub custom: Vec<CustomAgent>,
    /// Whether the machine resumes with a custom agent; an older Maya does not.
    #[serde(default)]
    pub custom_resume: bool,
}

/// Reads and base64-encodes local files for a remote reply's attachments;
/// refuses a missing file, one over 20 MB, or files over 20 MB together.
/// `name` on each `Attachment` is the path exactly as given, since the
/// assistant matches on it.
pub fn remote_attachments(paths: &[String]) -> Result<Vec<Attachment>, String> {
    let mut total = 0u64;
    for p in paths {
        let meta = std::fs::metadata(p).map_err(|_| format!("Attachment not found: {p}"))?;
        if meta.len() > MAX_BYTES {
            return Err("The file is too large (over 20 MB).".into());
        }
        total += meta.len();
    }
    if total > MAX_BYTES {
        return Err("Attachments total more than 20 MB.".into());
    }
    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        let bytes = std::fs::read(p).map_err(|_| format!("Attachment not found: {p}"))?;
        out.push(Attachment { name: p.clone(), bytes: base64::engine::general_purpose::STANDARD.encode(bytes) });
    }
    Ok(out)
}

/// A remote that reports no agents runs an older Maya: it starts only
/// Claude Code and ignores a name. Locally, `local_list` is asked and a
/// worktree is always possible; a remote says so in `remote_worktrees`.
/// `custom` is the machine's custom agents: the config's locally, the
/// board's for a remote (empty for an older Maya). `custom_resume` is true
/// locally and the cap's presence for a remote.
pub fn agents_reply(local: bool, remote: Option<Vec<AgentInfo>>, remote_worktrees: bool, terminals: Option<TerminalChoices>, local_list: impl FnOnce() -> Vec<AgentInfo>, custom: Vec<CustomAgent>, custom_resume: bool) -> AgentsReply {
    if local {
        return AgentsReply { agents: local_list(), names: true, worktrees: true, terminals, custom, custom_resume };
    }
    match remote {
        Some(agents) => AgentsReply { agents, names: true, worktrees: remote_worktrees, terminals, custom, custom_resume },
        None => AgentsReply { agents: vec![agents::claude()], names: false, worktrees: remote_worktrees, terminals, custom, custom_resume },
    }
}

/// Whether `machine` can start what `options` ask for: a custom agent it
/// lists (whose kind's own binary it need not have: the remote checks the
/// kind itself), else a built-in agent it has installed.
pub fn check_remote_start(options: &LaunchOptions, remote_agents: &Option<Vec<AgentInfo>>, remote_custom: &Option<Vec<CustomAgent>>, machine: &str) -> Result<(), String> {
    match options.custom.as_deref() {
        Some(id) => check_remote_custom(Some(id), remote_custom, machine),
        None => check_remote_agent(options.agent, remote_agents, machine),
    }
}

/// An older Maya drops the custom agent and starts the built-in one: refuse instead.
pub fn check_remote_custom(custom: Option<&str>, remote: &Option<Vec<CustomAgent>>, machine: &str) -> Result<(), String> {
    let Some(id) = custom else { return Ok(()) };
    match remote {
        None => Err(format!("{machine} runs an older Maya that cannot start custom agents.")),
        Some(list) if !list.iter().any(|a| a.id == id) => Err(format!("That custom agent is not on {machine}.")),
        Some(_) => Ok(()),
    }
}

/// An older Maya ignores `custom` in a Resume and reads `~/.claude`: refuse instead.
pub fn check_remote_resume(custom: Option<&str>, remote_custom: &Option<Vec<CustomAgent>>, can: bool, machine: &str) -> Result<(), String> {
    if custom.is_none() {
        return Ok(());
    }
    if !can {
        return Err(format!("{machine} runs an older Maya that cannot resume with custom agents."));
    }
    check_remote_custom(custom, remote_custom, machine)
}

/// An older Maya ignores the agent and starts Claude Code: refuse instead.
pub fn check_remote_agent(agent: Harness, remote: &Option<Vec<AgentInfo>>, machine: &str) -> Result<(), String> {
    match remote {
        None if agent != Harness::ClaudeCode => Err(format!("{machine} runs an older Maya that can only start Claude Code.")),
        Some(list) if !list.iter().any(|a| a.harness == agent) => Err(format!("That agent is not installed on {machine}.")),
        _ => Ok(()),
    }
}

/// An older Maya drops the worktree option and starts on the shared branch: refuse instead.
pub fn check_remote_worktree(options: &LaunchOptions, worktrees: bool, machine: &str) -> Result<(), String> {
    if options.worktree && !worktrees {
        return Err(format!("{machine} runs an older Maya that cannot start a session in a worktree."));
    }
    Ok(())
}

/// An older Maya announces no terminals and opens in its own setting: refuse a pick instead.
/// A machine that is not connected announces nothing, so say that first.
pub fn check_remote_terminal(pick: Option<NewSessionTerminal>, remote: &Option<TerminalChoices>, connected: bool, machine: &str) -> Result<(), String> {
    if pick.is_some() && !connected {
        return Err(format!("{machine} is not connected"));
    }
    match remote {
        None if pick.is_some() => Err(format!("{machine} runs an older Maya that cannot pick the terminal.")),
        None => Ok(()),
        Some(choices) => check_pick(pick, choices, machine),
    }
}

/// Before a session's command list goes to its machine: a connected machine
/// that never sent its commands runs an older Maya, so say so at once. One
/// that is not connected gets the usual routing error, not this one.
pub fn check_remote_commands(boards: &[super::merge::RemoteBoard], machine: &str) -> Result<(), String> {
    if super::merge::is_connected(boards, machine) && super::merge::commands_of(boards, machine).is_none() {
        return Err(NO_COMMANDS.into());
    }
    Ok(())
}

/// Before an image request goes to a machine: a connected machine whose Maya
/// never announced `CAP_IMAGES` would not know it. One that is not connected
/// gets the usual routing error, not this one.
pub fn check_remote_images(boards: &[super::merge::RemoteBoard], machine: &str) -> Result<(), String> {
    if super::merge::is_connected(boards, machine) && !super::merge::images_of(boards, machine) {
        return Err(NO_IMAGES.into());
    }
    Ok(())
}

/// Before a replies request goes to a machine: a connected machine whose Maya
/// never announced `CAP_REPLIES` would not know it. One that is not connected
/// gets the usual routing error, not this one.
pub fn check_remote_replies(boards: &[super::merge::RemoteBoard], machine: &str) -> Result<(), String> {
    if super::merge::is_connected(boards, machine) && !super::merge::replies_of(boards, machine) {
        return Err(NO_REPLIES.into());
    }
    Ok(())
}

/// The pickers' machine list from the network status: the display names
/// the cards use (`name (address)` for assistants sharing a name).
pub fn machines_of(status: &NetworkStatus) -> Vec<MachineInfo> {
    status.assistants.iter().map(|a| MachineInfo { name: a.name.clone(), hostname: a.hostname.clone(), platform: a.platform.clone(), connected: a.connected }).collect()
}


/// Where a command goes: the machine that lists its session, or the
/// machine the caller names (start, resume and the listings).
#[derive(Debug, PartialEq)]
pub enum Target {
    Session(String),
    Machine,
}

pub fn target_of(kind: &super::protocol::CommandKind) -> Target {
    use super::protocol::CommandKind::*;
    match kind {
        Reply { session, .. } | Answer { session, .. } | Stop { session } | Pick { session, .. } | Compact { session } | Close { session } | Rename { session, .. } | SetOption { session, .. } | CycleMode { session } | Slash { session, .. } | History { session } | ListCommands { session } | Image { session, .. } | Replies { session, .. } => Target::Session(session.clone()),
        Start { .. } | Resume { .. } | ListResumable { .. } | Promote { .. } | Forget { .. } | AskBrain { .. } | Routine { .. } => Target::Machine,
    }
}

/// The agent a command starts or lists, for `check_remote_agent`.
pub fn agent_of(kind: &super::protocol::CommandKind) -> Option<Harness> {
    use super::protocol::CommandKind::*;
    match kind {
        Start { options, .. } => Some(options.agent),
        Resume { agent, .. } | ListResumable { agent, .. } => Some(*agent),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentInfo;
    use crate::model::Harness;
    use crate::net::{AssistantStatus, NetworkStatus};
    use base64::Engine;

    #[test]
    fn a_command_names_its_session_or_needs_a_machine_and_some_name_an_agent() {
        use crate::net::protocol::CommandKind;
        use crate::launch::LaunchOptions;
        assert_eq!(target_of(&CommandKind::Reply { session: "s1".into(), text: "hi".into(), attachments: vec![] }), Target::Session("s1".into()));
        assert_eq!(target_of(&CommandKind::History { session: "s2".into() }), Target::Session("s2".into()));
        assert_eq!(target_of(&CommandKind::ListResumable { dir: "/d".into(), agent: Harness::Codex, custom: None }), Target::Machine);
        assert_eq!(agent_of(&CommandKind::ListResumable { dir: "/d".into(), agent: Harness::Codex, custom: None }), Some(Harness::Codex));
        let options = LaunchOptions { agent: Harness::Kiro, ..Default::default() };
        assert_eq!(agent_of(&CommandKind::Start { dir: None, prompt: "go".into(), options }), Some(Harness::Kiro));
        assert_eq!(agent_of(&CommandKind::Compact { session: "s1".into() }), None);
    }

    #[test]
    fn stop_and_pick_target_their_session() {
        use crate::answer::Pick;
        use crate::net::protocol::CommandKind;
        assert_eq!(target_of(&CommandKind::Stop { session: "s1".into() }), Target::Session("s1".into()));
        assert_eq!(target_of(&CommandKind::Pick { session: "s2".into(), ask_id: 1, question: 0, pick: Pick::Chat }), Target::Session("s2".into()));
    }

    #[test]
    fn list_commands_targets_its_session() {
        use crate::net::protocol::CommandKind;
        assert_eq!(target_of(&CommandKind::ListCommands { session: "s1".into() }), Target::Session("s1".into()));
        assert_eq!(agent_of(&CommandKind::ListCommands { session: "s1".into() }), None);
        assert_eq!(NO_COMMANDS, "That machine's Maya is too old to list its commands.");
    }

    #[test]
    fn remote_attachments_encodes_a_small_file() {
        let dir = std::env::temp_dir().join(format!("maya-route-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("note.txt");
        std::fs::write(&path, b"hello there").unwrap();
        let path_str = path.to_string_lossy().into_owned();
        let out = remote_attachments(&[path_str.clone()]).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, path_str, "the name carries the main's full local path exactly");
        assert_eq!(base64::engine::general_purpose::STANDARD.decode(&out[0].bytes).unwrap(), b"hello there");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn remote_attachments_refuses_a_missing_file() {
        let err = remote_attachments(&["/no/such/file-for-maya-tests.txt".to_string()]).unwrap_err();
        assert!(err.contains("Attachment not found"), "{err}");
    }

    #[test]
    fn remote_attachments_refuses_a_file_over_20_mb() {
        let dir = std::env::temp_dir().join(format!("maya-route-test-big-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.bin");
        std::fs::File::create(&path).unwrap().set_len(20 * 1024 * 1024 + 1).unwrap();
        let err = remote_attachments(&[path.to_string_lossy().into_owned()]).unwrap_err();
        assert_eq!(err, "The file is too large (over 20 MB).");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn remote_attachments_refuses_files_over_20_mb_together() {
        let dir = std::env::temp_dir().join(format!("maya-route-test-total-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths: Vec<String> = (0..2)
            .map(|i| {
                let path = dir.join(format!("part{i}.bin"));
                std::fs::File::create(&path).unwrap().set_len(11 * 1024 * 1024).unwrap();
                path.to_string_lossy().into_owned()
            })
            .collect();
        assert!(remote_attachments(&paths[..1]).is_ok(), "one alone fits");
        assert_eq!(remote_attachments(&paths).unwrap_err(), "Attachments total more than 20 MB.");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn agent(h: Harness) -> AgentInfo {
        AgentInfo { harness: h, models: vec![], efforts: vec![], modes: vec![] }
    }

    #[test]
    fn an_older_remote_starts_claude_code_only_and_ignores_names() {
        let reply = agents_reply(false, None, false, None, Vec::new, vec![], false);
        assert_eq!(reply.agents.len(), 1);
        assert_eq!(reply.agents[0].harness, Harness::ClaudeCode);
        assert!(!reply.names);
        assert!(!reply.worktrees);
        let reply = agents_reply(false, Some(vec![agent(Harness::Codex)]), false, None, Vec::new, vec![], false);
        assert_eq!(reply.agents[0].harness, Harness::Codex);
        assert!(reply.names);
        assert!(!reply.worktrees);
        assert!(agents_reply(false, Some(vec![agent(Harness::Codex)]), true, None, Vec::new, vec![], false).worktrees);
        let reply = agents_reply(true, None, false, None, || vec![agent(Harness::Kiro)], vec![], false);
        assert_eq!(reply.agents[0].harness, Harness::Kiro);
        assert!(reply.names);
        assert!(reply.worktrees);
    }

    #[test]
    fn an_agents_reply_from_an_older_main_decodes_without_worktrees() {
        let reply: AgentsReply = serde_json::from_str(r#"{"agents":[],"names":true}"#).unwrap();
        assert!(reply.names);
        assert!(!reply.worktrees);
    }

    #[test]
    fn check_remote_terminal_refuses_an_older_maya_and_a_missing_terminal() {
        use crate::config::NewSessionTerminal::{Iterm, Terminal};
        assert_eq!(check_remote_terminal(Some(Iterm), &None, true, "laptop").unwrap_err(), "laptop runs an older Maya that cannot pick the terminal.");
        let linux = Some(crate::terminal_choice::describe("linux", Terminal));
        assert_eq!(check_remote_terminal(Some(Iterm), &linux, true, "laptop").unwrap_err(), "That terminal is not available on laptop.");
        assert!(check_remote_terminal(Some(Terminal), &linux, true, "laptop").is_ok());
        assert!(check_remote_terminal(None, &None, true, "laptop").is_ok());
        assert_eq!(check_remote_terminal(Some(Terminal), &None, false, "laptop").unwrap_err(), "laptop is not connected");
        assert!(check_remote_terminal(None, &None, false, "laptop").is_ok());
    }

    #[test]
    fn check_remote_commands_refuses_only_a_connected_older_maya() {
        use super::super::merge::RemoteBoard;
        let board = |machine: &str, connected: bool, commands: Option<Vec<crate::commands::AgentCommands>>| RemoteBoard { machine: machine.into(), hostname: "h".into(), platform: "macos".into(), address: "10.0.0.9".into(), cards: vec![], dirs: vec![], agents: None, remembered: None, worktrees: false, terminals: false, terminal_choices: None, commands, received_at: 0, connected, custom_agents: None, custom_resume: false, images: false, replies: false, routines: None };
        let boards = vec![board("old", true, None), board("away", false, None), board("new", true, Some(vec![]))];
        assert_eq!(check_remote_commands(&boards, "old"), Err(NO_COMMANDS.into()));
        assert_eq!(check_remote_commands(&boards, "away"), Ok(()), "not connected: routing says so");
        assert_eq!(check_remote_commands(&boards, "new"), Ok(()));
    }

    #[test]
    fn check_remote_images_refuses_only_a_connected_older_maya() {
        use super::super::merge::RemoteBoard;
        let board = |machine: &str, connected: bool, images: bool| RemoteBoard { machine: machine.into(), hostname: "h".into(), platform: "macos".into(), address: "10.0.0.9".into(), cards: vec![], dirs: vec![], agents: None, remembered: None, worktrees: false, terminals: false, terminal_choices: None, commands: None, received_at: 0, connected, custom_agents: None, custom_resume: false, images, replies: false, routines: None };
        let boards = vec![board("old", true, false), board("away", false, false), board("new", true, true)];
        assert_eq!(check_remote_images(&boards, "old"), Err(NO_IMAGES.into()));
        assert_eq!(check_remote_images(&boards, "away"), Ok(()), "not connected: routing says so");
        assert_eq!(check_remote_images(&boards, "new"), Ok(()));
        assert_eq!(NO_IMAGES, "That machine's Maya is too old to show images.");
    }

    #[test]
    fn check_remote_replies_refuses_only_a_connected_older_maya() {
        use super::super::merge::RemoteBoard;
        let board = |machine: &str, connected: bool, replies: bool| RemoteBoard { machine: machine.into(), hostname: "h".into(), platform: "macos".into(), address: "10.0.0.9".into(), cards: vec![], dirs: vec![], agents: None, remembered: None, worktrees: false, terminals: false, terminal_choices: None, commands: None, received_at: 0, connected, custom_agents: None, custom_resume: false, images: false, replies, routines: None };
        let boards = vec![board("old", true, false), board("away", false, false), board("new", true, true)];
        assert_eq!(check_remote_replies(&boards, "old"), Err(NO_REPLIES.into()));
        assert_eq!(check_remote_replies(&boards, "away"), Ok(()), "not connected: routing says so");
        assert_eq!(check_remote_replies(&boards, "new"), Ok(()));
        assert_eq!(NO_REPLIES, "That Maya is too old to send replies.");
    }

    #[test]
    fn a_replies_command_goes_to_its_session_s_machine() {
        let kind = super::super::protocol::CommandKind::Replies { session: "s2".into(), after: None };
        assert_eq!(target_of(&kind), Target::Session("s2".into()));
    }

    #[test]
    fn an_image_command_goes_to_its_session_s_machine() {
        let kind = super::super::protocol::CommandKind::Image { session: "s3".into(), path: "/x/a.png".into() };
        assert_eq!(target_of(&kind), Target::Session("s3".into()));
    }

    #[test]
    fn an_agents_reply_from_an_older_main_decodes_without_terminals() {
        let reply: AgentsReply = serde_json::from_str(r#"{"agents":[],"names":true}"#).unwrap();
        assert_eq!(reply.terminals, None);
    }

    #[test]
    fn a_local_agents_reply_carries_this_machine_s_terminals() {
        let t = crate::terminal_choice::describe("macos", crate::config::NewSessionTerminal::Iterm);
        assert_eq!(agents_reply(true, None, false, Some(t.clone()), Vec::new, vec![], false).terminals, Some(t));
    }

    #[test]
    fn check_remote_worktree_refuses_an_older_maya() {
        let ask = |worktree| crate::launch::LaunchOptions { worktree, ..Default::default() };
        assert_eq!(check_remote_worktree(&ask(true), false, "mini").unwrap_err(), "mini runs an older Maya that cannot start a session in a worktree.");
        assert!(check_remote_worktree(&ask(false), false, "mini").is_ok());
        assert!(check_remote_worktree(&ask(true), true, "mini").is_ok());
    }

    #[test]
    fn check_remote_agent_refuses_what_the_machine_cannot_start() {
        assert_eq!(check_remote_agent(Harness::Codex, &None, "laptop").unwrap_err(), "laptop runs an older Maya that can only start Claude Code.");
        assert!(check_remote_agent(Harness::ClaudeCode, &None, "laptop").is_ok());
        let list = Some(vec![agent(Harness::ClaudeCode)]);
        assert_eq!(check_remote_agent(Harness::Codex, &list, "laptop").unwrap_err(), "That agent is not installed on laptop.");
        assert!(check_remote_agent(Harness::ClaudeCode, &list, "laptop").is_ok());
    }

    fn max() -> crate::custom_agent::CustomAgent {
        crate::custom_agent::CustomAgent { id: "agent-1".into(), command: "claude-max".into(), kind: Harness::ClaudeCode, config_dir: None }
    }

    #[test]
    fn check_remote_custom_refuses_an_older_maya_and_an_unknown_id() {
        assert!(check_remote_custom(None, &None, "laptop").is_ok(), "a built-in start needs nothing");
        assert_eq!(check_remote_custom(Some("agent-1"), &None, "laptop").unwrap_err(), "laptop runs an older Maya that cannot start custom agents.");
        assert_eq!(check_remote_custom(Some("agent-9"), &Some(vec![max()]), "laptop").unwrap_err(), "That custom agent is not on laptop.");
        assert_eq!(check_remote_custom(Some("agent-1"), &Some(vec![]), "laptop").unwrap_err(), "That custom agent is not on laptop.");
        assert!(check_remote_custom(Some("agent-1"), &Some(vec![max()]), "laptop").is_ok());
    }

    #[test]
    fn check_remote_start_trusts_a_custom_agent_over_the_built_in_list() {
        let custom = |id: Option<&str>, agent| LaunchOptions { agent, custom: id.map(String::from), ..Default::default() };
        let grok_only = Some(vec![agent(Harness::Grok)]);
        let codex_max = crate::custom_agent::CustomAgent { kind: Harness::Codex, ..max() };
        // Codex is not installed there, but its custom agent's command starts it.
        assert!(check_remote_start(&custom(Some("agent-1"), Harness::Codex), &grok_only, &Some(vec![codex_max]), "laptop").is_ok());
        assert_eq!(check_remote_start(&custom(None, Harness::Codex), &grok_only, &Some(vec![]), "laptop").unwrap_err(), "That agent is not installed on laptop.");
        assert_eq!(check_remote_start(&custom(None, Harness::Codex), &None, &None, "laptop").unwrap_err(), "laptop runs an older Maya that can only start Claude Code.");
        assert_eq!(check_remote_start(&custom(Some("agent-1"), Harness::ClaudeCode), &None, &None, "laptop").unwrap_err(), "laptop runs an older Maya that cannot start custom agents.");
        assert_eq!(check_remote_start(&custom(Some("agent-9"), Harness::ClaudeCode), &grok_only, &Some(vec![max()]), "laptop").unwrap_err(), "That custom agent is not on laptop.");
    }

    #[test]
    fn a_custom_resume_needs_the_assistant_to_say_it_can() {
        assert_eq!(check_remote_resume(Some("agent-1"), &Some(vec![max()]), false, "laptop").unwrap_err(), "laptop runs an older Maya that cannot resume with custom agents.");
        assert!(check_remote_resume(Some("agent-1"), &Some(vec![max()]), true, "laptop").is_ok());
        assert_eq!(check_remote_resume(Some("agent-9"), &Some(vec![max()]), true, "laptop").unwrap_err(), "That custom agent is not on laptop.");
        assert!(check_remote_resume(None, &None, false, "laptop").is_ok());
        assert!(check_remote_resume(None, &Some(vec![]), true, "laptop").is_ok());
    }

    #[test]
    fn agents_reply_carries_the_custom_resume_flag() {
        assert!(agents_reply(true, None, false, None, Vec::new, vec![], true).custom_resume);
        assert!(!agents_reply(false, None, false, None, Vec::new, vec![], false).custom_resume);
        let reply: AgentsReply = serde_json::from_str(r#"{"agents":[],"names":true}"#).unwrap();
        assert!(!reply.custom_resume, "an older main resumes with none");
        let text = serde_json::to_string(&agents_reply(true, None, false, None, Vec::new, vec![], true)).unwrap();
        assert!(text.contains(r#""customResume":true"#), "{text}");
    }

    #[test]
    fn agents_reply_carries_the_custom_agents() {
        assert_eq!(agents_reply(true, None, false, None, Vec::new, vec![max()], true).custom, vec![max()]);
        assert_eq!(agents_reply(false, Some(vec![agent(Harness::Codex)]), false, None, Vec::new, vec![max()], true).custom, vec![max()]);
        assert_eq!(agents_reply(false, None, false, None, Vec::new, vec![], false).custom, vec![]);
        let reply: AgentsReply = serde_json::from_str(r#"{"agents":[],"names":true}"#).unwrap();
        assert_eq!(reply.custom, vec![], "an older main lists none");
        let text = serde_json::to_string(&agents_reply(true, None, false, None, Vec::new, vec![max()], true)).unwrap();
        assert!(text.contains(r#""custom":[{"id":"agent-1","command":"claude-max","kind":"claude-code"}]"#), "{text}");
    }

    #[test]
    fn machines_of_keeps_the_status_display_names() {
        let status = NetworkStatus {
            assistants: vec![
                AssistantStatus { id: "a".into(), name: "laptop (10.0.0.2)".into(), hostname: "laptop".into(), platform: "macos".into(), address: "10.0.0.2".into(), connected: true, last_seen: None, note: None, can_lead: false, can_follow: false, mirror: false, wants_mirror: false, can_ask: false },
                AssistantStatus { id: "b".into(), name: "laptop (10.0.0.3)".into(), hostname: "laptop".into(), platform: "linux".into(), address: "10.0.0.3".into(), connected: false, last_seen: Some(1), note: None, can_lead: false, can_follow: false, mirror: false, wants_mirror: false, can_ask: false },
            ],
            ..Default::default()
        };
        let m = machines_of(&status);
        assert_eq!(m.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["laptop (10.0.0.2)", "laptop (10.0.0.3)"]);
        assert_eq!((m[0].connected, m[1].connected), (true, false));
        assert_eq!(m[1].platform, "linux");
    }

    #[test]
    fn forget_goes_to_the_machine_named() {
        assert_eq!(target_of(&crate::net::protocol::CommandKind::Forget { sessions: vec![] }), Target::Machine);
    }
}
