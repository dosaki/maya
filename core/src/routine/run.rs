//! One unattended run of a routine: the prompt, each agent kind's
//! arguments, the run itself (output to the log file, the time limit, Stop)
//! and what the agent's output says about how it went.

use super::{Outcome, Routine};
use crate::launch::{clean_env, final_text};
use crate::model::Harness;
use crate::program::{kill_tree, own_session, Program};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long an error kept on a run may be, in characters.
const REASON_MAX: usize = 200;

/// Maya's tool server, passed to the agents that take one per run.
#[derive(Clone, Debug, PartialEq)]
pub struct McpServer {
    pub command: PathBuf,
    pub env: Vec<(String, String)>,
}

/// An agent's arguments for a run, and what to write to its stdin.
#[derive(Clone, Debug, PartialEq)]
pub struct RunArgs {
    pub args: Vec<String>,
    pub stdin: Option<String>,
}

/// What the agent is told: how to behave unattended, then the routine's
/// instructions, then the user's answer when the run follows a question.
pub fn prompt(r: &Routine, answered: Option<(&str, &str)>) -> String {
    let mut p = format!(
        "You are running the routine \"{}\" for the user, unattended, with nobody watching. Put anything the user must do on their list with add_action_item. Use notify for something they should see now, and tell_maya to pass something to Maya. Before spending money, changing an account, or doing anything that cannot be undone, ask with ask_user and stop. End with a one-line summary of what you did.\n\n{}",
        r.name,
        r.instructions.trim()
    );
    if let Some((question, answer)) = answered {
        p.push_str(&format!("\n\nEarlier you asked the user: {question}\nTheir answer: {answer}"));
    }
    p
}

/// A string as a TOML value, quoted and escaped.
fn toml_string(s: &str) -> String {
    toml_edit::Value::from(s).to_string()
}

/// `env` as a TOML inline table: `{K="V",…}`.
fn toml_table(env: &[(String, String)]) -> String {
    let bare = |k: &str| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let pairs: Vec<String> = env.iter().map(|(k, v)| format!("{}={}", if bare(k) { k.clone() } else { toml_string(k) }, toml_string(v))).collect();
    format!("{{{}}}", pairs.join(","))
}

/// The arguments for an unattended run of `agent` on `prompt`, which may
/// use tools without asking. Claude takes the prompt on stdin and Maya's
/// tool server as `--mcp-config`; Codex takes the server as `-c` overrides.
/// The other kinds get no server: they reach Maya only through the one the
/// user added to their own config. Err for an agent Maya can't run.
pub fn args(agent: Harness, model: Option<&str>, name: &str, prompt: &str, mcp: Option<&McpServer>) -> Result<RunArgs, String> {
    let s = |v: &str| v.to_string();
    let mut stdin = None;
    let a = match agent {
        Harness::ClaudeCode => {
            let mut a = vec![s("-p"), s("--output-format"), s("stream-json"), s("--verbose"), s("--permission-mode"), s("auto")];
            if let Some(m) = model {
                a.extend([s("--model"), s(m)]);
            }
            if let Some(server) = mcp {
                let env: serde_json::Map<String, serde_json::Value> = server.env.iter().map(|(k, v)| (k.clone(), serde_json::Value::from(v.as_str()))).collect();
                let config = serde_json::json!({"mcpServers": {"maya": {"type": "stdio", "command": server.command.to_string_lossy(), "args": ["mcp"], "env": env}}});
                // Last: --mcp-config takes several values.
                a.extend([s("--mcp-config"), config.to_string()]);
            }
            stdin = Some(prompt.to_string());
            a
        }
        Harness::Codex => {
            let mut a = vec![s("exec"), s("--json"), s("--skip-git-repo-check"), s("--approve-for-me"), s("--color"), s("never")];
            if let Some(m) = model {
                a.extend([s("-m"), s(m)]);
            }
            if let Some(server) = mcp {
                a.extend([
                    s("-c"),
                    format!("mcp_servers.maya.command={}", toml_string(&server.command.to_string_lossy())),
                    s("-c"),
                    s("mcp_servers.maya.args=[\"mcp\"]"),
                    s("-c"),
                    format!("mcp_servers.maya.env={}", toml_table(&server.env)),
                ]);
            }
            a.extend([s("--"), s(prompt)]);
            a
        }
        Harness::Grok => {
            let mut a = vec![s("-p"), s(prompt), s("--output-format"), s("json"), s("--permission-mode"), s("auto")];
            if let Some(m) = model {
                a.extend([s("-m"), s(m)]);
            }
            a
        }
        Harness::Kiro => {
            let mut a = vec![s("chat"), s("--no-interactive"), s("--trust-all-tools"), s("--output-format"), s("stream-json")];
            if let Some(m) = model {
                a.extend([s("--model"), s(m)]);
            }
            a.extend([s("--"), s(prompt)]);
            a
        }
        Harness::Antigravity => {
            let mut a = vec![s("--output-format"), s("json"), s("--mode"), s("auto")];
            if let Some(m) = model {
                a.extend([s("--model"), s(m)]);
            }
            // Its flag parser has no `--`: the prompt is read only attached to -p.
            a.push(format!("-p={prompt}"));
            a
        }
        Harness::OpenCode => {
            let mut a = vec![s("run"), s("--format"), s("json"), s("--auto"), s("--title"), s(name)];
            if let Some(m) = model {
                a.extend([s("-m"), s(m)]);
            }
            a.push(s(prompt));
            a
        }
        Harness::Other => return Err("Maya can't run routines with this agent.".into()),
    };
    Ok(RunArgs { args: a, stdin })
}

