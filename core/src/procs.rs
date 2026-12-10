//! One look at the machine's processes, shared by everything a refresh
//! needs from them: the process tree (Kiro's locks, Native terminals, a
//! session's terminal tab, OpenCode windows) and the Codex and Antigravity
//! TUIs. It is taken without the store's lock held.
//!
//! macOS reads it from the kernel (`KERN_PROC_ALL` and `KERN_PROCARGS2`,
//! as `ps` itself does) rather than spawning `ps`, which takes 0.2 to 0.4 s
//! there; the listing takes about 6 ms. Linux runs `ps` once and reads the command
//! lines of the processes on a terminal from `/proc`. Each field is what
//! `ps -axo pid=,ppid=,tty=,comm=` and `ps -axo pid=,tty=,command=` print.

use crate::foreign::Proc;
use crate::model::Harness;

/// The machine's processes at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Every process with its parent, terminal and program.
    pub tree: Vec<Proc>,
    /// `(pid, tty, harness)` for every Codex or Antigravity TUI.
    pub tuis: Vec<(i32, String, Harness)>,
}

/// The program of a process from what `ps` prints as its `comm`: after the
/// last `/` of its path, up to any argument.
pub fn program_of(comm: &str) -> String {
    let base = comm.rsplit('/').next().unwrap_or(comm);
    base.split_whitespace().next().unwrap_or("").to_string()
}

/// The harness of a TUI from `tty` (as `ps` prints it) and `command` (its
/// arguments joined by spaces, as `ps -o command=` prints them): a `codex`
/// or `agy` program on a terminal. Helpers such as `codex app-server` are
/// not sessions.
pub fn tui_of(tty: &str, command: &str) -> Option<Harness> {
    if tty == "??" || tty == "?" || tty == "-" {
        return None;
    }
    let mut parts = command.split_whitespace();
    let cmd = parts.next()?;
    let harness = match cmd.rsplit('/').next().unwrap_or(cmd) {
        "codex" => Harness::Codex,
        "agy" => Harness::Antigravity,
        _ => return None,
    };
    if harness == Harness::Codex && parts.next() == Some("app-server") {
        return None;
    }
    Some(harness)
}

/// The processes now, the TUIs among them.
pub fn snapshot() -> Snapshot {
    list(true)
}

/// The processes now; the TUIs only with `tuis` (else none are listed),
/// where finding them costs more than the tree: on Windows each one's
/// console is attached to.
#[cfg(target_os = "macos")]
pub fn list(tuis: bool) -> Snapshot {
    // The arguments that name a TUI are read for the tree's programs anyway.
    let mut snap = mac::snapshot();
    if !tuis {
        snap.tuis.clear();
    }
    snap
}

/// The processes now: one `ps` for the tree, then with `tuis` the command
/// line of each process on a terminal from `/proc` (what `ps -o command=` prints).
#[cfg(target_os = "linux")]
pub fn list(tuis: bool) -> Snapshot {
    let out = crate::command("ps").args(["-axo", "pid=,ppid=,tty=,comm="]).stdin(std::process::Stdio::null()).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let tree = crate::foreign::parse_ps_tree(&text);
    if !tuis {
        return Snapshot { tree, tuis: vec![] };
    }
    let tuis = tree
        .iter()
        .filter_map(|p| {
            let tty = p.tty.as_deref()?;
            let raw = std::fs::read(format!("/proc/{}/cmdline", p.pid)).ok()?;
            let command = raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(String::from_utf8_lossy).collect::<Vec<_>>().join(" ");
            let name = tty.strip_prefix("/dev/").unwrap_or(tty);
            Some((p.pid, tty.to_string(), tui_of(name, &command)?))
        })
        .collect();
    Snapshot { tree, tuis }
}

