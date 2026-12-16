//! An agent the user runs through their own shell command, such as
//! `claude-max`, and the kind of agent it is.

use crate::config::Config;
use crate::model::Harness;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// How long the user's shell may take to answer a check or a probe.
pub const SHELL_TIMEOUT: Duration = Duration::from_secs(10);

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

/// Whether `command`'s first word is a command in the user's interactive
/// `shell` (an alias, a function or a program on its `PATH`).
pub fn check_command(shell: &Path, command: &str, timeout: Duration) -> Result<(), String> {
    check_command_with(shell, command, timeout, &[])
}

/// The first word that is not a `NAME=value` prefix, if there is one.
fn command_word(command: &str) -> Option<&str> {
    command.split_whitespace().find(|w| {
        let name = w.split('=').next().unwrap_or("");
        let is_prefix = w.contains('=')
            && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        !is_prefix
    })
}

fn check_command_with(shell: &Path, command: &str, timeout: Duration, envs: &[(&str, &str)]) -> Result<(), String> {
    let Some(word) = command_word(command) else {
        return Err("Type the command that starts the agent.".to_string());
    };
    let script = format!("type -- {} >/dev/null 2>&1", sh_quote(word));
    let mut child = spawn(shell, &script, false, envs).map_err(|e| format!("Could not start your shell: {e}"))?;
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => break None,
        }
    };
    crate::program::kill_tree(&mut child);
    match status {
        Some(st) if st.success() => Ok(()),
        Some(_) => Err(format!("{word} is not a command in your shell on this machine.")),
        None => Err("Your shell did not answer in time.".to_string()),
    }
}

/// The `CLAUDE_CONFIG_DIR` that `command` (an alias such as
/// `CLAUDE_CONFIG_DIR=$HOME/.claude-max claude`) gives the `claude` it runs.
/// `claude` is replaced by a function that prints the variable, so no agent
/// starts; `--version` keeps a command that bypasses the function harmless.
pub fn probe_config_dir(shell: &Path, command: &str, timeout: Duration) -> Option<String> {
    probe_config_dir_with(shell, command, timeout, &[])
}

fn probe_config_dir_with(shell: &Path, command: &str, timeout: Duration, envs: &[(&str, &str)]) -> Option<String> {
    use std::io::Read;
    const MARK: &str = "MAYA-DIR:";
    let script = format!("unalias claude 2>/dev/null\nclaude() {{ printf '{MARK}%s\\n' \"${{CLAUDE_CONFIG_DIR-}}\"; }}; {command} --version");
    let mut child = spawn(shell, &script, true, envs).ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    // Read up to the marker line, not to the end of the pipe: a job the rc
    // files leave running can hold the pipe open long after the shell.
    std::thread::spawn(move || {
        let (mut out, mut buf) = (Vec::new(), [0u8; 4096]);
        while let Ok(n @ 1..) = stdout.read(&mut buf) {
            out.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&out);
            if let Some(at) = text.find(MARK) {
                if text[at..].contains('\n') {
                    break;
                }
            }
        }
        let _ = tx.send(String::from_utf8_lossy(&out).into_owned());
    });
    let out = rx.recv_timeout(timeout).ok();
    crate::program::kill_tree(&mut child);
    let out = out?;
    let line = out.lines().find_map(|l| l.strip_prefix(MARK))?;
    Some(line.trim().to_string()).filter(|d| !d.is_empty())
}

/// `shell -ic <script>`, stdin null, in its own process group so
/// `kill_tree` reaches whatever the rc files start.
fn spawn(shell: &Path, script: &str, pipe_stdout: bool, envs: &[(&str, &str)]) -> std::io::Result<std::process::Child> {
    use std::process::Stdio;
    let mut cmd = crate::command(shell);
    cmd.envs(envs.iter().copied());
    cmd.args(["-ic", script]).stdin(Stdio::null()).stderr(Stdio::null());
    cmd.stdout(if pipe_stdout { Stdio::piped() } else { Stdio::null() });
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd.spawn()
}

/// `s` as one single-quoted shell word.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

/// Saves a new custom agent: its kind must be one Maya can drive, and its
/// command not saved yet. Returns it with the id it was given.
pub fn add(config: &mut Config, command: &str, kind: Harness, config_dir: Option<String>, now_ms: u64) -> Result<CustomAgent, String> {
    if !KINDS.contains(&kind) {
        return Err("Pick what kind of agent it is.".to_string());
    }
    let command = command.trim();
    if config.custom_agents.iter().any(|a| a.command == command) {
        return Err("That command is already saved.".to_string());
    }
    let before: Vec<String> = config.custom_agents.iter().map(|a| a.id.clone()).collect();
    config.custom_agents.push(CustomAgent { id: String::new(), command: command.to_string(), kind, config_dir });
    config.normalize_custom_agents(now_ms);
    config
        .custom_agents
        .iter()
        .find(|a| !before.contains(&a.id))
        .cloned()
        .ok_or_else(|| "Type the command that starts the agent.".to_string())
}

/// What to tell the user when a custom agent keeps its sessions in a config
/// folder other than `claude_dir`, where the board does not look. Paths are
/// compared by component, so a trailing slash does not matter.
pub fn board_note(command: &str, config_dir: Option<&str>, claude_dir: &Path) -> Option<String> {
    let dir = config_dir?;
    if Path::new(dir).components().eq(claude_dir.components()) {
        return None;
    }
    Some(format!("Sessions started with {command} won't show on the board yet."))
}

