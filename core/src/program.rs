//! How an agent is started: its own binary, or a shell command (an alias,
//! a function or a script) that the user's interactive shell runs.

use crate::custom_agent::CustomAgent;
use crate::model::Harness;
use std::path::PathBuf;
use std::process::{Child, Command};

/// The line a shell program prints before the agent runs, so that what an
/// interactive shell prints at start-up (a restored-session notice) can be
/// told from the agent's own output.
pub const START: &str = "MAYA-AGENT-START";

#[derive(Clone, Debug, PartialEq)]
pub enum Program {
    Binary(PathBuf),
    Shell { shell: PathBuf, command: String },
}

/// The user's shell: `$SHELL` when it is absolute and exists, else the login shell.
pub fn user_shell() -> PathBuf {
    let shell = std::env::var("SHELL").ok().filter(|s| std::path::Path::new(s).is_absolute() && std::path::Path::new(s).exists());
    PathBuf::from(shell.as_deref().unwrap_or(crate::launch::LOGIN_SHELL))
}

/// The shell a custom agent's command runs in: the user's, or Git Bash on Windows.
pub fn custom_shell() -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        crate::launch::git_bash().ok_or_else(|| "Custom agents need Git Bash on Windows.".to_string())
    }
    #[cfg(not(windows))]
    {
        Ok(user_shell())
    }
}

/// How `agent` starts: through `custom`'s command when given, else its own binary.
pub fn program_for(agent: Harness, custom: Option<&CustomAgent>) -> Result<Program, String> {
    match custom {
        Some(c) => Ok(Program::Shell { shell: custom_shell()?, command: c.command.clone() }),
        None => Ok(Program::Binary(crate::launch::find_binary(agent)?)),
    }
}

/// How a terminal starts `agent`: through `custom`'s command when given,
/// else its binary by name, which the terminal's own shell finds.
pub fn terminal_program(agent: Harness, custom: Option<&CustomAgent>) -> Result<Program, String> {
    match custom {
        Some(_) => program_for(agent, custom),
        None => Ok(Program::Binary(PathBuf::from(crate::launch::binary_name(agent)))),
    }
}

impl Program {
    /// The shell script: the command with the agent's arguments after it.
    fn script(command: &str) -> String {
        format!("{command} \"$@\"")
    }

    /// A command that starts the agent; the caller appends the agent's
    /// arguments. A shell program prints `START` first, and on Unix leads a
    /// process group of its own so that `kill_tree` ends the agent too.
    pub fn command(&self) -> Command {
        match self {
            Program::Binary(path) => crate::command(path),
            Program::Shell { shell, command } => {
                let mut cmd = crate::command(shell);
                cmd.args(["-ic", &format!("printf '%s\\n' {START}; {}", Self::script(command)), "maya-agent"]);
                #[cfg(unix)]
                {
                    use std::os::unix::process::CommandExt;
                    cmd.process_group(0);
                }
                cmd
            }
        }
    }

    /// The program part of a terminal shell line. No marker is printed there.
    pub fn shell_line(&self, agent: Harness) -> String {
        let kiro = agent == Harness::Kiro;
        match self {
            Program::Binary(_) => if kiro { "kiro-cli chat" } else { crate::launch::binary_name(agent) }.to_string(),
            Program::Shell { shell, command } => {
                use crate::launch::shell_single_quote as q;
                let line = format!("{} -ic {} maya-agent", q(&shell.to_string_lossy()), q(&Self::script(command)));
                if kiro { format!("{line} chat") } else { line }
            }
        }
    }

    /// `output` without the shell's start-up text: what follows the first
    /// `is_start_line` line (empty when there is none). A binary prints none.
    pub fn after_start<'a>(&self, output: &'a str) -> &'a str {
        match self {
            Program::Binary(_) => output,
            Program::Shell { .. } => {
                let mut from = 0;
                while let Some(i) = output[from..].find('\n') {
                    let end = from + i;
                    if is_start_line(&output[from..end]) {
                        return &output[end + 1..];
                    }
                    from = end + 1;
                }
                ""
            }
        }
    }
}

/// Whether `line` (with or without its line ending) is the `START` line:
/// it ends with the marker, which may follow start-up text printed without
/// a newline (such as a terminal's shell-integration escape).
pub fn is_start_line(line: &str) -> bool {
    line.trim_end_matches(['\r', '\n']).ends_with(START)
}

/// Every process below `root`, from one `ps` listing. An interactive shell
/// gives the agent a process group of its own, so the group kill alone misses it.
#[cfg(unix)]
fn descendants(root: u32) -> Vec<i32> {
    let Ok(out) = crate::command("ps").args(["-A", "-o", "pid=,ppid="]).output() else { return vec![] };
    let rows: Vec<(u32, u32)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?))
        })
        .collect();
    let mut found = vec![root];
    let mut i = 0;
    while i < found.len() {
        let parent = found[i];
        let kids: Vec<u32> = rows.iter().filter(|r| r.1 == parent && !found.contains(&r.0)).map(|r| r.0).collect();
        found.extend(kids);
        i += 1;
    }
    found.into_iter().skip(1).filter_map(|p| i32::try_from(p).ok()).collect()
}