/// Whether a run of `agent` gets Maya's tools without the user adding her
/// server to the agent's own config.
pub fn reaches_maya_by_itself(agent: Harness) -> bool {
    matches!(agent, Harness::ClaudeCode | Harness::Codex)
}

/// The last line of `output` that is a JSON object.
fn last_json_line(output: &str) -> Option<&str> {
    output.lines().rev().find(|l| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(l.trim()).is_ok())
}

/// What a run's output says: the agent's summary, its cost in dollars when
/// it reports one, and Err with the agent's error. Claude's comes from its
/// last `result` line; the other kinds' from `launch::final_text`. The
/// output is the agent's own, after a custom agent's shell start-up text.
pub fn outcome_of(agent: Harness, output: &str) -> (Option<String>, Option<f64>, Result<(), String>) {
    let summary = |t: &str| Some(t.trim().to_string()).filter(|t| !t.is_empty());
    if agent == Harness::ClaudeCode {
        let result = output.lines().rev().find_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok().filter(|v| v["type"] == "result"));
        let Some(v) = result else { return (None, None, Err("claude ended without a result".into())) };
        let cost = v["total_cost_usd"].as_f64();
        let text = v["result"].as_str().unwrap_or("");
        if v["is_error"].as_bool() == Some(true) {
            let reason = summary(text).or_else(|| v["subtype"].as_str().map(str::to_string)).unwrap_or_else(|| "claude reported an error".into());
            return (None, cost, Err(reason));
        }
        return (summary(text), cost, Ok(()));
    }
    let text = match final_text(agent, output) {
        // Stderr shares the log: a one-document reply may follow its lines.
        Err(e) if matches!(agent, Harness::Grok | Harness::Antigravity) => last_json_line(output).and_then(|l| final_text(agent, l).ok()).ok_or(e),
        other => other,
    };
    match text {
        Ok(t) => (summary(&t), None, Ok(())),
        Err(e) => (None, None, Err(e)),
    }
}

#[derive(Clone, Debug)]
pub struct RunSpec {
    pub agent: Harness,
    pub program: Program,
    pub model: Option<String>,
    pub name: String,
    pub prompt: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub mcp: Option<McpServer>,
    pub log: PathBuf,
    pub limit: Duration,
    /// `cwd` is the routine's own folder, made when missing; one the user
    /// chose must be there.
    pub own_cwd: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub outcome: Outcome,
    pub summary: Option<String>,
    pub cost_usd: Option<f64>,
    pub error: Option<String>,
}

impl Finished {
    fn ended(outcome: Outcome, error: Option<String>) -> Finished {
        Finished { outcome, summary: None, cost_usd: None, error: error.map(|e| clip(&e)) }
    }
}

