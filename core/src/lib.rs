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
pub mod deployments;
pub mod diff;
pub mod events;
pub mod foreign;
pub mod forge;
pub mod grok;
pub mod kiro;
pub mod hook_install;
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
pub mod procs;
pub mod pr;
pub mod registry;
pub mod remembered;
pub mod resume;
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

/// A `Command` for `program` that, on Windows, opens no console window:
/// Maya is a windowed app, and every console program it runs (git,
/// curl, claude -p) would otherwise flash one up.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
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