/// Deletes a custom agent, unless Maya's brain runs on it.
pub fn remove(config: &mut Config, id: &str) -> Result<(), String> {
    if config.agent_custom.as_deref() == Some(id) {
        return Err("Maya's brain uses this agent. Pick another brain agent first.".to_string());
    }
    config.custom_agents.retain(|a| a.id != id);
    Ok(())
}

#[cfg(test)]
mod note_tests {
    use super::*;

    #[test]
    fn the_note_is_given_only_for_another_config_folder() {
        let claude = Path::new("/home/x/.claude");
        assert_eq!(board_note("claude-max", None, claude), None);
        assert_eq!(board_note("claude-max", Some("/home/x/.claude/"), claude), None);
        assert_eq!(board_note("claude-max", Some("/home/x/.claude"), claude), None);
        assert_eq!(
            board_note("claude-max", Some("/home/x/.claude-max"), claude),
            Some("Sessions started with claude-max won't show on the board yet.".to_string())
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn home(rc: &str) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".bashrc"), rc).unwrap();
        d
    }

    const BASH: &str = "/bin/bash";
    const T: Duration = Duration::from_secs(10);

    /// Runs `f` with the path of a temp home holding `rc`; the child gets it as HOME.
    fn with_home<T>(rc: &str, f: impl FnOnce(&str) -> T) -> T {
        let h = home(rc);
        f(h.path().to_str().unwrap())
    }

    #[test]
    fn check_command_accepts_an_alias_and_refuses_an_unknown_word() {
        with_home("echo noise\nalias claude-max='true'\n", |h| {
            let c = |cmd| check_command_with(Path::new(BASH), cmd, T, &[("HOME", h)]);
            assert_eq!(c("claude-max --x"), Ok(()));
            assert_eq!(c("CLAUDE_CONFIG_DIR=~/x claude-max --x"), Ok(()));
            assert_eq!(c("FOO=1"), Err("Type the command that starts the agent.".to_string()));
            assert_eq!(c("  "), Err("Type the command that starts the agent.".to_string()));
            assert_eq!(
                c("claude-nope --x"),
                Err("claude-nope is not a command in your shell on this machine.".to_string())
            );
        });
    }

    #[test]
    fn the_probe_reads_claude_config_dir_from_an_env_prefix_alias() {
        with_home("echo hi; alias claude-max='CLAUDE_CONFIG_DIR=$HOME/.claude-max claude'\n", |h| {
            let got = probe_config_dir_with(Path::new(BASH), "claude-max", T, &[("HOME", h)]);
            assert_eq!(got, Some(format!("{h}/.claude-max")));
        });
    }

    #[test]
    fn the_probe_gives_none_without_the_variable() {
        with_home("alias claude-plain='claude'\n", |h| {
            assert_eq!(probe_config_dir_with(Path::new(BASH), "claude-plain", T, &[("HOME", h)]), None);
        });
    }

    #[test]
    fn the_probe_works_when_claude_is_an_alias() {
        with_home("alias claude='echo real'\nalias claude-max='CLAUDE_CONFIG_DIR=$HOME/.claude-max claude'\n", |h| {
            let got = probe_config_dir_with(Path::new(BASH), "claude-max", T, &[("HOME", h)]);
            assert_eq!(got, Some(format!("{h}/.claude-max")));
        });
    }

    fn agent(command: &str, kind: Harness) -> CustomAgent {
        CustomAgent { id: String::new(), command: command.into(), kind, config_dir: None }
    }

    #[test]
    fn add_refuses_opencode_and_duplicates() {
        let mut c = Config::default();
        assert_eq!(add(&mut c, "oc", Harness::OpenCode, None, 1).unwrap_err(), "Pick what kind of agent it is.");
        add(&mut c, "claude-max", Harness::ClaudeCode, None, 1).unwrap();
        assert_eq!(add(&mut c, "claude-max", Harness::Codex, None, 2).unwrap_err(), "That command is already saved.");
        assert_eq!(c.custom_agents.len(), 1);
    }

    #[test]
    fn add_returns_the_agent_with_its_new_id() {
        let mut c = Config::default();
        c.custom_agents.push(agent("grok-w", Harness::Grok));
        c.normalize_custom_agents(5);
        let a = add(&mut c, " claude-max ", Harness::ClaudeCode, Some("/h/.claude-max".into()), 100).unwrap();
        assert!(a.id.starts_with("agent-") && !a.id.is_empty());
        assert_eq!((a.command.as_str(), a.config_dir.as_deref()), ("claude-max", Some("/h/.claude-max")));
        assert_eq!(c.custom_agent(&a.id), Some(&a));
        assert_ne!(c.custom_agents[0].id, a.id);
    }

    #[test]
    fn remove_refuses_the_brains_agent() {
        let mut c = Config::default();
        let a = add(&mut c, "claude-max", Harness::ClaudeCode, None, 1).unwrap();
        let b = add(&mut c, "grok-w", Harness::Grok, None, 2).unwrap();
        c.agent_custom = Some(a.id.clone());
        assert_eq!(remove(&mut c, &a.id).unwrap_err(), "Maya's brain uses this agent. Pick another brain agent first.");
        remove(&mut c, &b.id).unwrap();
        assert_eq!(c.custom_agents.len(), 1);
    }
}