/// `text` trimmed and cut to `REASON_MAX` characters.
fn clip(text: &str) -> String {
    text.trim().chars().take(REASON_MAX).collect()
}

/// "30 minutes", or the milliseconds for a limit that isn't whole minutes.
fn limit_text(limit: Duration) -> String {
    let ms = limit.as_millis();
    if ms == 0 || !ms.is_multiple_of(60_000) {
        return format!("{ms} ms");
    }
    let minutes = ms / 60_000;
    format!("{minutes} minute{}", if minutes == 1 { "" } else { "s" })
}

/// Makes `dir` and the folders above it, and leaves `dir` readable by its
/// owner only on Unix.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Creates (or empties) the log, readable by its owner only on Unix.
fn create_log(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(0o600);
        let f = options.open(path)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(f)
    }
    #[cfg(not(unix))]
    options.open(path)
}

/// Once the agent has exited: ends what it left running in its process
/// group. Only for a child `run` made lead a session (and group) of its own:
/// any other child's group may be Maya's.
fn end_group(child: &std::process::Child) {
    #[cfg(unix)]
    if let Ok(pid) = i32::try_from(child.id()) {
        // SAFETY: signals the run's own process group, which the agent led.
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
    #[cfg(not(unix))]
    let _ = child;
}

/// Runs the agent once, unattended, in `spec.cwd`: its output (stdout and
/// stderr) goes to `spec.log`. At the time limit, or when `stop` is set, the
/// agent and everything it started are killed; when it exits, what it left
/// in its process group is. Creates the routine's own work folder (a
/// folder the user chose must be there), and the log's folder and the one
/// above it (`<id>/logs/`, `<id>/`) private to the user.
pub fn run(spec: &RunSpec, stop: &AtomicBool) -> Finished {
    let failed = |e: String| Finished::ended(Outcome::Failed, Some(e));
    let a = match args(spec.agent, spec.model.as_deref(), &spec.name, &spec.prompt, spec.mcp.as_ref()) {
        Ok(a) => a,
        Err(e) => return failed(e),
    };
    if let Some(logs) = spec.log.parent() {
        for dir in [logs.parent(), Some(logs)].into_iter().flatten().filter(|d| !d.as_os_str().is_empty()) {
            if let Err(e) = private_dir(dir) {
                return failed(format!("Could not create {}: {e}", dir.display()));
            }
        }
    }
    if spec.own_cwd {
        if let Err(e) = std::fs::create_dir_all(&spec.cwd) {
            return failed(format!("Could not create {}: {e}", spec.cwd.display()));
        }
    } else if !(spec.cwd.is_absolute() && spec.cwd.is_dir()) {
        return failed(format!("The folder {} is not there.", spec.cwd.display()));
    }
    let (out, err) = match create_log(&spec.log).and_then(|f| Ok((f.try_clone()?, f))) {
        Ok(files) => files,
        Err(e) => return failed(format!("Could not write the log {}: {e}", spec.log.display())),
    };
    let mut cmd = spec.program.command();
    // A shell program already leads a session of its own; a binary is made to,
    // so that `kill_tree` and `end_group` reach what it starts.
    if matches!(spec.program, Program::Binary(_)) {
        own_session(&mut cmd);
    }
    cmd.args(&a.args)
        .current_dir(&spec.cwd)
        .env_clear()
        .envs(clean_env(std::env::vars()))
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .stdin(if a.stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(out)
        .stderr(err);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return failed(format!("Could not start the agent: {e}")),
    };
    if let (Some(text), Some(mut pipe)) = (a.stdin, child.stdin.take()) {
        // On its own thread: an agent that doesn't read must not hold up the limit.
        std::thread::spawn(move || {
            let _ = pipe.write_all(text.as_bytes());
        });
    }
    let deadline = Instant::now() + spec.limit;
    let read_log = || String::from_utf8_lossy(&std::fs::read(&spec.log).unwrap_or_default()).into_owned();
    // Ended early: keeps what the agent reported so far (a summary, a cost).
    let cut_short = |child: &mut std::process::Child, outcome: Outcome, error: Option<String>| {
        kill_tree(child);
        let (summary, cost_usd, _) = outcome_of(spec.agent, spec.program.after_start(&read_log()));
        Finished { summary, cost_usd, ..Finished::ended(outcome, error) }
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                end_group(&child);
                break status;
            }
            Ok(None) if stop.load(Ordering::SeqCst) => return cut_short(&mut child, Outcome::Stopped, None),
            Ok(None) if Instant::now() >= deadline => return cut_short(&mut child, Outcome::TimedOut, Some(format!("It ran past its time limit of {}.", limit_text(spec.limit)))),
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => {
                kill_tree(&mut child);
                return failed(format!("Lost track of the agent: {e}"));
            }
        }
    };
    let log = read_log();
    let (summary, cost_usd, result) = outcome_of(spec.agent, spec.program.after_start(&log));
    let last_line = log.lines().rev().map(str::trim).find(|l| !l.is_empty() && !crate::program::is_shell_noise(l));
    // A plain last line is the agent's own message (such as "not signed in"); a JSON one is protocol.
    let plain_line = last_line.filter(|l| !l.starts_with('{'));
    let error = match (status.success(), result) {
        (true, Ok(())) => return Finished { outcome: Outcome::Done, summary, cost_usd, error: None },
        (true, Err(e)) => e,
        (false, Err(e)) if plain_line.is_none() && last_line.is_some() => e,
        (false, _) => plain_line.map(str::to_string).unwrap_or_else(|| format!("The agent ended with {status}.")),
    };
    Finished { outcome: Outcome::Failed, summary: None, cost_usd, error: Some(clip(&error)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routine::{Days, Schedule};
    use std::sync::atomic::Ordering;

    fn server() -> McpServer {
        McpServer { command: "/h/.claude/maya/maya-hook".into(), env: vec![("MAYA_ROUTINE".into(), "routine-1".into()), ("MAYA_RUN".into(), "say \"hi\"".into())] }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
        args.windows(2).filter(|w| w[0] == flag).map(|w| w[1].as_str()).collect()
    }

    #[test]
    fn claude_args_carry_the_tool_server_and_the_prompt_on_stdin() {
        let a = args(Harness::ClaudeCode, Some("sonnet"), "Digest", "THE PROMPT", Some(&server())).unwrap();
        assert_eq!(a.stdin.as_deref(), Some("THE PROMPT"));
        assert!(!a.args.iter().any(|x| x.contains("THE PROMPT")), "{:?}", a.args);
        assert_eq!(&a.args[..6], ["-p", "--output-format", "stream-json", "--verbose", "--permission-mode", "auto"]);
        assert_eq!(after(&a.args, "--model"), ["sonnet"]);
        let config = after(&a.args, "--mcp-config");
        assert_eq!(config.len(), 1);
        assert_eq!(a.args.last().map(String::as_str), Some(config[0]), "the variadic --mcp-config comes last");
        let v: serde_json::Value = serde_json::from_str(config[0]).unwrap();
        assert_eq!(v["mcpServers"]["maya"], serde_json::json!({"type": "stdio", "command": "/h/.claude/maya/maya-hook", "args": ["mcp"], "env": {"MAYA_ROUTINE": "routine-1", "MAYA_RUN": "say \"hi\""}}));

        let bare = args(Harness::ClaudeCode, None, "Digest", "P", None).unwrap();
        assert_eq!(bare.args, ["-p", "--output-format", "stream-json", "--verbose", "--permission-mode", "auto"]);
    }

    #[test]
    fn codex_args_carry_the_tool_server_as_overrides() {
        let a = args(Harness::Codex, Some("gpt-5"), "Digest", "-THE PROMPT", Some(&server())).unwrap();
        assert_eq!(a.stdin, None);
        assert_eq!(&a.args[..6], ["exec", "--json", "--skip-git-repo-check", "--approve-for-me", "--color", "never"]);
        assert_eq!(after(&a.args, "-m"), ["gpt-5"]);
        assert_eq!(&a.args[a.args.len() - 2..], ["--", "-THE PROMPT"]);
        let overrides = after(&a.args, "-c");
        assert_eq!(overrides[0], "mcp_servers.maya.command=\"/h/.claude/maya/maya-hook\"");
        assert_eq!(overrides[1], "mcp_servers.maya.args=[\"mcp\"]");
        assert_eq!(overrides.len(), 3, "{overrides:?}");
        let toml = overrides.iter().map(|o| {
            let (key, value) = o.split_once('=').unwrap();
            format!("{} = {value}", key.trim_start_matches("mcp_servers.maya."))
        }).collect::<Vec<_>>().join("\n");
        let doc: toml_edit::DocumentMut = toml.parse().unwrap_or_else(|e| panic!("{toml}: {e}"));
        assert_eq!(doc["command"].as_str(), Some("/h/.claude/maya/maya-hook"));
        assert_eq!(doc["args"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect::<Vec<_>>(), ["mcp"]);
        assert_eq!(doc["env"]["MAYA_ROUTINE"].as_str(), Some("routine-1"));
        assert_eq!(doc["env"]["MAYA_RUN"].as_str(), Some("say \"hi\""));

        let bare = args(Harness::Codex, None, "Digest", "P", None).unwrap();
        assert_eq!(bare.args, ["exec", "--json", "--skip-git-repo-check", "--approve-for-me", "--color", "never", "--", "P"]);
    }

    #[test]
    fn other_kinds_get_no_server() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let a = |agent| args(agent, Some("m-1"), "Digest", "P", Some(&server())).unwrap();
        assert_eq!(a(Harness::Grok), RunArgs { args: s(&["-p", "P", "--output-format", "json", "--permission-mode", "auto", "-m", "m-1"]), stdin: None });
        assert_eq!(a(Harness::Kiro), RunArgs { args: s(&["chat", "--no-interactive", "--trust-all-tools", "--output-format", "stream-json", "--model", "m-1", "--", "P"]), stdin: None });
        assert_eq!(a(Harness::Antigravity), RunArgs { args: s(&["--output-format", "json", "--mode", "auto", "--model", "m-1", "-p=P"]), stdin: None });
        assert_eq!(a(Harness::OpenCode), RunArgs { args: s(&["run", "--format", "json", "--auto", "--title", "Digest", "-m", "m-1", "P"]), stdin: None });
        assert!(args(Harness::Other, None, "Digest", "P", None).is_err());
        assert!(reaches_maya_by_itself(Harness::ClaudeCode) && reaches_maya_by_itself(Harness::Codex));
        for agent in [Harness::Grok, Harness::Kiro, Harness::Antigravity, Harness::OpenCode, Harness::Other] {
            assert!(!reaches_maya_by_itself(agent), "{agent:?}");
        }
    }

    #[test]
    fn the_outcome_comes_from_each_kinds_output() {
        let claude = "{\"type\":\"system\"}\n{\"type\":\"result\",\"is_error\":false,\"result\":\" Did it. \",\"total_cost_usd\":0.5}\n";
        assert_eq!(outcome_of(Harness::ClaudeCode, claude), (Some("Did it.".into()), Some(0.5), Ok(())));
        let failed = "{\"type\":\"result\",\"is_error\":true,\"result\":\"Credit balance is too low\",\"total_cost_usd\":0}\n";
        assert_eq!(outcome_of(Harness::ClaudeCode, failed), (None, Some(0.0), Err("Credit balance is too low".into())));
        assert!(outcome_of(Harness::ClaudeCode, "{\"type\":\"system\"}\n").2.is_err());
        let codex = "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"Done here.\"}}\n";
        assert_eq!(outcome_of(Harness::Codex, codex), (Some("Done here.".into()), None, Ok(())));
        assert_eq!(outcome_of(Harness::Grok, "a warning on stderr\n{\"text\":\"Hi.\"}\n"), (Some("Hi.".into()), None, Ok(())));
        assert!(outcome_of(Harness::Grok, "not json").2.is_err());
    }

    #[test]
    fn the_limit_reads_in_minutes() {
        assert_eq!(limit_text(Duration::from_secs(30 * 60)), "30 minutes");
        assert_eq!(limit_text(Duration::from_secs(60)), "1 minute");
        assert_eq!(limit_text(Duration::from_millis(1500)), "1500 ms");
    }

    #[test]
    fn the_prompt_carries_the_answer() {
        let r = Routine {
            id: "routine-1".into(),
            name: "Morning digest".into(),
            instructions: "Summarise my inbox.".into(),
            agent: Harness::ClaudeCode,
            custom: None,
            model: None,
            folder: None,
            schedule: Schedule::Every { minutes: 15, window: None, days: Days::WEEKDAYS },
            limit_min: 30,
            enabled: true,
            created_at: 1,
            herself: false,
        };
        let plain = prompt(&r, None);
        assert!(plain.starts_with("You are running the routine \"Morning digest\" for the user, unattended, with nobody watching. Put anything the user must do on their list with add_action_item. Use notify for something they should see now, and tell_maya to pass something to Maya. Before spending money, changing an account, or doing anything that cannot be undone, ask with ask_user and stop. End with a one-line summary of what you did."), "{plain}");
        assert!(plain.ends_with("Summarise my inbox."), "{plain}");
        assert!(!plain.contains("Earlier you asked"));
        let answered = prompt(&r, Some(("Which repo?", "maya")));
        assert!(answered.starts_with(&plain), "{answered}");
        assert!(answered.ends_with("Earlier you asked the user: Which repo?\nTheir answer: maya"), "{answered}");
    }

    #[cfg(unix)]
    mod fake_agent {
        use super::*;
        use std::time::Instant;

        /// A run of `script` as a Claude binary, in folders that don't exist yet.
        fn spec(d: &std::path::Path, script: &str, limit: Duration) -> RunSpec {
            let agent = d.join("fake-claude");
            crate::test_script::write(&agent, script);
            RunSpec {
                agent: Harness::ClaudeCode,
                program: Program::Binary(agent),
                model: None,
                name: "Digest".into(),
                prompt: "You are running the routine\nline two".into(),
                cwd: d.join("work").join("routine-1"),
                env: vec![("MAYA_RUN".into(), "run-7".into()), ("PIDFILE".into(), d.join("pid").to_string_lossy().into_owned())],
                mcp: Some(McpServer { command: "/h/maya-hook".into(), env: vec![] }),
                log: d.join("routine-1").join("logs").join("run-7.log"),
                limit,
                own_cwd: true,
            }
        }

        fn gone(pid: i32) -> bool {
            let start = Instant::now();
            // SAFETY: signal 0 only asks whether the process exists.
            while unsafe { libc::kill(pid, 0) } == 0 {
                if start.elapsed() > Duration::from_secs(3) {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            true
        }

        #[test]
        fn a_run_logs_its_output_and_reads_the_summary_and_cost() {
            let d = tempfile::tempdir().unwrap();
            let s = spec(d.path(), "#!/bin/sh\necho '{\"type\":\"system\",\"subtype\":\"init\"}'\necho \"run=$MAYA_RUN in $(pwd)\"\nprompt=$(cat)\necho \"prompt=$prompt\"\necho '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"Checked 3 things.\",\"total_cost_usd\":0.25}'\n", Duration::from_secs(30));
            let f = run(&s, &AtomicBool::new(false));
            assert_eq!(f, Finished { outcome: Outcome::Done, summary: Some("Checked 3 things.".into()), cost_usd: Some(0.25), error: None });
            let log = std::fs::read_to_string(&s.log).unwrap();
            assert!(log.contains("run=run-7 in "), "{log}");
            assert!(log.contains("routine-1\n"), "ran in its work folder: {log}");
            assert!(log.contains("prompt=You are running the routine\nline two\n"), "the prompt came on stdin: {log}");
            assert!(s.cwd.is_dir());
        }

        #[test]
        fn a_chosen_folder_that_is_missing_fails_the_run() {
            let d = tempfile::tempdir().unwrap();
            let mut s = spec(d.path(), "#!/bin/sh\necho ran > \"$PIDFILE\"\n", Duration::from_secs(30));
            s.own_cwd = false;
            let f = run(&s, &AtomicBool::new(false));
            assert_eq!(f, Finished::ended(Outcome::Failed, Some(format!("The folder {} is not there.", s.cwd.display()))));
            assert!(!s.cwd.exists(), "a chosen folder is never made");
            assert!(!d.path().join("pid").exists(), "the agent did not start");
            std::fs::create_dir_all(&s.cwd).unwrap();
            crate::test_script::write(&d.path().join("fake-claude"), "#!/bin/sh\necho '{\"type\":\"result\",\"is_error\":false,\"result\":\"Ok.\"}'\n");
            assert_eq!(run(&s, &AtomicBool::new(false)).outcome, Outcome::Done);
        }

        #[test]
        fn a_custom_agent_runs_through_its_shell() {
            let d = tempfile::tempdir().unwrap();
            let mut s = spec(d.path(), "#!/bin/sh\necho '{\"type\":\"result\",\"is_error\":false,\"result\":\"Shell ok.\"}'\n", Duration::from_secs(30));
            std::fs::write(d.path().join(".bashrc"), "echo 'Restored session: x'\n").unwrap();
            s.program = Program::Shell { shell: "/bin/bash".into(), command: d.path().join("fake-claude").to_string_lossy().into_owned() };
            s.env.push(("HOME".into(), d.path().to_string_lossy().into_owned()));
            let f = run(&s, &AtomicBool::new(false));
            assert_eq!(f, Finished { outcome: Outcome::Done, summary: Some("Shell ok.".into()), cost_usd: None, error: None });
        }

        #[test]
        fn a_finished_run_leaves_nothing_behind() {
            let d = tempfile::tempdir().unwrap();
            let s = spec(d.path(), "#!/bin/sh\nsleep 60 &\necho $! > \"$PIDFILE\"\necho '{\"type\":\"result\",\"is_error\":false,\"result\":\"Ok.\"}'\nexit 0\n", Duration::from_secs(30));
            let f = run(&s, &AtomicBool::new(false));
            assert_eq!(f.outcome, Outcome::Done);
            let pid: i32 = std::fs::read_to_string(d.path().join("pid")).unwrap().trim().parse().unwrap();
            assert!(gone(pid), "the background sleep {pid} outlived the run");
        }

        #[test]
        fn the_log_and_its_folders_are_private() {
            use std::os::unix::fs::PermissionsExt;
            let d = tempfile::tempdir().unwrap();
            let s = spec(d.path(), "#!/bin/sh\necho '{\"type\":\"result\",\"is_error\":false,\"result\":\"Ok.\"}'\n", Duration::from_secs(30));
            run(&s, &AtomicBool::new(false));
            let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            let logs = s.log.parent().unwrap();
            assert_eq!(mode(&s.log), 0o600);
            assert_eq!(mode(logs), 0o700);
            assert_eq!(mode(logs.parent().unwrap()), 0o700);
        }

        #[test]
        fn a_failing_exit_after_a_json_line_names_the_status() {
            let d = tempfile::tempdir().unwrap();
            let s = spec(d.path(), "#!/bin/sh\necho '{\"type\":\"result\",\"is_error\":false,\"result\":\"Ok.\"}'\nexit 2\n", Duration::from_secs(30));
            let f = run(&s, &AtomicBool::new(false));
            assert_eq!(f.outcome, Outcome::Failed);
            assert_eq!(f.error.as_deref(), Some("The agent ended with exit status: 2."));
        }

        #[test]
        fn a_stopped_run_keeps_what_the_agent_reported() {
            let d = tempfile::tempdir().unwrap();
            let s = spec(d.path(), "#!/bin/sh\necho '{\"type\":\"result\",\"is_error\":false,\"result\":\"Half done.\",\"total_cost_usd\":0.1}'\nsleep 30\n", Duration::from_secs(60));
            let stop = std::sync::Arc::new(AtomicBool::new(false));
            let (flag, log) = (stop.clone(), s.log.clone());
            std::thread::spawn(move || {
                let start = Instant::now();
                while !std::fs::read_to_string(&log).unwrap_or_default().contains("Half done") && start.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                flag.store(true, Ordering::SeqCst);
            });
            let f = run(&s, &stop);
            assert_eq!(f, Finished { outcome: Outcome::Stopped, summary: Some("Half done.".into()), cost_usd: Some(0.1), error: None });
        }

        #[test]
        fn the_agent_gets_its_args_and_not_the_parents_claude_session() {
            let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
            cmd.args(["--exact", "routine::run::tests::fake_agent::scrubbed_run_in_a_child", "--ignored", "--test-threads=1"]);
            cmd.env("CLAUDECODE", "1").env("CLAUDE_CODE_ENTRYPOINT", "cli").env("ANTHROPIC_API_KEY", "sk-test");
            let out = cmd.output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains("1 passed"), "{text}{}", String::from_utf8_lossy(&out.stderr));
        }

        /// Run only by `the_agent_gets_its_args_and_not_the_parents_claude_session`,
        /// with a Claude session's variables set in its own environment.
        #[test]
        #[ignore = "run by the_agent_gets_its_args_and_not_the_parents_claude_session"]
        fn scrubbed_run_in_a_child() {
            assert_eq!(std::env::var("CLAUDECODE").as_deref(), Ok("1"), "the parent test sets it");
            let d = tempfile::tempdir().unwrap();
            let s = spec(d.path(), "#!/bin/sh\necho \"claudecode=${CLAUDECODE:-unset} entry=${CLAUDE_CODE_ENTRYPOINT:-unset} key=${ANTHROPIC_API_KEY:-unset}\"\necho \"args=$*\"\necho '{\"type\":\"result\",\"is_error\":false,\"result\":\"Ok.\"}'\n", Duration::from_secs(30));
            assert_eq!(run(&s, &AtomicBool::new(false)).outcome, Outcome::Done);
            let log = std::fs::read_to_string(&s.log).unwrap();
            assert!(log.contains("claudecode=unset entry=unset key=unset"), "{log}");
            let args = log.lines().find(|l| l.starts_with("args=")).unwrap();
            assert!(args.starts_with("args=-p --output-format stream-json"), "{args}");
            assert!(args.contains("--mcp-config {\"mcpServers\""), "{args}");
        }

        #[test]
        fn a_failing_run_says_why() {
            let d = tempfile::tempdir().unwrap();
            let s = spec(d.path(), "#!/bin/sh\necho '{\"type\":\"system\"}'\necho 'not signed in' >&2\necho\nexit 3\n", Duration::from_secs(30));
            let f = run(&s, &AtomicBool::new(false));
            assert_eq!(f.outcome, Outcome::Failed);
            assert_eq!(f.error.as_deref(), Some("not signed in"));
        }

        #[test]
        fn a_long_reason_is_cut() {
            let d = tempfile::tempdir().unwrap();
            let s = spec(d.path(), &format!("#!/bin/sh\necho '{}'\nexit 1\n", "x".repeat(300)), Duration::from_secs(30));
            assert_eq!(run(&s, &AtomicBool::new(false)).error.map(|e| e.chars().count()), Some(200));
        }

        #[test]
        fn an_agent_that_cannot_start_fails_with_the_reason() {
            let d = tempfile::tempdir().unwrap();
            let mut s = spec(d.path(), "#!/bin/sh\n", Duration::from_secs(30));
            s.program = Program::Binary(d.path().join("missing"));
            let f = run(&s, &AtomicBool::new(false));
            assert_eq!(f.outcome, Outcome::Failed);
            assert!(f.error.is_some_and(|e| !e.is_empty()));
        }

        #[test]
        fn a_run_past_its_limit_is_timed_out_and_killed() {
            let d = tempfile::tempdir().unwrap();
            let s = spec(d.path(), "#!/bin/sh\nsleep 60 &\necho $! > \"$PIDFILE\"\nsleep 30\n", Duration::from_secs(2));
            let start = Instant::now();
            let f = run(&s, &AtomicBool::new(false));
            assert_eq!(f.outcome, Outcome::TimedOut);
            assert_eq!(f.error.as_deref(), Some("It ran past its time limit of 2000 ms."));
            assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
            let pid: i32 = std::fs::read_to_string(d.path().join("pid")).unwrap().trim().parse().unwrap();
            assert!(gone(pid), "the background sleep {pid} outlived the run");
        }

        #[test]
        fn stop_ends_the_run() {
            let d = tempfile::tempdir().unwrap();
            let s = spec(d.path(), "#!/bin/sh\nsleep 30\n", Duration::from_secs(60));
            let stop = std::sync::Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                flag.store(true, Ordering::SeqCst);
            });
            let start = Instant::now();
            let f = run(&s, &stop);
            assert_eq!(f.outcome, Outcome::Stopped);
            assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        }
    }
}
