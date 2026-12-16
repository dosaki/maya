//! A brain process spoken to in lines on stdin and stdout, whatever the
//! protocol: the process, a reader that stamps the output clock and feeds
//! the protocol, a ticker for what time alone ends, and the last bit of its
//! stderr for the reason it ended.
//!
//! The protocol, her stdin and the events share one lock, so the lines
//! written and the events sent keep their order. In debug and test builds
//! a protocol that panics ends her session with `Exited` rather than
//! poisoning that lock; release builds abort on a panic (`panic = "abort"`
//! in Cargo.toml), so there a panic ends the whole app.

use std::io::{BufRead, BufReader, Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::driver::{Driver, Event, Launch};
use crate::program::Program;

/// How much of her stderr is kept for the reason her process ended.
pub const STDERR_TAIL_BYTES: usize = 2_048;
/// How long the end of her stdout waits for the end of her stderr.
const STDERR_WAIT: Duration = Duration::from_millis(500);
/// How long an interrupted process has to end before it is killed and
/// started again (see `Protocol::relaunch`).
pub const RELAUNCH_GRACE: Duration = Duration::from_secs(3);

/// A protocol with no process in it: lines in, events and lines to write
/// out (one string may hold several lines, each newline-terminated).
pub trait Protocol: Send + 'static {
    /// Her agent's name, for the log and the reason her process ended.
    fn label(&self) -> &'static str;
    /// What to write as soon as the process runs, and again as soon as a
    /// relaunched one does (see `relaunch`).
    fn start(&mut self) -> Option<String> {
        None
    }
    fn line(&mut self, line: &str) -> (Vec<Event>, Option<String>);
    fn send(&mut self, text: &str) -> (Vec<Event>, Option<String>);
    /// Stops her running turn (and whatever else the agent can stop).
    fn cancel(&mut self, now_ms: u64) -> (Vec<Event>, Option<String>);
    /// What time alone ends; `last_output_ms` is the output clock.
    fn tick(&mut self, _now_ms: u64, _last_output_ms: u64) -> Vec<Event> {
        vec![]
    }
    /// The line asking her agent to compact; `Err("unsupported")` where
    /// it compacts itself.
    fn compact(&mut self) -> Result<(Vec<Event>, String), String> {
        Err("unsupported".into())
    }
    fn background_subagents(&self) -> bool;
    fn assumed_session_id(&self) -> Option<String> {
        None
    }
    /// Asked after each `cancel`: the arguments to start her process again
    /// with, for an agent that cannot stop a turn in-band. Her process is
    /// interrupted (SIGINT on unix, killed elsewhere) and, once it has
    /// ended, started again with these, behind the same driver: its last
    /// lines and its end are dropped, so no `Exited` comes of it, and
    /// `start` runs again for the new one. None (the default) keeps it.
    fn relaunch(&mut self) -> Option<Vec<String>> {
        None
    }
}

/// The last `STDERR_TAIL_BYTES` of her stderr. A shell program's tail
/// leaves out the warnings an interactive shell prints with no terminal.
#[derive(Clone, Default)]
struct Tail(Arc<Mutex<Vec<u8>>>, bool);

impl Tail {
    fn new(shell: bool) -> Self {
        Tail(Arc::default(), shell)
    }

    fn push(&self, bytes: &[u8]) {
        let mut t = self.0.lock().unwrap();
        t.extend_from_slice(bytes);
        let over = t.len().saturating_sub(STDERR_TAIL_BYTES);
        t.drain(..over);
    }

    /// `why`, with what she last wrote to stderr, on one line.
    fn reason(&self, why: String) -> String {
        let t = self.0.lock().unwrap();
        let text = String::from_utf8_lossy(&t);
        let said: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !(self.1 && crate::program::is_shell_noise(l))).collect();
        if said.is_empty() {
            why
        } else {
            format!("{why} (stderr: {})", said.join(" | "))
        }
    }
}

struct Shared<P> {
    protocol: P,
    stdin: Option<ChildStdin>,
    events: Sender<Event>,
    stderr: Tail,
    /// `Exited` went out: nothing follows it.
    done: bool,
    /// Which of her processes is hers: the lines and the end of an earlier
    /// one (stopped for a relaunch) are dropped.
    generation: u64,
    /// One is being started again.
    relaunching: bool,
    /// Shut down: no process is started again.
    closed: bool,
}