/// Sends `signal` to the child's process group and every process below it.
/// The child must have been made by a shell `Program::command`.
#[cfg(unix)]
pub fn signal_tree(child: &Child, signal: libc::c_int) {
    let below = descendants(child.id());
    if let Ok(pid) = i32::try_from(child.id()) {
        // SAFETY: signals the child's own process group, which it leads.
        unsafe { libc::killpg(pid, signal) };
    }
    for pid in below {
        // SAFETY: signals a process that was below the child a moment ago.
        unsafe { libc::kill(pid, signal) };
    }
}

/// Ends the agent and what it started: its process group and every process
/// below it on Unix. The child must have been made by a `Program::command`.
pub fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    signal_tree(child, libc::SIGKILL);
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Stdio;

    fn home(rc: &str) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".bashrc"), rc).unwrap();
        d
    }

    fn run(home: &std::path::Path, command: &str, args: &[&str]) -> String {
        let p = Program::Shell { shell: "/bin/bash".into(), command: command.into() };
        let out = p.command().args(args).env("HOME", home).stdin(Stdio::null()).stderr(Stdio::null()).output().unwrap();
        p.after_start(&String::from_utf8_lossy(&out.stdout)).to_string()
    }

    #[test]
    fn a_shell_program_runs_an_alias_with_its_args() {
        let h = home("echo noise; alias agent-x='printf \"%s|\" '\n");
        assert_eq!(run(h.path(), "agent-x", &["a b", "c"]), "a b|c|");
    }

    #[test]
    fn start_up_text_before_the_marker_is_dropped() {
        let h = home("echo noise\n");
        let p = Program::Shell { shell: "/bin/bash".into(), command: "printf x".into() };
        let out = p.command().env("HOME", h.path()).stdin(Stdio::null()).stderr(Stdio::null()).output().unwrap();
        let all = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(all.contains("noise"), "{all}");
        assert!(!p.after_start(&all).contains("noise"));
        assert_eq!(p.after_start(&all), "x");
    }

    #[test]
    fn the_start_line_may_follow_unterminated_start_up_text() {
        assert!(is_start_line("MAYA-AGENT-START"));
        assert!(is_start_line("MAYA-AGENT-START\r\n"));
        assert!(is_start_line("\x1b]1337;foo\x07MAYA-AGENT-START"));
        assert!(is_start_line("\x1b]1337;foo\x07MAYA-AGENT-START\n"));
        assert!(!is_start_line("say MAYA-AGENT-START and more\n"), "the marker mid-line is not the start");
        assert!(!is_start_line("\n"));
        let p = Program::Shell { shell: "/bin/bash".into(), command: "x".into() };
        assert_eq!(p.after_start("noise\n\x1b]1337;foo\x07MAYA-AGENT-START\nreply\n"), "reply\n");
        assert_eq!(p.after_start("x MAYA-AGENT-START y\nreply\n"), "");
    }

    #[test]
    fn quotes_in_the_command_survive() {
        let h = home("");
        assert_eq!(run(h.path(), "printf \"%s;\" 'it'\"'\"'s'", &[]), "it's;");
    }

    #[test]
    fn the_terminal_line_for_a_binary_is_unchanged() {
        let p = Program::Binary("/x/claude".into());
        assert_eq!(p.shell_line(Harness::ClaudeCode), "claude");
        assert_eq!(p.shell_line(Harness::Kiro), "kiro-cli chat");
    }

    #[test]
    fn the_terminal_line_for_a_shell_runs_it_interactive() {
        let p = Program::Shell { shell: "/bin/zsh".into(), command: "claude-max".into() };
        assert_eq!(p.shell_line(Harness::ClaudeCode), "'/bin/zsh' -ic 'claude-max \"$@\"' maya-agent");
        assert!(p.shell_line(Harness::Kiro).ends_with(" maya-agent chat"));
    }

    #[test]
    fn kill_tree_ends_the_agent_too() {
        let h = home("");
        let p = Program::Shell { shell: "/bin/bash".into(), command: "sleep 30; :".into() };
        let mut child = p.command().env("HOME", h.path()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let pgid = i32::try_from(child.id()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert_eq!(unsafe { libc::kill(-pgid, 0) }, 0, "the group should be alive");
        kill_tree(&mut child);
        let start = std::time::Instant::now();
        while unsafe { libc::kill(-pgid, 0) } == 0 && start.elapsed().as_secs() < 3 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_ne!(unsafe { libc::kill(-pgid, 0) }, 0, "the group survived");
    }
}
