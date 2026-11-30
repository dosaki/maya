//! Installing Maya's MCP server (`maya-hook mcp`) into an agent's settings.
//!
//! Claude Code and Codex are edited for the user; the other agents get a
//! snippet to paste (`snippet`).

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The agents Maya installs the MCP server for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpAgent {
    ClaudeCode,
    Codex,
}

impl McpAgent {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "claude-code" => Some(Self::ClaudeCode),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }
}

/// The agents Maya only shows a snippet for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OtherAgent {
    Kiro,
    OpenCode,
    Grok,
    Antigravity,
}

impl OtherAgent {
    pub const ALL: [OtherAgent; 4] = [Self::Kiro, Self::OpenCode, Self::Grok, Self::Antigravity];

    pub fn name(self) -> &'static str {
        match self {
            Self::Kiro => "kiro",
            Self::OpenCode => "opencode",
            Self::Grok => "grok",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct McpStatus {
    pub installed: bool,
    pub file: PathBuf,
    pub error: Option<String>,
}

/// The file `agent`'s server is kept in, as the agent itself finds it:
/// Claude Code's is in `$CLAUDE_CONFIG_DIR` when that is set, else in the
/// home folder; Codex's is in its settings folder (`CODEX_HOME` honoured).
pub fn config_file(agent: McpAgent) -> PathBuf {
    match agent {
        McpAgent::ClaudeCode => claude_file(std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from), &dirs::home_dir().unwrap_or_default()),
        McpAgent::Codex => crate::codex_hooks::dir().join("config.toml"),
    }
}

/// Claude Code's `.claude.json`: in `config_dir` when set (and not empty),
/// else in `home`.
fn claude_file(config_dir: Option<PathBuf>, home: &Path) -> PathBuf {
    match config_dir.filter(|d| !d.as_os_str().is_empty()) {
        Some(d) => d.join(".claude.json"),
        None => home.join(".claude.json"),
    }
}

pub fn status(agent: McpAgent) -> McpStatus {
    status_in(agent, &config_file(agent))
}

pub fn install(agent: McpAgent, command: &Path) -> Result<(), String> {
    install_in(agent, &config_file(agent), command)
}

pub fn remove(agent: McpAgent) -> Result<(), String> {
    remove_in(agent, &config_file(agent))
}

pub fn status_in(agent: McpAgent, file: &Path) -> McpStatus {
    let found = match agent {
        McpAgent::ClaudeCode => read_json(file).map(|v| v.pointer("/mcpServers/maya").is_some()),
        McpAgent::Codex => read_toml(file).map(|d| d.get("mcp_servers").and_then(|t| t.get("maya")).is_some()),
    };
    match found {
        Ok(installed) => McpStatus { installed, file: file.to_path_buf(), error: None },
        Err(e) => McpStatus { installed: false, file: file.to_path_buf(), error: Some(e) },
    }
}

pub fn install_in(agent: McpAgent, file: &Path, command: &Path) -> Result<(), String> {
    let command = command.to_string_lossy().into_owned();
    match agent {
        McpAgent::ClaudeCode => {
            let mut v = read_json(file)?;
            let root = v.as_object_mut().ok_or_else(|| format!("{} is not a JSON object, refusing to modify it", file.display()))?;
            let servers = root.entry("mcpServers").or_insert_with(|| json!({}));
            let servers = servers.as_object_mut().ok_or_else(|| format!("{}: mcpServers is not an object, refusing to modify it", file.display()))?;
            servers.insert("maya".into(), json!({"type": "stdio", "command": command, "args": ["mcp"]}));
            write_json(file, &v)
        }
        McpAgent::Codex => {
            let mut doc = read_toml(file)?;
            let servers = doc
                .entry("mcp_servers")
                .or_insert_with(|| {
                    let mut t = toml_edit::Table::new();
                    t.set_implicit(true);
                    toml_edit::Item::Table(t)
                })
                .as_table_mut()
                .ok_or_else(|| format!("{}: mcp_servers is not a table, refusing to modify it", file.display()))?;
            let mut maya = toml_edit::Table::new();
            maya["command"] = toml_edit::value(command);
            let mut args = toml_edit::Array::new();
            args.push("mcp");
            maya["args"] = toml_edit::value(args);
            servers.insert("maya", toml_edit::Item::Table(maya));
            write_text(file, &doc.to_string())
        }
    }
}

pub fn remove_in(agent: McpAgent, file: &Path) -> Result<(), String> {
    match agent {
        McpAgent::ClaudeCode => {
            let mut v = read_json(file)?;
            let Some(servers) = v.get_mut("mcpServers").and_then(Value::as_object_mut) else { return Ok(()) };
            if servers.shift_remove("maya").is_none() {
                return Ok(());
            }
            write_json(file, &v)
        }
        McpAgent::Codex => {
            let mut doc = read_toml(file)?;
            let Some(servers) = doc.get_mut("mcp_servers").and_then(toml_edit::Item::as_table_mut) else { return Ok(()) };
            if servers.remove("maya").is_none() {
                return Ok(());
            }
            if servers.is_empty() {
                doc.remove("mcp_servers");
            }
            write_text(file, &doc.to_string())
        }
    }
}

/// The file's path as the user would write it and the text to put in it,
/// for an agent Maya does not edit. `command` is the `maya-hook` to run.
pub fn snippet(agent: OtherAgent, command: &Path) -> (String, String) {
    let command = command.to_string_lossy().into_owned();
    let json = |v: Value| serde_json::to_string_pretty(&v).unwrap_or_default();
    match agent {
        // https://kiro.dev/docs/cli/mcp/configuration/ : the global file is
        // ~/.kiro/settings/mcp.json, a root `mcpServers` object. (The CLI's
        // registry page says ~/.kiro/mcp.json; the configuration page wins.)
        OtherAgent::Kiro => ("~/.kiro/settings/mcp.json".into(), json(json!({"mcpServers": {"maya": {"command": command, "args": ["mcp"]}}}))),
        // https://opencode.ai/v1/docs/mcp-servers.md : `mcp.<name>` with
        // `type: "local"` and `command` as one array; the global file is
        // ~/.config/opencode/opencode.json (https://opencode.ai/docs/config/).
        // The v2 docs nest servers under `mcp.servers` instead.
        OtherAgent::OpenCode => (
            "~/.config/opencode/opencode.json".into(),
            json(json!({"$schema": "https://opencode.ai/config.json", "mcp": {"maya": {"type": "local", "command": [command, "mcp"]}}})),
        ),
        // https://docs.x.ai/build/features/mcp-servers.md : Grok Build keeps
        // `[mcp_servers.<name>]` tables in ~/.grok/config.toml.
        OtherAgent::Grok => (
            "~/.grok/config.toml".into(),
            format!("[mcp_servers.maya]\ncommand = {}\nargs = [\"mcp\"]\n", toml_edit::value(command.as_str())),
        ),
        // https://antigravity.google/docs/cli/mcp : the global file is
        // ~/.gemini/config/mcp_config.json, a root `mcpServers` object whose
        // stdio entries take `command` and `args`.
        OtherAgent::Antigravity => ("~/.gemini/config/mcp_config.json".into(), json(json!({"mcpServers": {"maya": {"command": command, "args": ["mcp"]}}}))),
    }
}

/// The file parsed, `{}` when it does not exist; an error, never a guess,
/// when it is not valid JSON.
fn read_json(file: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(file) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{} is not valid JSON, refusing to modify it: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(format!("cannot read {}: {e}", file.display())),
    }
}