impl<P: Protocol> Shared<P> {
    fn write(&mut self, line: &str) -> Result<(), String> {
        let stdin = self.stdin.as_mut().ok_or("the brain is shut down")?;
        stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush()).map_err(|e| format!("cannot write to the brain: {e}"))
    }

    /// Writes `line`, if any, logging a failure.
    fn write_logged(&mut self, line: Option<String>) {
        if let Some(line) = line {
            if let Err(e) = self.write(&line) {
                crate::log::line("brain", format!("{}: {e}", self.protocol.label()));
            }
        }
    }

    /// Runs `f` on the protocol. In debug and test builds a panic in it ends
    /// her session with `Exited` (the protocol's state is not trusted again)
    /// and gives None; it is caught under the lock, so the lock is not
    /// poisoned. Release builds abort on a panic, so nothing is caught there.
    fn guarded<T>(&mut self, what: &str, f: impl FnOnce(&mut P) -> T) -> Option<T> {
        if self.done {
            return None;
        }
        match catch_unwind(AssertUnwindSafe(|| f(&mut self.protocol))) {
            Ok(t) => Some(t),
            Err(_) => {
                let why = format!("Maya could not handle {what} from {}", self.protocol.label());
                crate::log::line("brain", &why);
                self.emit(vec![Event::Exited(why)]);
                None
            }
        }
    }

    /// Sends `events` in order; an `Exited` among them ends her session:
    /// her stdin closes, the reason gets her stderr's tail, and nothing
    /// more is sent.
    fn emit(&mut self, events: Vec<Event>) {
        for e in events {
            if self.done {
                return;
            }
            let e = match e {
                Event::Exited(why) => {
                    self.done = true;
                    self.stdin = None;
                    Event::Exited(self.stderr.reason(why))
                }
                e => e,
            };
            let _ = self.events.send(e);
        }
    }
}

/// A brain process driven by `P`.
pub struct LineDriver<P: Protocol> {
    /// Her process now: another after a relaunch.
    child: Arc<Mutex<Child>>,
    shared: Arc<Mutex<Shared<P>>>,
    background: bool,
    assumed: Option<String>,
    /// When she last wrote a line: see `Driver::output_clock`.
    last_output: Arc<AtomicU64>,
    /// How her process is started, for a relaunch.
    launch: Launch,
    env: Vec<(String, String)>,
}

/// Starts `l.program` with `args` (and `env` on top of the clean
/// environment) in `l.cwd`, its stdio piped.
fn start_process(l: &Launch, args: &[String], env: &[(String, String)]) -> Result<Child, String> {
    std::fs::create_dir_all(&l.cwd).map_err(|e| format!("cannot create {}: {e}", l.cwd.display()))?;
    let mut cmd = l.program.command();
    cmd.args(args)
        .current_dir(&l.cwd)
        .env_clear()
        .envs(crate::launch::clean_env(std::env::vars()))
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd.spawn().map_err(|e| format!("cannot start {}: {e}", program_name(&l.program)))
}

/// What a failed start names: the binary's path, or the shell command.
fn program_name(p: &Program) -> String {
    match p {
        Program::Binary(path) => path.display().to_string(),
        Program::Shell { command, .. } => command.clone(),
    }
}

/// Feeds `child`'s stdout to the protocol as process `generation`, stamping
/// the output clock, and keeps its stderr's tail (returned, for `Shared`).
/// A shell `program`'s lines up to its `START` line are the shell's own and
/// never reach the protocol (they still stamp the clock). Its end is
/// `Exited` unless a later process has replaced it. Gives her stdin.
fn attach<P: Protocol>(shared: &Arc<Mutex<Shared<P>>>, child: &mut Child, program: &Program, generation: u64, stamp: Arc<AtomicU64>, label: &'static str) -> Result<(Option<ChildStdin>, Tail), String> {
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stderr = child.stderr.take();
    let tail = Tail::new(matches!(program, Program::Shell { .. }));
    let (stderr_done, stderr_ended) = std::sync::mpsc::channel::<()>();
    if let Some(mut err) = stderr {
        let tail = tail.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                tail.push(&buf[..n]);
            }
            let _ = stderr_done.send(());
        });
    }
    let reader_shared = shared.clone();
    let mut shell_start_up = matches!(program, Program::Shell { .. });
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let line = String::from_utf8_lossy(&buf).into_owned();
            let mut s = reader_shared.lock().unwrap();
            if s.done || s.generation != generation {
                return;
            }
            // Any line of hers shows she is alive, whether or not it is an
            // event; a stopped process's late lines do not.
            stamp.store(crate::now_ms(), Ordering::SeqCst);
            if shell_start_up {
                shell_start_up = !crate::program::is_start_line(&line);
                continue;
            }
            let Some((events, back)) = s.guarded("a line", |p| p.line(&line)) else { return };
            s.write_logged(back);
            s.emit(events);
        }
        // Her last words on stderr come with the reason.
        let _ = stderr_ended.recv_timeout(STDERR_WAIT);
        let mut s = reader_shared.lock().unwrap();
        if s.generation == generation {
            s.emit(vec![Event::Exited(format!("the {label} process ended"))]);
        }
    });
    Ok((stdin, tail))
}