/// Another Unix: the `ps` listings.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
pub fn list(tuis: bool) -> Snapshot {
    let ps = |fields: &str| crate::command("ps").args(["-axo", fields]).stdin(std::process::Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    Snapshot { tree: crate::foreign::parse_ps_tree(&ps("pid=,ppid=,tty=,comm=")), tuis: if tuis { crate::foreign::tui_processes(&ps("pid=,tty=,command=")) } else { vec![] } }
}

/// Windows: the toolhelp listing, which is cheap; a TUI's console key
/// attaches to its console, so only with `tuis`.
#[cfg(windows)]
pub fn list(tuis: bool) -> Snapshot {
    Snapshot { tree: crate::foreign::list_process_tree(), tuis: if tuis { crate::foreign::list_tui_processes() } else { vec![] } }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{program_of, tui_of, Snapshot};
    use crate::foreign::Proc;
    use std::ffi::CStr;
    use std::os::raw::{c_char, c_int, c_void};

    extern "C" {
        /// `<stdlib.h>`: the name of device `dev` under `/dev`, into `buf`;
        /// NULL when there is none. Unlike `devname` it keeps no static buffer.
        fn devname_r(dev: libc::dev_t, kind: libc::mode_t, buf: *mut c_char, len: c_int) -> *mut c_char;
    }

    /// `struct kinfo_proc` (`<sys/sysctl.h>`) is 648 bytes on both arm64 and
    /// x86_64 macOS; the fields read here sit at these offsets in it.
    const KINFO_SIZE: usize = 648;
    const P_STAT: usize = 36;
    const P_PID: usize = 40;
    const P_COMM: usize = 243;
    const P_COMM_LEN: usize = 17;
    const E_PPID: usize = 560;
    const E_TDEV: usize = 572;
    /// `p_stat` of a process that exited and was not yet reaped.
    const SZOMB: u8 = 5;

    /// One process as the kernel lists it for `ps`.
    struct Kinfo {
        pid: c_int,
        ppid: c_int,
        tdev: u32,
        comm: String,
        zombie: bool,
    }

    fn int_at(b: &[u8], at: usize) -> c_int {
        c_int::from_ne_bytes(b[at..at + 4].try_into().expect("4 bytes"))
    }

    fn kinfo_of(b: &[u8]) -> Kinfo {
        let comm = &b[P_COMM..P_COMM + P_COMM_LEN];
        let comm = CStr::from_bytes_until_nul(comm).map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
        Kinfo { pid: int_at(b, P_PID), ppid: int_at(b, E_PPID), tdev: int_at(b, E_TDEV) as u32, comm, zombie: b[P_STAT] == SZOMB }
    }

    /// Every process (`KERN_PROC_ALL`, what `ps -ax` reads): every user's.
    fn all() -> Vec<Kinfo> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL, 0];
        for _ in 0..3 {
            let mut size = 0usize;
            // SAFETY: a NULL buffer asks for the size the listing needs.
            if unsafe { libc::sysctl(mib.as_mut_ptr(), 4, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) } != 0 {
                return vec![];
            }
            // Room for processes started between the two calls.
            size += 64 * KINFO_SIZE;
            let mut buf = vec![0u8; size];
            // SAFETY: the kernel writes at most `size` bytes into `buf` and sets `size` to how many.
            if unsafe { libc::sysctl(mib.as_mut_ptr(), 4, buf.as_mut_ptr() as *mut c_void, &mut size, std::ptr::null_mut(), 0) } != 0 {
                // ENOMEM: more processes started than there was room for; ask again.
                continue;
            }
            return buf[..size].as_chunks::<KINFO_SIZE>().0.iter().map(|k| kinfo_of(k)).collect();
        }
        vec![]
    }

    /// `ps`'s `tty` column: the device's name under `/dev`, or `??` for none.
    /// `devname_r` scans `/dev` (about 0.7 ms a call here), so each device's
    /// name is kept once found: a device number names the same node for as
    /// long as Maya runs.
    fn tty_name(dev: u32) -> String {
        const NODEV: u32 = u32::MAX;
        static NAMES: std::sync::Mutex<Option<std::collections::HashMap<u32, String>>> = std::sync::Mutex::new(None);
        if dev == NODEV {
            return "??".into();
        }
        if let Some(name) = NAMES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).get(&dev) {
            return name.clone();
        }
        let mut buf = [0 as c_char; 64];
        // SAFETY: `devname_r` writes a NUL-terminated name of at most `len` bytes into `buf`.
        let name = unsafe {
            let p = devname_r(dev as libc::dev_t, libc::S_IFCHR, buf.as_mut_ptr(), buf.len() as c_int);
            if p.is_null() {
                return "??".into();
            }
            CStr::from_ptr(p).to_string_lossy().into_owned()
        };
        NAMES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(dev, name.clone());
        name
    }

    /// The most bytes a process's arguments and environment take (`kern.argmax`).
    fn argmax() -> usize {
        let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
        let mut value: c_int = 0;
        let mut size = std::mem::size_of::<c_int>();
        // SAFETY: reads one int into `value`.
        let ok = unsafe { libc::sysctl(mib.as_mut_ptr(), 2, &mut value as *mut _ as *mut c_void, &mut size, std::ptr::null_mut(), 0) } == 0;
        if ok && value > 0 {
            value as usize
        } else {
            1024 * 1024
        }
    }

    /// The arguments of `pid` (`KERN_PROCARGS2`, read into `buf`); None when
    /// they cannot be read: another user's process, or one that is gone.
    fn args(pid: c_int, buf: &mut [u8]) -> Option<Vec<String>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut size = buf.len();
        // SAFETY: the kernel writes at most `size` bytes into `buf` and sets `size` to how many.
        let ok = unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr() as *mut c_void, &mut size, std::ptr::null_mut(), 0) } == 0;
        if !ok {
            return None;
        }
        parse_procargs(&buf[..size])
    }

    /// The path of `pid`'s executable.
    fn path(pid: c_int) -> Option<String> {
        let mut b = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: writes at most `b.len()` bytes into `b` and returns how many.
        let n = unsafe { libc::proc_pidpath(pid, b.as_mut_ptr() as *mut c_void, b.len() as u32) };
        (n > 0).then(|| String::from_utf8_lossy(&b[..n as usize]).into_owned())
    }

    /// `KERN_PROCARGS2`'s layout: `argc` as an int, the executable's path,
    /// NUL padding, then `argc` NUL-terminated arguments (then the environment).
    pub(super) fn parse_procargs(b: &[u8]) -> Option<Vec<String>> {
        let n = std::mem::size_of::<c_int>();
        let argc = c_int::from_ne_bytes(b.get(..n)?.try_into().ok()?);
        let rest = &b[n..];
        // The executable's path, then the padding.
        let mut at = rest.iter().position(|&c| c == 0)?;
        while rest.get(at) == Some(&0) {
            at += 1;
        }
        let mut out = Vec::with_capacity(argc.max(0) as usize);
        for _ in 0..argc.max(0) {
            let s = rest.get(at..)?;
            let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
            out.push(String::from_utf8_lossy(&s[..end]).into_owned());
            at += end + 1;
            if at >= rest.len() {
                break;
            }
        }
        Some(out)
    }

    pub fn snapshot() -> Snapshot {
        let mut buf = vec![0u8; argmax()];
        let procs = all();
        let mut snap = Snapshot { tree: Vec::with_capacity(procs.len()), tuis: Vec::new() };
        for k in procs {
            let tty = tty_name(k.tdev);
            let args = if k.zombie { None } else { args(k.pid, &mut buf).filter(|a| !a.is_empty()) };
            // `ps` prints `argv[0]` as `comm`, and a zombie as `<defunct>`.
            // `ps` runs as root, so it reads every process's arguments; Maya
            // reads only her user's, and takes the executable's path for
            // another user's process (its `argv[0]` but for a login shell's
            // `-`), else the kernel's short name, as `ps` does when even it cannot.
            let comm = match &args {
                Some(a) => a[0].clone(),
                None if k.zombie => "<defunct>".into(),
                None => path(k.pid).unwrap_or(k.comm),
            };
            if let Some(h) = args.as_ref().and_then(|a| tui_of(&tty, &a.join(" "))) {
                snap.tuis.push((k.pid, format!("/dev/{tty}"), h));
            }
            snap.tree.push(Proc { pid: k.pid, ppid: k.ppid, tty: crate::tty::tty_from_ps(&tty), command: program_of(&comm) });
        }
        snap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tui_is_a_codex_or_agy_program_on_a_terminal() {
        assert_eq!(tui_of("ttys003", "/opt/homebrew/bin/codex --yolo"), Some(Harness::Codex));
        assert_eq!(tui_of("pts/2", "agy"), Some(Harness::Antigravity));
        assert_eq!(tui_of("ttys003", "codex app-server"), None, "a helper");
        assert_eq!(tui_of("??", "codex"), None, "no terminal (macOS)");
        assert_eq!(tui_of("?", "codex"), None, "no terminal (Linux)");
        assert_eq!(tui_of("ttys003", "node codex"), None);
        assert_eq!(tui_of("ttys003", ""), None);
    }

    #[test]
    fn the_program_is_the_base_name_before_any_argument() {
        assert_eq!(program_of("/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal"), "Terminal");
        assert_eq!(program_of("zsh (kiro-cli-term)"), "zsh");
        assert_eq!(program_of("-zsh"), "-zsh");
        assert_eq!(program_of(""), "");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn procargs_give_the_arguments_after_the_path_and_padding() {
        let mut b = 3i32.to_ne_bytes().to_vec();
        b.extend_from_slice(b"/bin/zsh\0\0\0\0-zsh\0-c\0echo hi\0HOME=/x\0");
        assert_eq!(mac::parse_procargs(&b), Some(vec!["-zsh".to_string(), "-c".into(), "echo hi".into()]));
        assert_eq!(mac::parse_procargs(&[1, 0]), None, "too short for argc");
    }

    /// What `ps -o <fields> -p <pid>` prints for one process, trimmed.
    #[cfg(unix)]
    fn ps(fields: &str, pid: i32) -> String {
        let out = std::process::Command::new("ps").args(["-o", fields, "-p", &pid.to_string()]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// The snapshot's record of this test process and of its parent is what
    /// `ps` prints for them: parent, terminal and program.
    #[cfg(unix)]
    #[test]
    fn the_snapshot_agrees_with_ps_on_this_process_and_its_parent() {
        let me = std::process::id() as i32;
        let snap = snapshot();
        let mine = snap.tree.iter().find(|p| p.pid == me).expect("this process is in the snapshot").clone();
        for pid in [me, mine.ppid] {
            let p = snap.tree.iter().find(|p| p.pid == pid).unwrap_or_else(|| panic!("{pid} is in the snapshot"));
            let line = ps("pid=,ppid=,tty=,comm=", pid);
            assert_eq!(crate::foreign::parse_ps_tree(&line), vec![p.clone()], "ps says {line:?}");
        }
    }

    /// A Codex TUI the test starts on a terminal of its own is found, with
    /// the tty `ps` names; the snapshot lists it as `ps -o command=` would.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_codex_program_on_a_terminal_is_a_tui() {
        let dir = tempfile::tempdir().unwrap();
        let codex = dir.path().join("codex");
        // A link: a copy of a system binary is killed for its signature.
        std::os::unix::fs::symlink("/bin/sleep", &codex).unwrap();
        // `script` runs the program on a pseudo-terminal it opens.
        let mut child = std::process::Command::new("script").args(["-q", "/dev/null"]).arg(&codex).arg("5").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let found = loop {
            let snap = snapshot();
            if let Some(t) = snap.tuis.iter().find(|t| snap.tree.iter().any(|p| p.pid == t.0 && p.ppid == child.id() as i32)) {
                break Some(t.clone());
            }
            if std::time::Instant::now() > deadline {
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let named = found.as_ref().map(|t| crate::tty::tty_from_ps(&ps("tty=", t.0)));
        let tree_only = list(false);
        let _ = child.kill();
        let _ = child.wait();
        let (_, tty, harness) = found.expect("the codex program is a TUI");
        assert_eq!(harness, Harness::Codex);
        assert_eq!(named, Some(Some(tty)), "the tty ps names");
        assert!(tree_only.tuis.is_empty() && !tree_only.tree.is_empty(), "the tree alone");
    }
}