fn read_toml(file: &Path) -> Result<toml_edit::DocumentMut, String> {
    match std::fs::read_to_string(file) {
        Ok(text) => text.parse().map_err(|e| format!("{} is not valid TOML, refusing to modify it: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml_edit::DocumentMut::new()),
        Err(e) => Err(format!("cannot read {}: {e}", file.display())),
    }
}

fn write_json(file: &Path, v: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    write_text(file, &(text + "\n"))
}

/// Writes `text` over `file` without anyone seeing half of it, and without
/// the account data these files hold ever being readable by others. The
/// text goes to a new randomly named temp file beside it (created 0600 on
/// unix), which takes the file's mode (0600 for a new file) before it is
/// renamed over it; the old file is first copied to
/// `<name>.maya-backup-<epoch seconds>`.
fn write_text(file: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let dir = file.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let existing = std::fs::metadata(file).ok();
    if existing.is_some() {
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("settings");
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let backup = dir.join(format!("{name}.maya-backup-{stamp}"));
        std::fs::copy(file, &backup).map_err(|e| format!("cannot back up {}: {e}", file.display()))?;
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| format!("cannot write in {}: {e}", dir.display()))?;
    tmp.write_all(text.as_bytes()).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = existing.map_or(0o600, |m| m.permissions().mode() & 0o7777);
        tmp.as_file().set_permissions(std::fs::Permissions::from_mode(mode)).map_err(|e| format!("cannot set the mode of {}: {e}", file.display()))?;
    }
    #[cfg(not(unix))]
    if let Some(m) = existing {
        tmp.as_file().set_permissions(m.permissions()).map_err(|e| format!("cannot set the mode of {}: {e}", file.display()))?;
    }
    tmp.persist(file).map(|_| ()).map_err(|e| format!("cannot write {}: {}", file.display(), e.error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn cmd() -> PathBuf {
        PathBuf::from("/h/.claude/maya/maya-hook")
    }

    #[test]
    fn claude_install_adds_only_its_key() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(".claude.json");
        std::fs::write(&f, r#"{"zeta":1,"mcpServers":{"other":{"command":"x"}},"alpha":{"b":2}}"#).unwrap();
        install_in(McpAgent::ClaudeCode, &f, &cmd()).unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["mcpServers"]["other"]["command"], "x");
        assert_eq!(v["mcpServers"]["maya"]["type"], "stdio");
        assert_eq!(v["mcpServers"]["maya"]["command"], "/h/.claude/maya/maya-hook");
        assert_eq!(v["mcpServers"]["maya"]["args"], serde_json::json!(["mcp"]));
        let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["zeta", "mcpServers", "alpha"]);
        let inner: Vec<_> = v["mcpServers"].as_object().unwrap().keys().cloned().collect();
        assert_eq!(inner, ["other", "maya"]);
    }

    #[test]
    fn claude_remove_takes_only_its_key() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(".claude.json");
        std::fs::write(&f, r#"{"zeta":1,"mcpServers":{"other":{"command":"x"}},"alpha":2}"#).unwrap();
        install_in(McpAgent::ClaudeCode, &f, &cmd()).unwrap();
        remove_in(McpAgent::ClaudeCode, &f).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(v, serde_json::json!({"zeta":1,"mcpServers":{"other":{"command":"x"}},"alpha":2}));
        let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["zeta", "mcpServers", "alpha"]);
    }

    #[test]
    fn claude_install_makes_a_missing_file() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(".claude.json");
        install_in(McpAgent::ClaudeCode, &f, &cmd()).unwrap();
        assert!(status_in(McpAgent::ClaudeCode, &f).installed);
        remove_in(McpAgent::ClaudeCode, &f).unwrap();
        assert!(!status_in(McpAgent::ClaudeCode, &f).installed);
    }

    #[test]
    fn codex_install_keeps_the_rest_of_the_file() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("config.toml");
        let before = "# my settings\nmodel = \"gpt\"  # keep\n\n[mcp_servers.other]\ncommand = \"x\"\n\n[tui]\nfoo = 1\n";
        std::fs::write(&f, before).unwrap();
        install_in(McpAgent::Codex, &f, &cmd()).unwrap();
        let after = std::fs::read_to_string(&f).unwrap();
        assert!(after.contains("[mcp_servers.maya]"));
        assert!(after.contains("command = \"/h/.claude/maya/maya-hook\""));
        assert!(after.contains("args = [\"mcp\"]"));
        // Everything of the original, in order, with only the maya table added.
        let mut rest = after.as_str();
        for piece in ["# my settings\nmodel = \"gpt\"  # keep\n\n[mcp_servers.other]\ncommand = \"x\"\n", "\n[tui]\nfoo = 1\n"] {
            let at = rest.find(piece).unwrap_or_else(|| panic!("lost {piece:?} in {after}"));
            rest = &rest[at + piece.len()..];
        }
        remove_in(McpAgent::Codex, &f).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), before);
    }

    #[test]
    fn an_unparsable_file_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let j = d.path().join(".claude.json");
        std::fs::write(&j, "{ nope").unwrap();
        let e = install_in(McpAgent::ClaudeCode, &j, &cmd()).unwrap_err();
        assert!(e.contains("is not valid JSON, refusing to modify it"), "{e}");
        assert_eq!(std::fs::read_to_string(&j).unwrap(), "{ nope");
        assert!(remove_in(McpAgent::ClaudeCode, &j).is_err());
        assert!(status_in(McpAgent::ClaudeCode, &j).error.is_some());

        let t = d.path().join("config.toml");
        std::fs::write(&t, "[oops").unwrap();
        let e = install_in(McpAgent::Codex, &t, &cmd()).unwrap_err();
        assert!(e.contains("is not valid TOML, refusing to modify it"), "{e}");
        assert_eq!(std::fs::read_to_string(&t).unwrap(), "[oops");
        assert!(remove_in(McpAgent::Codex, &t).is_err());
        assert!(status_in(McpAgent::Codex, &t).error.is_some());
    }

    #[test]
    fn status_reads_what_install_wrote() {
        let d = tempfile::tempdir().unwrap();
        for (agent, name) in [(McpAgent::ClaudeCode, ".claude.json"), (McpAgent::Codex, "config.toml")] {
            let f = d.path().join(name);
            assert!(!status_in(agent, &f).installed);
            install_in(agent, &f, &cmd()).unwrap();
            let s = status_in(agent, &f);
            assert!(s.installed && s.error.is_none());
            assert_eq!(s.file, f);
            install_in(agent, &f, &cmd()).unwrap();
            remove_in(agent, &f).unwrap();
            assert!(!status_in(agent, &f).installed);
        }
    }

    #[test]
    fn the_claude_file_follows_claude_config_dir_else_home() {
        let h = PathBuf::from("/home/me");
        assert_eq!(claude_file(None, &h), h.join(".claude.json"));
        assert_eq!(claude_file(Some(PathBuf::new()), &h), h.join(".claude.json"));
        assert_eq!(claude_file(Some(PathBuf::from("/cfg")), &h), PathBuf::from("/cfg").join(".claude.json"));
    }

    #[cfg(unix)]
    #[test]
    fn a_written_file_keeps_its_mode_is_private_when_new_and_is_backed_up() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let d = tempfile::tempdir().unwrap();
        let fresh = d.path().join(".claude.json");
        install_in(McpAgent::ClaudeCode, &fresh, &cmd()).unwrap();
        assert_eq!(mode(&fresh), 0o600);
        let old = d.path().join("config.toml");
        std::fs::write(&old, "a = 1\n").unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o640)).unwrap();
        install_in(McpAgent::Codex, &old, &cmd()).unwrap();
        assert_eq!(mode(&old), 0o640);
        let backups: Vec<_> = std::fs::read_dir(d.path()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("config.toml.maya-backup-")).collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read_to_string(backups[0].path()).unwrap(), "a = 1\n");
        // No temp file is left behind.
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 3);
    }

    #[test]
    fn every_other_agent_has_a_snippet_with_the_command() {
        for a in [OtherAgent::Kiro, OtherAgent::OpenCode, OtherAgent::Grok, OtherAgent::Antigravity] {
            let (label, text) = snippet(a, &cmd());
            assert!(!label.is_empty());
            assert!(text.contains("/h/.claude/maya/maya-hook") && text.contains("mcp"), "{text}");
        }
        let (_, kiro) = snippet(OtherAgent::Kiro, &cmd());
        assert!(serde_json::from_str::<serde_json::Value>(&kiro).is_ok());
    }
}