/// Starts `l.binary` with `args` (and `env` on top of the clean
/// environment) in `l.cwd`, spoken to by `protocol`. Events arrive on
/// `events`; `Exited` is the last one.
pub fn spawn<P: Protocol>(l: &Launch, args: Vec<String>, env: &[(&str, &str)], mut protocol: P, events: Sender<Event>) -> Result<LineDriver<P>, String> {
    let label = protocol.label();
    let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let mut child = start_process(l, &args, &env)?;
    let first = protocol.start();
    let (background, assumed) = (protocol.background_subagents(), protocol.assumed_session_id());
    let shared = Arc::new(Mutex::new(Shared { protocol, stdin: None, events, stderr: Tail::default(), done: false, generation: 0, relaunching: false, closed: false }));
    let last_output = Arc::new(AtomicU64::new(0));
    {
        let mut s = shared.lock().unwrap();
        let (stdin, tail) = attach(&shared, &mut child, &l.program, 0, last_output.clone(), label)?;
        (s.stdin, s.stderr) = (stdin, tail);
        s.write_logged(first);
    }
    let (clock, ticker_shared) = (last_output.clone(), shared.clone());
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(200));
        let mut s = ticker_shared.lock().unwrap();
        if s.done {
            return;
        }
        let Some(events) = s.guarded("the time", |p| p.tick(crate::now_ms(), clock.load(Ordering::SeqCst))) else { return };
        s.emit(events);
    });
    Ok(LineDriver { child: Arc::new(Mutex::new(child)), shared, background, assumed, last_output, launch: l.clone(), env })
}

/// Asks her process to stop its turn and end: SIGINT on unix (to the
/// shell and the agent below it, for a shell program); elsewhere, where
/// there is none to send, it is killed.
#[cfg(unix)]
fn interrupt_process(child: &mut Child, program: &Program) {
    if matches!(program, Program::Shell { .. }) {
        crate::program::signal_tree(child, libc::SIGINT);
        return;
    }
    // SAFETY: kill(2) on the pid of a child not yet waited for.
    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGINT);
    }
}

#[cfg(not(unix))]
fn interrupt_process(child: &mut Child, _program: &Program) {
    let _ = child.kill();
}

/// Kills her process and waits for it: a shell program's whole tree, so
/// the agent the shell started ends too.
fn kill_process(child: &mut Child, program: &Program) {
    match program {
        Program::Binary(_) => {
            let _ = child.kill();
            let _ = child.wait();
        }
        Program::Shell { .. } => crate::program::kill_tree(child),
    }
}

impl<P: Protocol> LineDriver<P> {
    pub fn pid(&self) -> u32 {
        self.child.lock().unwrap().id()
    }

    /// Interrupts her process and, once it has ended (or been killed after
    /// `RELAUNCH_GRACE`), starts another with `args` in its place, as
    /// process `generation`. A start that fails ends her session.
    fn relaunch(&self, generation: u64, args: Vec<String>) {
        interrupt_process(&mut self.child.lock().unwrap(), &self.launch.program);
        let (child, shared, clock, l, env) = (self.child.clone(), self.shared.clone(), self.last_output.clone(), self.launch.clone(), self.env.clone());
        std::thread::spawn(move || {
            let deadline = Instant::now() + RELAUNCH_GRACE;
            loop {
                let mut c = child.lock().unwrap();
                match c.try_wait() {
                    Ok(None) if Instant::now() < deadline => {}
                    Ok(None) => {
                        kill_process(&mut c, &l.program);
                        break;
                    }
                    _ => break,
                }
                drop(c);
                std::thread::sleep(Duration::from_millis(20));
            }
            // Under her lock, so a shutdown either comes first and nothing
            // starts, or comes after and finds the new process.
            let mut s = shared.lock().unwrap();
            let label = s.protocol.label();
            if s.done || s.generation != generation {
                return;
            }
            if s.closed {
                s.emit(vec![Event::Exited(format!("the {label} process ended"))]);
                return;
            }
            let started = start_process(&l, &args, &env).and_then(|mut new| {
                let attached = attach(&shared, &mut new, &l.program, generation, clock, label);
                *child.lock().unwrap() = new;
                attached
            });
            match started {
                Ok((stdin, tail)) => {
                    (s.stdin, s.stderr, s.relaunching) = (stdin, tail, false);
                    crate::log::line("brain", format!("{label}: started again after a stop"));
                    let first = s.guarded("a start", |p| p.start()).flatten();
                    s.write_logged(first);
                }
                Err(e) => s.emit(vec![Event::Exited(format!("cannot start {label} again: {e}"))]),
            }
        });
    }
}

