//! The `PATH` the user's own terminal has. An app opened from the Dock gets
//! launchd's bare `PATH`, and a login shell started with `-l -c` reads
//! `~/.zprofile` but not `~/.zshrc`, where tools such as Claude Code often
//! put their folder. So the interactive login shell is asked for its `PATH`
//! once, and Native terminals start with it.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// How long the login shell may take to say its `PATH`.
const PROBE_LIMIT: Duration = Duration::from_secs(10);

/// The `PATH` that `shell`'s interactive login shell sets, or None when it
/// fails, prints none or takes longer than `limit`.
pub fn probe(shell: &str, limit: Duration) -> Option<String> {
    use std::os::unix::process::CommandExt;
    let mut cmd = crate::command(shell);
    cmd.args(["-lic", &crate::forge::env::probe_line("PATH")]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    crate::launch::scrub_appimage_env(&mut cmd);
    // Its own session: an interactive shell then has no terminal to take
    // from a Maya started in one, and what its rc files start ends with it.
    // SAFETY: setsid is async-signal-safe and touches no memory.
    unsafe {
        cmd.pre_exec(|| if libc::setsid() == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    // Read up to the end marker, not to the end of the pipe: a process the
    // rc files leave running can hold the pipe open long after the shell.
    std::thread::spawn(move || {
        let end = format!("\n{}", crate::forge::env::END);
        let (mut out, mut buf) = (Vec::new(), [0u8; 4096]);
        while let Ok(n @ 1..) = std::io::Read::read(&mut stdout, &mut buf) {
            out.extend_from_slice(&buf[..n]);
            if String::from_utf8_lossy(&out).contains(&end) {
                break;
            }
        }
        let _ = tx.send(out);
    });
    let out = rx.recv_timeout(limit).ok();
    // Whatever the probe started ends with it, said or not. The shell is not
    // reaped until after this, so its pid still names the probe's session.
    if let Ok(pid) = i32::try_from(child.id()) {
        // SAFETY: signals the probe's own session, led by its shell.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let _ = child.kill();
    let _ = child.wait();
    crate::forge::env::parse_probe(&String::from_utf8_lossy(&out?), "PATH")
}

/// `shell_path` when the shell said one, else `own`; then each of `extra`
/// that neither lists, so an agent Maya finds there is found by the shell.
pub fn merged(shell_path: Option<&str>, own: &str, extra: &[PathBuf]) -> String {
    let mut dirs: Vec<PathBuf> = std::env::split_paths(shell_path.unwrap_or(own)).filter(|d| !d.as_os_str().is_empty()).collect();
    for d in extra {
        if !dirs.contains(d) {
            dirs.push(d.clone());
        }
    }
    std::env::join_paths(dirs).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| own.to_string())
}

/// The user's `PATH`, asked of the login shell the first time only. A
/// caller that comes while the shell is being asked waits for its answer.
pub fn get() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        let shell = std::env::var("SHELL").ok().filter(|s| std::path::Path::new(s).is_absolute() && std::path::Path::new(s).exists());
        let shell = shell.as_deref().unwrap_or(crate::launch::LOGIN_SHELL);
        let started = Instant::now();
        let found = probe(shell, PROBE_LIMIT);
        let took = started.elapsed().as_millis();
        match &found {
            Some(p) => crate::log::line("path", format!("{shell} gave a PATH of {} folders in {took} ms", std::env::split_paths(p).count())),
            None => crate::log::line("path", format!("{shell} gave no PATH in {took} ms; Native terminals use Maya's own and the agents' folders")),
        }
        merged(found.as_deref(), &std::env::var("PATH").unwrap_or_default(), &crate::launch::install_dirs())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_script;

    fn shell(dir: &std::path::Path, body: &str) -> String {
        let p = dir.join("fake-shell");
        test_script::write(&p, &format!("#!/bin/sh\n{body}\n"));
        p.display().to_string()
    }

    #[test]
    fn the_shell_is_asked_interactively_and_its_noise_is_ignored() {
        let d = tempfile::tempdir().unwrap();
        // Says the PATH only when run as `-lic <probe line>`, between rc noise.
        let sh = shell(d.path(), r#"[ "$1" = -lic ] || exit 9; echo 'Last login: today'; PATH=/u/.local/bin:/usr/bin; eval "$2"; echo bye"#);
        assert_eq!(probe(&sh, Duration::from_secs(5)).as_deref(), Some("/u/.local/bin:/usr/bin"));
    }

    #[test]
    fn a_shell_that_fails_or_says_nothing_gives_none() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(probe(&shell(d.path(), "echo PATH=/x; exit 1"), Duration::from_secs(5)), None);
        assert_eq!(probe(&shell(d.path(), "echo PATH=/x"), Duration::from_secs(5)), None, "no markers");
        assert_eq!(probe("/no/such/shell", Duration::from_secs(5)), None);
    }

    #[test]
    fn a_shell_that_hangs_is_given_up_on() {
        let d = tempfile::tempdir().unwrap();
        let started = Instant::now();
        assert_eq!(probe(&shell(d.path(), "sleep 30"), Duration::from_millis(300)), None);
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    }

    #[test]
    fn what_the_rc_files_leave_running_neither_holds_up_the_answer_nor_outlives_it() {
        let d = tempfile::tempdir().unwrap();
        let pid_file = d.path().join("pid");
        // The sleep keeps the shell's stdout open after the shell exits.
        let sh = shell(d.path(), &format!(r#"sleep 30 & echo $! > '{}'; PATH=/a; eval "$2""#, pid_file.display()));
        let started = Instant::now();
        assert_eq!(probe(&sh, Duration::from_secs(5)).as_deref(), Some("/a"));
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
        // SAFETY: signal 0 only asks whether the process exists.
        let gone = || unsafe { libc::kill(pid, 0) } != 0;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !gone() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(gone(), "the rc's sleep {pid} was left running");
    }

    #[test]
    fn the_shells_path_wins_and_the_agents_folders_are_added_once() {
        let extra = [PathBuf::from("/u/.local/bin"), PathBuf::from("/opt/homebrew/bin")];
        assert_eq!(merged(Some("/u/.local/bin:/usr/bin"), "/usr/bin:/bin", &extra), "/u/.local/bin:/usr/bin:/opt/homebrew/bin");
        assert_eq!(merged(None, "/usr/bin:/bin", &extra), "/usr/bin:/bin:/u/.local/bin:/opt/homebrew/bin", "without the shell's, Maya's own");
        assert_eq!(merged(None, "", &extra[..1]), "/u/.local/bin");
    }
}
