//! An agent the user runs through their own shell command, such as
//! `claude-max`, and the kind of agent it is.

use crate::config::Config;
use crate::model::Harness;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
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

/// Shells that cannot run the `-ic` script a custom agent starts through.
const NOT_POSIX: [&str; 6] = ["fish", "nu", "nushell", "elvish", "xonsh", "pwsh"];

fn check_command_with(shell: &Path, command: &str, timeout: Duration, envs: &[(&str, &str)]) -> Result<(), String> {
    let name = shell.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if NOT_POSIX.contains(&name.strip_suffix(".exe").unwrap_or(&name)) {
        return Err(format!("Custom agents need a POSIX shell such as zsh or bash; your shell is {name}."));
    }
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
    // zsh reads the whole `-c` text before it runs any of it, so an alias
    // named `claude` would already be expanded in the function's name: the
    // rest goes through `eval`, read only after the `unalias`.
    let rest = format!("claude() {{ printf '{MARK}%s\\n' \"${{CLAUDE_CONFIG_DIR-}}\"; }}; {command} --version");
    let script = format!("unalias claude 2>/dev/null\neval {}", sh_quote(&rest));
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
    Some(native_dir(line.trim())).filter(|d| !d.is_empty())
}

/// `shell -ic <script>`, stdin null, in its own session so it has no
/// terminal to stop on and `kill_tree` reaches whatever the rc files start.
fn spawn(shell: &Path, script: &str, pipe_stdout: bool, envs: &[(&str, &str)]) -> std::io::Result<std::process::Child> {
    use std::process::Stdio;
    let mut cmd = crate::command(shell);
    cmd.envs(envs.iter().copied());
    // Maya's own, when it was started from a Claude session: only the
    // command's own setting is the agent's.
    cmd.env_remove("CLAUDE_CONFIG_DIR");
    cmd.args(["-ic", script]).stdin(Stdio::null()).stderr(Stdio::null());
    cmd.stdout(if pipe_stdout { Stdio::piped() } else { Stdio::null() });
    crate::program::own_session(&mut cmd);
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

/// `found`, the config folder a custom agent's command sets, unless it is
/// `claude_dir` itself (compared by component, so a trailing slash does not
/// matter): the board already reads that one.
pub fn own_config_dir(found: Option<String>, claude_dir: &Path) -> Option<String> {
    found.filter(|d| !Path::new(d).components().eq(claude_dir.components()))
}

/// The config folders the board reads besides `claude_dir`: those of the
/// Claude Code agents, in their order, absolute, each once. Paths are
/// compared by component, and the paths returned are normalised by
/// component, so later code compares folders by component, not by string.
pub fn config_dirs(agents: &[CustomAgent], claude_dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in agents.iter().filter_map(|a| usable_config_dir(a, claude_dir)) {
        if !out.iter().any(|d| d.components().eq(dir.components())) {
            out.push(dir);
        }
    }
    out
}

/// The config folder of a Claude Code agent that Maya can use: absolute and
/// not `claude_dir` itself, compared by component, and normalised by
/// component. `None` for any other agent or folder.
pub fn usable_config_dir(agent: &CustomAgent, claude_dir: &Path) -> Option<PathBuf> {
    let dir = Path::new(agent.config_dir.as_deref()?);
    (agent.kind == Harness::ClaudeCode && dir.is_absolute() && !dir.components().eq(claude_dir.components())).then(|| dir.components().collect())
}

/// A folder the shell printed, as the machine spells it. Git Bash on Windows
/// prints `/c/Users/x`; the rest of Maya needs `C:\Users\x`. Anything that
/// is not `/<one letter>` followed by `/` or the end is left as it is.
fn native_dir_for(probed: &str, windows: bool) -> String {
    let b = probed.as_bytes();
    if windows && b.len() >= 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && (b.len() == 2 || b[2] == b'/') {
        return format!("{}:{}", (b[1] as char).to_ascii_uppercase(), probed[2..].replace('/', "\\"));
    }
    probed.to_string()
}

fn native_dir(probed: &str) -> String {
    native_dir_for(probed, cfg!(windows))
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
mod dir_tests {
    use super::*;

    fn agent(id: &str, kind: Harness, dir: &str) -> CustomAgent {
        CustomAgent { id: id.into(), command: id.into(), kind, config_dir: Some(dir.into()) }
    }

    #[test]
    fn config_dirs_are_absolute_distinct_and_not_the_claude_dir() {
        // A real absolute root, so the paths are absolute on every platform.
        let root = tempfile::tempdir().unwrap();
        let h = |name: &str| root.path().join(name).to_string_lossy().into_owned();
        let agents = [
            agent("claude-max", Harness::ClaudeCode, &h(".claude-max")),
            agent("claude-max2", Harness::ClaudeCode, &format!("{}/", h(".claude-max"))),
            agent("claude-home", Harness::ClaudeCode, &h(".claude")),
            agent("claude-rel", Harness::ClaudeCode, "rel/dir"),
            agent("codex-x", Harness::Codex, &h(".codex-x")),
            agent("claude-personal", Harness::ClaudeCode, &h(".claude-personal")),
        ];
        assert_eq!(config_dirs(&agents, &root.path().join(".claude")), [root.path().join(".claude-max"), root.path().join(".claude-personal")]);
    }

    #[test]
    fn a_git_bash_path_becomes_a_windows_one() {
        assert_eq!(native_dir_for("/c/Users/x/.claude-max", true), r"C:\Users\x\.claude-max");
        assert_eq!(native_dir_for("/d", true), "D:");
        assert_eq!(native_dir_for("/home/x/.c", true), "/home/x/.c");
        assert_eq!(native_dir_for(r"C:\a", true), r"C:\a");
        assert_eq!(native_dir_for("/c/Users/x", false), "/c/Users/x");
    }

    #[test]
    fn own_config_dir_drops_the_claude_dir_itself() {
        let claude = Path::new("/h/.claude");
        assert_eq!(own_config_dir(Some("/h/.claude/".into()), claude), None);
        assert_eq!(own_config_dir(Some("/h/.claude-max".into()), claude), Some("/h/.claude-max".to_string()));
        assert_eq!(own_config_dir(None, claude), None);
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

    #[test]
    fn the_probe_ignores_mayas_own_claude_config_dir() {
        // `envs` stands for the environment Maya was started with.
        with_home("alias claude-plain='claude'\n", |h| {
            let got = probe_config_dir_with(Path::new(BASH), "claude-plain", T, &[("HOME", h), ("CLAUDE_CONFIG_DIR", "/maya/own")]);
            assert_eq!(got, None);
        });
    }

    #[test]
    fn a_shell_that_is_not_posix_is_refused() {
        for shell in ["/usr/local/bin/fish", "/opt/homebrew/bin/nu", "/usr/bin/nushell", "/x/elvish", "/x/xonsh", "/usr/local/bin/pwsh"] {
            let name = Path::new(shell).file_name().unwrap().to_str().unwrap();
            assert_eq!(
                check_command(Path::new(shell), "claude-max", T),
                Err(format!("Custom agents need a POSIX shell such as zsh or bash; your shell is {name}."))
            );
        }
    }

    const ZSH: &str = "/bin/zsh";

    /// Runs `f` with the path of a temp ZDOTDIR (and HOME) whose `.zshrc` is `rc`.
    fn with_zdotdir<T>(rc: &str, f: impl FnOnce(&str) -> T) -> T {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".zshrc"), rc).unwrap();
        f(d.path().to_str().unwrap())
    }

    const ZSH_RC: &str = "echo 'Restored session: x'\nalias claude='echo real'\nalias claude-max='CLAUDE_CONFIG_DIR=$HOME/.claude-max claude'\n";

    /// The checks a save makes, in zsh, where `claude` is itself an alias.
    fn zsh_save_checks() {
        with_zdotdir(ZSH_RC, |d| {
            let envs = [("ZDOTDIR", d), ("HOME", d)];
            assert_eq!(check_command_with(Path::new(ZSH), "claude-max --x", T, &envs), Ok(()));
            assert_eq!(
                check_command_with(Path::new(ZSH), "claude-nope", T, &envs),
                Err("claude-nope is not a command in your shell on this machine.".to_string())
            );
            assert_eq!(probe_config_dir_with(Path::new(ZSH), "claude-max", T, &envs), Some(format!("{d}/.claude-max")));
        });
    }

    #[test]
    fn zsh_checks_and_probes_when_claude_is_an_alias() {
        if Path::new(ZSH).exists() {
            zsh_save_checks();
        }
    }

    #[test]
    #[ignore = "run under a terminal by zsh_checks_and_probes_under_a_terminal"]
    fn zsh_save_checks_in_a_terminal() {
        zsh_save_checks();
    }

    #[test]
    fn zsh_checks_and_probes_under_a_terminal() {
        if Path::new(ZSH).exists() {
            crate::program::tests::passes_under_a_terminal("custom_agent::tests::zsh_save_checks_in_a_terminal");
        }
    }

    #[test]
    fn the_probe_keeps_quotes_in_the_command() {
        with_home("alias claude-max='CLAUDE_CONFIG_DIR=$HOME/.claude-max claude'\n", |h| {
            let got = probe_config_dir_with(Path::new(BASH), "claude-max --append-system-prompt 'it'\"'\"'s'", T, &[("HOME", h)]);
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