impl<P: Protocol> Driver for LineDriver<P> {
    fn send(&mut self, text: &str) -> Result<(), String> {
        let mut s = self.shared.lock().unwrap();
        if s.done {
            return Err("her session has ended".into());
        }
        let (events, line) = s.guarded("a message", |p| p.send(text)).ok_or("her session has ended")?;
        if let Some(line) = line {
            s.write(&line)?;
        }
        s.emit(events);
        Ok(())
    }

    fn interrupt(&mut self) -> Result<(), String> {
        let mut s = self.shared.lock().unwrap();
        let Some((events, line)) = s.guarded("a stop", |p| p.cancel(crate::now_ms())) else { return Ok(()) };
        let wrote = match line {
            Some(line) => s.write(&line),
            None => Ok(()),
        };
        s.emit(events);
        // An agent that cannot stop in-band is started again; its old
        // process's lines and end are dropped from now.
        if let Some(args) = s.guarded("a stop", |p| p.relaunch()).flatten() {
            if !s.relaunching {
                s.relaunching = true;
                s.generation += 1;
                s.stdin = None;
                let generation = s.generation;
                drop(s);
                self.relaunch(generation, args);
            }
        }
        wrote
    }

    fn compact(&mut self) -> Result<(), String> {
        let mut s = self.shared.lock().unwrap();
        let (events, line) = s.guarded("a compaction", |p| p.compact()).ok_or("her session has ended")??;
        s.write(&line)?;
        s.emit(events);
        Ok(())
    }

    fn background_subagents(&self) -> bool {
        self.background
    }

    fn assumed_session_id(&self) -> Option<String> {
        self.assumed.clone()
    }

    fn output_clock(&self) -> Option<Arc<AtomicU64>> {
        Some(self.last_output.clone())
    }

    fn shutdown(&mut self) {
        {
            let mut s = self.shared.lock().unwrap();
            s.closed = true;
            s.stdin = None;
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if matches!(self.child.lock().unwrap().try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        kill_process(&mut self.child.lock().unwrap(), &self.launch.program);
    }
}

/// Shutting down waits for the process (or kills and waits), so one that
/// exited on its own leaves no zombie behind once dropped.
impl<P: Protocol> Drop for LineDriver<P> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::model::Harness;

    #[test]
    fn a_shell_programs_job_control_warnings_are_not_her_last_words() {
        let noise = b"bash: cannot set terminal process group (-1): Inappropriate ioctl for device\nbash: no job control in this shell\n";
        let shell = Tail::new(true);
        shell.push(noise);
        assert_eq!(shell.reason("ended".into()), "ended", "the shell's own warnings are not a reason");
        shell.push(b"Error: Not logged in\n");
        assert_eq!(shell.reason("ended".into()), "ended (stderr: Error: Not logged in)");
        let binary = Tail::new(false);
        binary.push(noise);
        assert!(binary.reason("ended".into()).contains("no job control"), "a binary's stderr is kept as it is");
    }

    #[test]
    fn the_stderr_tail_keeps_the_last_bytes_on_one_line() {
        let t = Tail::default();
        assert_eq!(t.reason("ended".into()), "ended", "nothing on stderr: the reason alone");
        t.push(&vec![b'x'; 3_000]);
        t.push(b"\nError: Not logged in\n\n  run codex login\n");
        let r = t.reason("the Codex process ended".into());
        assert!(r.starts_with("the Codex process ended (stderr: "), "{r}");
        assert!(r.ends_with("| Error: Not logged in | run codex login)"), "{r}");
        assert!(!r.contains('\n'));
        assert!(t.0.lock().unwrap().len() <= STDERR_TAIL_BYTES);
    }

    /// Echoes each message back as her reply, one line per turn.
    #[cfg(unix)]
    struct Echo;

    #[cfg(unix)]
    impl Protocol for Echo {
        fn label(&self) -> &'static str {
            "Echo"
        }
        fn start(&mut self) -> Option<String> {
            Some("hello\n".into())
        }
        fn line(&mut self, line: &str) -> (Vec<Event>, Option<String>) {
            assert_ne!(line.trim(), "boom", "a protocol bug");
            (vec![Event::TurnEnded { text: line.trim().into(), context_tokens: None }], None)
        }
        fn send(&mut self, text: &str) -> (Vec<Event>, Option<String>) {
            (vec![Event::TurnStarted], Some(format!("{text}\n")))
        }
        fn cancel(&mut self, _now_ms: u64) -> (Vec<Event>, Option<String>) {
            (vec![], None)
        }
        fn background_subagents(&self) -> bool {
            false
        }
    }

