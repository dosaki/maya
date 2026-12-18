pub mod actions;
pub mod agents;
pub mod answer;
pub mod antigravity;
pub mod asks;
pub mod attachments;
pub mod brain;
pub mod claude_menus;
pub mod codex;
pub mod codex_hooks;
pub mod collect;
pub mod commands;
pub mod config;
pub mod context;
pub mod custom_agent;
pub mod deployments;
pub mod diff;
pub mod events;
pub mod foreign;
pub mod forge;
pub mod grok;
pub mod kiro;
pub mod hook_install;
pub mod image;
pub mod mcp_install;
pub mod inbox;
pub mod interpreter;
pub mod launch;
pub mod log;
pub mod model;
pub mod native;
pub mod net;
pub mod notify;
pub mod opencode;
pub mod pending_names;
pub mod pricing;
pub mod program;
pub mod procs;
pub mod pr;
pub mod registry;
pub mod remembered;
pub mod resume;
pub mod routine;
pub mod reviews;
pub mod session_pick;
pub mod speech;
pub mod state;
pub mod terminal_choice;
pub mod statusline;
pub mod store;
pub mod terminal;
pub mod terminal_tmux;
#[cfg(all(test, unix))]
mod test_script;
pub mod transcript;
pub mod usage;
#[cfg(unix)]
pub mod user_path;
pub mod tty;
pub mod update;
pub mod voice_server;
pub mod wake;
pub mod watcher;
pub mod whats_new;
pub mod window;
pub mod work;
pub mod work_items;
pub mod worktree;
#[cfg(target_os = "macos")]
pub mod notify_mac;
#[cfg(windows)]
pub mod notify_win;
#[cfg(windows)]
pub mod win_console;
#[cfg(windows)]
pub mod win_process;

/// `~/.claude`, or `/.claude` when the home directory is unknown.
pub fn claude_dir() -> std::path::PathBuf {
    claude_dir_of(dirs::home_dir())
}

/// The Claude folder of `home`, or `/.claude` when there is none.
pub fn claude_dir_of(home: Option<std::path::PathBuf>) -> std::path::PathBuf {
    home.unwrap_or_else(|| std::path::PathBuf::from("/")).join(".claude")
}

/// Variables for every program Maya runs in the background. On Windows
/// they stop Antigravity's updater: `agy` starts it detached, with no
/// console, and the `agy --version` it runs then opens a console window of
/// its own, which `CREATE_NO_WINDOW` on `agy` itself cannot prevent. (The
/// value must be `true`, in lower case.) A session the user runs in a
/// terminal is not started with these, so `agy` still updates itself there.
#[cfg(windows)]
pub const BACKGROUND_ENV: &[(&str, &str)] = &[("AGY_CLI_DISABLE_AUTO_UPDATE", "true")];
#[cfg(not(windows))]
pub const BACKGROUND_ENV: &[(&str, &str)] = &[];

/// A `Command` for `program` that, on Windows, opens no console window:
/// Maya is a windowed app, and every console program it runs (git,
/// curl, claude -p) would otherwise flash one up. It carries
/// `BACKGROUND_ENV`; a caller that clears the environment adds it back
/// (`launch::clean_env` does).
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.envs(BACKGROUND_ENV.iter().copied());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Epoch milliseconds now.
pub fn now_ms() -> u64 {
    store::now_ms()
}
