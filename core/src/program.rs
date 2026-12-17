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

/// True for what an interactive shell prints with no terminal: the job
/// control warnings, and the `exit` it echoes as it leaves.
pub fn is_shell_noise(line: &str) -> bool {
    line.contains("no job control in this shell") || line.contains("cannot set terminal process group") || line.trim() == "exit"
}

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
    /// session of its own (see `own_session`) so that `kill_tree` ends the agent too.
    pub fn command(&self) -> Command {
        match self {
            Program::Binary(path) => crate::command(path),
            Program::Shell { shell, command } => {
                let mut cmd = crate::command(shell);
                cmd.args(["-ic", &format!("printf '%s\\n' {START}; {}", Self::script(command)), "maya-agent"]);
                own_session(&mut cmd);
                cmd
            }
        }
    }

    /// Once a shell program's shell has exited: ends what its rc files left
    /// running in its session, so that a pipe they hold open closes. Nothing
    /// for a binary. A process group outlives its leader while any member
    /// lives, and its id is not reused until then, so only those are reached.
    pub fn end_leftovers(&self, child: &Child) {
        #[cfg(unix)]
        if let (Program::Shell { .. }, Ok(pid)) = (self, i32::try_from(child.id())) {
            // SAFETY: signals the shell's own process group, led by it.
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
        #[cfg(not(unix))]
        let _ = child;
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

/// Makes `cmd` (an interactive shell) lead a session of its own, on Unix.
/// Then it has no terminal: one that shared the terminal Maya was started
/// from would sit in a background group there, and zsh's job control stops
/// such a shell (SIGTTIN/SIGTTOU). Without a terminal it runs no job control,
/// so what it starts stays in its group, which `kill_tree` signals.
pub fn own_session(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and touches no memory.
        unsafe {
            cmd.pre_exec(|| if libc::setsid() == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
        }
    }
    #[cfg(not(unix))]
    let _ = cmd;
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
/// below it on Unix, its process tree (`taskkill /T`) on Windows, where a
/// custom agent runs below Git Bash. The child must have been made by a
/// `Program::command`.
pub fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    signal_tree(child, libc::SIGKILL);
    #[cfg(windows)]
    {
        use std::process::Stdio;
        // Before the child is killed and reaped, while its pid still names it.
        let _ = crate::command("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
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

    const ZSH: &str = "/bin/zsh";

    /// A ZDOTDIR (and HOME) whose `.zshrc` is `rc`, given to the child only.
    fn zdotdir(rc: &str) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".zshrc"), rc).unwrap();
        d
    }

    fn zsh_command(p: &Program, dir: &std::path::Path) -> Command {
        let mut cmd = p.command();
        cmd.env("ZDOTDIR", dir).env("HOME", dir).stdin(Stdio::null()).stderr(Stdio::null());
        cmd
    }

    /// What `zsh_program_in_a_terminal` checks; run there under a terminal.
    fn zsh_runs_and_is_killed() {
        let d = zdotdir("echo 'Restored session: x'\nalias agent-x='printf \"%s|\" '\n");
        let p = Program::Shell { shell: ZSH.into(), command: "agent-x".into() };
        let out = zsh_command(&p, d.path()).args(["a b", "c"]).output().unwrap();
        assert_eq!(p.after_start(&String::from_utf8_lossy(&out.stdout)), "a b|c|");

        let p = Program::Shell { shell: ZSH.into(), command: "sleep 30; :".into() };
        let mut child = zsh_command(&p, d.path()).stdout(Stdio::null()).spawn().unwrap();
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

    #[test]
    fn a_zsh_program_runs_its_alias_after_start_up_text() {
        if std::path::Path::new(ZSH).exists() {
            zsh_runs_and_is_killed();
        }
    }

    /// Run only by `a_zsh_program_runs_under_a_terminal`, whose terminal it
    /// has as its controlling terminal, as a Maya started from one does.
    #[test]
    #[ignore = "run under a terminal by a_zsh_program_runs_under_a_terminal"]
    fn zsh_program_in_a_terminal() {
        zsh_runs_and_is_killed();
    }

    /// An interactive zsh in a background process group of the terminal Maya
    /// was started from stops itself (SIGTTIN/SIGTTOU), so a shell program
    /// must not share that terminal.
    #[test]
    fn a_zsh_program_runs_under_a_terminal() {
        if std::path::Path::new(ZSH).exists() {
            passes_under_a_terminal("program::tests::zsh_program_in_a_terminal");
        }
    }

    /// Runs the ignored test `name` of this test binary with a new pty as its
    /// controlling terminal, as a Maya started from a terminal has one, and
    /// fails when it fails or takes more than 30 s.
    pub(crate) fn passes_under_a_terminal(name: &str) {
        use std::os::fd::FromRawFd;
        use std::os::unix::process::CommandExt;
        let (mut master, mut slave) = (0, 0);
        // SAFETY: openpty writes the two descriptors it opens; the rest may be null.
        let opened = unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut::<libc::termios>(), std::ptr::null_mut::<libc::winsize>()) };
        assert_eq!(opened, 0, "no pty");
        // SAFETY: each descriptor was just opened here and is owned once.
        let (mut master, slave) = unsafe { (std::fs::File::from_raw_fd(master), std::fs::File::from_raw_fd(slave)) };
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", name, "--ignored", "--test-threads=1"]);
        cmd.stdin(slave.try_clone().unwrap()).stdout(slave.try_clone().unwrap()).stderr(slave.try_clone().unwrap());
        // SAFETY: setsid and ioctl are async-signal-safe and touch no memory.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().unwrap();
        drop(slave);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // Ends in EIO once every end of the terminal is closed; what was read is kept.
            let mut out = Vec::new();
            let _ = std::io::Read::read_to_end(&mut master, &mut out);
            let _ = tx.send(String::from_utf8_lossy(&out).into_owned());
        });
        let start = std::time::Instant::now();
        let status = loop {
            if let Some(st) = child.try_wait().unwrap() {
                break Some(st);
            }
            if start.elapsed().as_secs() > 30 {
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        if status.is_none() {
            let pid = i32::try_from(child.id()).unwrap();
            // SAFETY: ends the test run's own process group, which it leads.
            unsafe { libc::killpg(pid, libc::SIGKILL) };
            let _ = child.wait();
        }
        let out = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or_default();
        assert!(status.is_some(), "{name} hung under a terminal:\n{out}");
        assert!(status.is_some_and(|s| s.success()) && out.contains("1 passed"), "{out}");
    }
}