    /// `Echo`, but a stop starts her process again.
    #[cfg(unix)]
    struct Restart;

    #[cfg(unix)]
    impl Protocol for Restart {
        fn label(&self) -> &'static str {
            "Restart"
        }
        fn line(&mut self, line: &str) -> (Vec<Event>, Option<String>) {
            Echo.line(line)
        }
        fn send(&mut self, text: &str) -> (Vec<Event>, Option<String>) {
            Echo.send(text)
        }
        fn cancel(&mut self, _now_ms: u64) -> (Vec<Event>, Option<String>) {
            (vec![], None)
        }
        fn background_subagents(&self) -> bool {
            false
        }
        fn relaunch(&mut self) -> Option<Vec<String>> {
            Some(vec![])
        }
    }

    /// Whether `pid` still runs once `within` has passed (or ends sooner).
    #[cfg(unix)]
    fn outlives(pid: i32, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        // SAFETY: probes (signal 0) a pid a test's process named.
        while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        if alive {
            // SAFETY: as above; the test is failing, so nothing is left running.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        alive
    }

    #[cfg(unix)]
    fn fake(script: &str) -> (std::path::PathBuf, Launch) {
        let dir = std::env::temp_dir().join(format!("maya-fake-stdio-{}", crate::launch::new_session_uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("agent");
        crate::test_script::write(&bin, &format!("#!/bin/sh\n{script}"));
        let l = Launch { agent: Harness::Other, program: Program::Binary(bin), model: None, cwd: dir.join("work"), system_prompt: String::new(), resume: None, writable: vec![] };
        (dir, l)
    }

    /// `fake(script)` run as a shell program through bash, with a home
    /// whose `.bashrc` is `rc`; the env to pass for that home.
    #[cfg(unix)]
    fn fake_shell(script: &str, rc: &str) -> (std::path::PathBuf, Launch, Vec<(String, String)>) {
        let (dir, mut l) = fake(script);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".bashrc"), rc).unwrap();
        let Program::Binary(bin) = &l.program else { unreachable!() };
        l.program = Program::Shell { shell: "/bin/bash".into(), command: crate::launch::shell_single_quote(&bin.to_string_lossy()) };
        (dir, l, vec![("HOME".into(), home.to_string_lossy().into_owned())])
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_programs_start_up_text_never_reaches_the_protocol() {
        let (dir, l, env) = fake_shell("read -r first\necho \"agent $first\"\ncat >/dev/null\n", "echo '{\"type\":\"bogus\"}'\necho 'Restored session: x'\n");
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut d = spawn(&l, vec![], &env, Echo, tx).unwrap();
        let wait = Duration::from_secs(10);
        assert_eq!(rx.recv_timeout(wait).unwrap(), Event::TurnEnded { text: "agent hello".into(), context_tokens: None }, "the agent's line is the first the protocol sees");
        assert!(d.output_clock().unwrap().load(Ordering::SeqCst) > 0);
        d.shutdown();
        assert_eq!(rx.recv_timeout(wait).unwrap(), Event::Exited("the Echo process ended".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_programs_start_line_is_found_after_unterminated_start_up_text() {
        // iTerm2's shell integration prints an escape with no newline.
        let (dir, l, env) = fake_shell("read -r first\necho \"agent $first\"\ncat >/dev/null\n", "printf '\\033]1337;foo\\007'\n");
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut d = spawn(&l, vec![], &env, Echo, tx).unwrap();
        let wait = Duration::from_secs(10);
        assert_eq!(rx.recv_timeout(wait).unwrap(), Event::TurnEnded { text: "agent hello".into(), context_tokens: None });
        d.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_program_that_never_prints_its_start_line_passes_nothing_on() {
        // The rc ends the shell before the marker, after a line that looks like the agent's.
        let (dir, l, env) = fake_shell("echo never\n", "echo '{\"type\":\"bogus\"}'\nexit 0\n");
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let d = spawn(&l, vec![], &env, Echo, tx).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), Event::Exited("the Echo process ended".into()));
        assert!(d.output_clock().unwrap().load(Ordering::SeqCst) > 0, "its lines still stamp the clock");
        drop(d);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn shutting_down_a_shell_brain_ends_its_agent() {
        // The agent names its pid and ignores the end of her stdin, so only
        // a kill ends it; an interactive shell may give it a group of its own.
        let (dir, l, env) = fake_shell("echo $$\nexec sleep 30\n", "");
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut d = spawn(&l, vec![], &env, Echo, tx).unwrap();
        let Event::TurnEnded { text, .. } = rx.recv_timeout(Duration::from_secs(10)).unwrap() else { panic!("no pid") };
        let agent: i32 = text.parse().unwrap();
        d.shutdown();
        assert!(!outlives(agent, Duration::from_secs(3)), "her agent outlived the shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_brain_started_again_after_a_stop_ends_its_old_agent() {
        // The agent names its pid and ignores SIGINT, so the stop's grace
        // ends with a kill.
        let (dir, l, env) = fake_shell("echo $$\ntrap '' INT\nexec sleep 30\n", "echo noise\n");
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut d = spawn(&l, vec![], &env, Restart, tx).unwrap();
        let pid = |e: Event| match e {
            Event::TurnEnded { text, .. } => text.parse::<i32>().unwrap(),
            e => panic!("{e:?}"),
        };
        let first = pid(rx.recv_timeout(Duration::from_secs(10)).unwrap());
        d.interrupt().unwrap();
        assert!(!outlives(first, RELAUNCH_GRACE + Duration::from_secs(3)), "the old agent outlived the stop");
        let second = pid(rx.recv_timeout(Duration::from_secs(10)).unwrap());
        assert_ne!(first, second, "a new agent, its shell's start-up text dropped again");
        d.shutdown();
        assert!(!outlives(second, Duration::from_secs(3)), "the new agent outlived the shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_process_that_fails_to_start_ends_with_its_stderr() {
        let (dir, l) = fake("read -r first\necho \"Error: Not logged in ($first)\" >&2\nexit 1\n");
        let (tx, rx) = std::sync::mpsc::channel();
        let d = spawn(&l, vec![], &[], Echo, tx).unwrap();
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Exited(why) => assert_eq!(why, "the Echo process ended (stderr: Error: Not logged in (hello))"),
            e => panic!("{e:?}"),
        }
        drop(d);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_protocol_that_panics_ends_her_session_without_poisoning_the_lock() {
        let (dir, l) = fake("read -r first\necho boom\ncat >/dev/null\n");
        let (tx, rx) = std::sync::mpsc::channel();
        let mut d = spawn(&l, vec![], &[], Echo, tx).unwrap();
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Exited(why) => assert!(why.starts_with("Maya could not handle a line from Echo"), "{why}"),
            e => panic!("{e:?}"),
        }
        assert_eq!(d.send("hi"), Err("her session has ended".into()), "the lock still works");
        assert_eq!(d.interrupt(), Ok(()));
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err(), "Exited is the last event");
        drop(d);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn lines_go_both_ways_and_the_environment_is_passed() {
        let (dir, l) = fake("read -r first\nread -r msg\necho \"$msg $MAYA_TEST_VAR\"\ncat >/dev/null\n");
        let (tx, rx) = std::sync::mpsc::channel();
        let mut d = spawn(&l, vec![], &[("MAYA_TEST_VAR", "set")], Echo, tx).unwrap();
        assert!(!d.background_subagents());
        assert_eq!(d.compact(), Err("unsupported".into()));
        d.send("hi").unwrap();
        let wait = Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(wait).unwrap(), Event::TurnStarted);
        assert_eq!(rx.recv_timeout(wait).unwrap(), Event::TurnEnded { text: "hi set".into(), context_tokens: None });
        assert!(d.output_clock().unwrap().load(Ordering::SeqCst) > 0);
        d.shutdown();
        assert_eq!(rx.recv_timeout(wait).unwrap(), Event::Exited("the Echo process ended".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
