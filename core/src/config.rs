use crate::custom_agent::{CustomAgent, KINDS};
use crate::model::Harness;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum NetworkRole {
    #[default]
    Off,
    Main,
    Assistant,
}

/// A Maya the main has paired with; `key` is who it is.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PairedAssistant {
    pub id: String,
    pub name: String,
    pub hostname: String,
    pub platform: String,
    /// Its public key (base64), pinned at pairing; empty for a protocol 1
    /// entry, which `drop_insecure_pairings` removes.
    #[serde(default)]
    pub key: String,
    /// The peer's IP address as the main last saw it; shown, not trusted.
    #[serde(default)]
    pub address: String,
    /// When it last connected or disconnected (epoch millis), so a main
    /// restarted since still says when it last saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<u64>,
    /// May see and control every session in the pool: set at pairing when
    /// the Maya asked (`CAP_MIRROR`), and by the main's switch.
    #[serde(default)]
    pub mirror: bool,
    /// The group version at which this entry was last added, paired again
    /// or removed; a removal only beats an entry of an older or equal
    /// generation.
    #[serde(default)]
    pub generation: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct NetworkConfig {
    pub role: NetworkRole,
    /// The main's listening port; 0 means `protocol::DEFAULT_PORT`.
    pub port: u16,
    pub main_host: String,
    pub main_port: u16,
    /// The assistant's display name; blank means the hostname.
    pub name: String,
    /// The main's public key (base64), pinned at pairing; empty until then.
    pub main_key: String,
    /// Protocol 1 pairings were dropped on update: Settings says to pair again.
    pub pair_again: bool,
    /// This Maya's copy of the group: every live member but itself. The
    /// name stays for config compatibility.
    pub assistants: Vec<PairedAssistant>,
    /// Tombstones: members removed from the group, kept so a removal
    /// reaches every device.
    pub removed: Vec<PairedAssistant>,
    /// The version of the group this Maya holds.
    pub group_version: u64,
    /// The port of the redirect listener a main keeps after it hands over
    /// to another main; 0 means none.
    pub redirect_port: u16,
    /// The relay the group reaches its members through, if any.
    pub relay: Option<crate::net::relay_proto::RelayInfo>,
    /// Relays the group left (Stop using the relay, or a Join of another)
    /// that could not be told to forget the group. Each is asked again when
    /// the main starts and at the next relay action, and New key asks them
    /// all first: they may still let this Maya's key in.
    pub relay_forget_pending: Vec<crate::net::relay_proto::RelayInfo>,
    /// Relays that may still hold this Maya's key as their main: it stopped
    /// being the main (Main turned off, or Make main before the relay heard
    /// of the hand-over) while the group used them. New key asks each to
    /// forget with the old key first. Unlike `relay_forget_pending` nothing
    /// retries them: the group may still be in use there.
    pub relay_main_held: Vec<crate::net::relay_proto::RelayInfo>,
    /// A protocol 1 assistant's token: read only to tell a pairing that
    /// was dropped from a host typed but never paired; never written.
    #[serde(default, rename = "token", skip_serializing)]
    pub legacy_token: String,
}

impl NetworkConfig {
    /// The redirect listener is no longer needed.
    pub fn end_redirect(&mut self) {
        self.redirect_port = 0;
    }

    /// An assistant saved before the group existed knew its main only by
    /// `main_key`: the main joins the list, so the devices show it.
    pub fn list_main(&mut self) {
        if self.role != NetworkRole::Assistant || self.main_key.is_empty() || self.assistants.iter().any(|a| a.key == self.main_key) {
            return;
        }
        self.assistants.push(PairedAssistant {
            id: self.main_key.clone(),
            name: self.main_host.clone(),
            hostname: self.main_host.clone(),
            platform: String::new(),
            key: self.main_key.clone(),
            address: self.main_host.clone(),
            last_seen: None,
            mirror: false,
            generation: 0,
        });
    }

    /// Protocol 1 pairings (tokens, no keys) cannot connect any more: they
    /// go, and Settings tells the user to pair again.
    pub fn drop_insecure_pairings(&mut self) {
        let before = self.assistants.len();
        self.assistants.retain(|a| !a.key.is_empty());
        // Whatever the role now: an assistant switched Off still held a link.
        let stale_link = self.main_key.is_empty() && !self.legacy_token.is_empty();
        if self.assistants.len() != before || stale_link {
            self.pair_again = true;
        }
    }
}

/// A workflow run the user dismissed from the Deployments tab.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DismissedRun {
    /// `owner/name`.
    pub repo: String,
    pub run_id: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub completed_timeout_minutes: u64,
    /// Folder whose subfolders are offered when starting a new session, e.g. `~/dev`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projects_dir: Option<String>,
    /// Post a system notification when a session starts waiting on the user.
    #[serde(default = "default_true")]
    pub notify_on_awaiting: bool,
    /// Post a notification when a session's turn finishes. Read by the
    /// phone; the desktop announces finished turns under `notify_on_awaiting`.
    #[serde(default = "default_true")]
    pub notify_on_completed: bool,
    /// Post a notification when a PR assigned to the user is approved or
    /// has changes requested.
    #[serde(default = "default_true")]
    pub notify_on_pr_review: bool,
    /// Speak "<name> needs a decision" / "<name> is finished" with the system
    /// voice instead of playing the notification sound.
    #[serde(default = "default_true")]
    pub speak_notifications: bool,
    /// The phone listens for its main's wake word while its app is on screen. The desktop ignores it.
    #[serde(default)]
    pub wake_word: bool,
    /// Show the Debug tab and Maya's own card. Off by default.
    #[serde(default)]
    pub debug_mode: bool,
    /// Make no sound at all: no spoken lines and silent banners. Banners,
    /// the badge and the Dock bounce still come.
    #[serde(default)]
    pub muted: bool,
    /// Which voice speaks: the built-in one or ElevenLabs. Only read to
    /// migrate old configs: `elevenlabs_on()` is the switch now.
    #[serde(default)]
    pub voice_provider: VoiceProvider,
    /// Whether ElevenLabs speaks, set by its own switch. None falls back to
    /// `voice_provider`, so a config from before the switch keeps its voice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevenlabs_enabled: Option<bool>,
    /// An OpenAI-compatible speech server that speaks Maya's lines.
    #[serde(default)]
    pub voice_server: VoiceServer,
    /// How loud Maya speaks, in percent; read through `voice_volume()`.
    #[serde(default = "default_voice_volume")]
    pub voice_volume: u8,
    /// The ElevenLabs voice to use; the key itself lives in the Keychain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevenlabs_voice_id: Option<String>,
    /// Where review clones and worktrees go: reviews' and new sessions'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clones_dir: Option<String>,
    /// Listen for the wake word while the app runs.
    #[serde(default)]
    pub listen: bool,
    /// The wake word the user typed; read through `listen_word()`, which
    /// gives "Maya" when it is blank. A phone follows its main's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_word: Option<String>,
    /// Microphone name for the listener; None picks the built-in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microphone: Option<String>,
    /// The agent that powers Maya: it interprets voice commands, picks
    /// folders for "Let Maya choose", and is the default for new, resumed
    /// and review sessions. None until the first-start modal or Settings
    /// sets it; `brain()` then reads Claude Code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Harness>,
    /// That agent's model id; "" means the agent's own default.
    #[serde(default)]
    pub agent_model: String,
    /// The agents this machine runs through a shell command of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_agents: Vec<CustomAgent>,
    /// The custom agent that powers Maya, when `agent` is its kind; None
    /// runs the built-in agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_custom: Option<String>,
    /// The prompt a review session starts with; "" means the built-in one
    /// (`reviews::DEFAULT_REVIEW_PROMPT`).
    #[serde(default)]
    pub review_prompt: String,
    /// The prompt My Work's Start gives an agent for an action item; ""
    /// means the built-in one (`DEFAULT_ACTION_PROMPT` in the page).
    #[serde(default)]
    pub action_prompt: String,
    /// The voice interpreter's model before 0.10, kept only to be read once
    /// by `migrate`; never written again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interpreter_model: Option<String>,
    /// System (Apple) or Built-in (whisper.cpp) recognition.
    #[serde(default)]
    pub recognizer: Recognizer,
    /// Whisper model id for the built-in recogniser.
    #[serde(default = "default_whisper_model")]
    pub whisper_model: String,
    /// GitHub and GitLab. None in a config from before 0.24 (and a fresh
    /// one): the first start fills it in after importing `gh`'s token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<Vec<GitConnection>>,
    /// The last version whose What's new this device showed (or, on a
    /// brand-new install, the version it started on); `whats_new` decides
    /// from it. The backend owns it: a page saving Settings keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_shown_version: Option<String>,
    /// The deployments the user took off the Deployments tab without
    /// approving or rejecting them. The backend owns it: a page saving
    /// Settings keeps it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dismissed_deployments: Vec<DismissedRun>,
    /// The session viewer's look; the phone keeps its own.
    #[serde(default)]
    pub viewer_theme: ViewerTheme,
    /// The colours of the desktop windows; the phone keeps its own look.
    #[serde(default)]
    pub color_theme: ColorTheme,
    /// How roomy the session cards and the Pull Requests and Deployments
    /// rows are on the desktop; the phone keeps its own padding. Written
    /// only once someone picks a size: until then the cards are the
    /// default, Compact.
    #[serde(default, rename = "cards", skip_serializing_if = "Option::is_none")]
    pub card_size: Option<CardSize>,
    /// The size 0.57.0 kept, which it wrote for everyone: as Spacious when
    /// nobody had picked one. `migrate` keeps it only as Compact or Roomy.
    #[serde(default, rename = "cardSize", skip_serializing)]
    pub legacy_card_size: Option<CardSize>,
    /// Show Maya's full-body picture beside the release notes on the
    /// desktop: in Settings → Release Notes and the What's new window.
    #[serde(default = "default_true")]
    pub release_notes_art: bool,
    /// Cover each finished reply of a Claude Code session in a live terminal
    /// with its rendered Markdown. Applies to the next terminal that opens.
    #[serde(default = "default_true")]
    pub format_terminal_replies: bool,
    /// Where new sessions open: a terminal app (Terminal or iTerm2 on macOS,
    /// the system's one elsewhere), or Native, a terminal Maya hosts herself
    /// on every platform.
    #[serde(default)]
    pub new_session_terminal: NewSessionTerminal,
    /// The Enter combinations that send a message and make a new line; None
    /// until Settings saves them, and the page then uses its defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<KeyBindings>,
    #[serde(default)]
    pub network: NetworkConfig,
    /// The Work Items tab: which issues to list and how to mark a started one.
    #[serde(default)]
    pub work_items: WorkItemsConfig,
}

/// The key combinations of each message-box action, as the page records
/// them ("Alt+Meta+Enter"); the page checks them when it reads them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct KeyBindings {
    #[serde(default)]
    pub send: Vec<String>,
    #[serde(default)]
    pub new_line: Vec<String>,
}

/// Which speech recogniser the listener uses.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Recognizer {
    #[default]
    System,
    Builtin,
}

pub const DEFAULT_CLONES_DIR: &str = "~/dev/reviews";

/// Which voice speaks Maya's lines: the built-in `say`, or ElevenLabs.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum VoiceProvider {
    #[default]
    Builtin,
    Elevenlabs,
}

/// An OpenAI-compatible speech server: its address, the voice it speaks
/// with and the model it asks for. Off until the user turns it on.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct VoiceServer {
    pub enabled: bool,
    /// The server's base address, such as `http://localhost:8004`.
    pub url: String,
    /// The voice the server speaks with; blank leaves the server's default.
    pub voice: String,
    /// The model the server runs; blank leaves the server's default.
    pub model: String,
}

/// How the session viewer draws a conversation: as chat, or like the agent's own terminal.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ViewerTheme {
    #[default]
    Chat,
    Terminal,
}

/// The colours of Maya's windows. Dark is the look Maya always had.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ColorTheme {
    #[default]
    Dark,
    Light,
}

/// How roomy the cards are. Compact is the default.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum CardSize {
    #[default]
    Compact,
    Roomy,
    Spacious,
}

/// Where new sessions open: on macOS the app that opens the windows of
/// sessions Maya starts (typing and focus find a session in either app,
/// whatever this says), or Native. On every platform, Native means Maya hosts
/// the session's terminal herself.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum NewSessionTerminal {
    #[default]
    Terminal,
    Iterm,
    Native,
}

/// A code host Maya reads pull requests from.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "lowercase")]
pub enum GitProvider {
    #[default]
    Github,
    Gitlab,
}

impl GitProvider {
    pub fn label(self) -> &'static str {
        match self {
            GitProvider::Github => "GitHub",
            GitProvider::Gitlab => "GitLab",
        }
    }

    /// The variable a new connection reads its token from.
    pub fn default_env(self) -> &'static str {
        match self {
            GitProvider::Github => "GH_TOKEN",
            GitProvider::Gitlab => "GITLAB_TOKEN",
        }
    }

    /// What goes between a repo and a number: `repo#12` on GitHub, `repo!12` on GitLab.
    pub fn sigil(self) -> char {
        match self {
            GitProvider::Github => '#',
            GitProvider::Gitlab => '!',
        }
    }
}

pub const GITHUB_URL: &str = "https://github.com";
pub const GITLAB_DEFAULT_URL: &str = "https://gitlab.com";

/// Where a connection's token comes from: the OS key store, or a variable
/// read from the login shell.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TokenSource {
    Stored,
    Env { name: String },
}

/// How a review clones a repo: over SSH or over HTTPS.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CloneProtocol {
    #[default]
    Ssh,
    Https,
}

/// GitHub or GitLab, switched on or off, with where its token comes from.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GitConnection {
    pub provider: GitProvider,
    pub enabled: bool,
    /// GitLab only; None is `GITLAB_DEFAULT_URL`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    pub token: TokenSource,
    /// How a review clones from this forge; SSH unless chosen otherwise.
    #[serde(default)]
    pub clone: CloneProtocol,
}

/// Whose issues a rule picks up.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Assignee {
    Me,
    Anyone,
    User { login: String },
}

/// One search over a service's issues: the assignee, the labels the issue
/// must carry, and the repositories it may be in.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ItemRule {
    pub assignee: Assignee,
    #[serde(default)]
    pub labels: Vec<String>,
    /// Empty is any repository.
    #[serde(default)]
    pub repos: Vec<String>,
    /// Coral status ids, for a Coral rule; empty is every open status.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub statuses: Vec<String>,
}

/// The work items of one service: switched on or off, the rules that pick
/// the issues, and the labels that stand for a status.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeItems {
    pub enabled: bool,
    pub rules: Vec<ItemRule>,
    #[serde(default)]
    pub status_labels: Vec<String>,
    /// The status label a started issue gets; one of `status_labels`.
    #[serde(default)]
    pub start_status: Option<String>,
    #[serde(default)]
    pub tracker_repos: Vec<String>,
}

impl Default for ForgeItems {
    fn default() -> Self {
        ForgeItems {
            enabled: true,
            rules: vec![ItemRule { assignee: Assignee::Me, labels: vec![], repos: vec![], statuses: vec![] }],
            status_labels: vec![],
            start_status: None,
            tracker_repos: vec![],
        }
    }
}

/// A user's own script that lists work items.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CustomTool {
    /// `custom-<n>`: the items' `source` and the first part of their key.
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub list_command: String,
    /// Blank: Start runs nothing.
    #[serde(default)]
    pub start_command: String,
    /// The user's name in this tool; blank asks no takeover question.
    #[serde(default)]
    pub me: String,
}

impl CustomTool {
    /// The name, or "Custom tool" when it is blank.
    pub fn label(&self) -> &str {
        if self.name.is_empty() { "Custom tool" } else { &self.name }
    }
}

/// Coral Boards as a source of work items. In a rule, `labels` are tag
/// names, `repos` are product codes and a user's `login` is an email.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CoralItems {
    pub enabled: bool,
    /// The Coral address, `https://…`, without a trailing slash.
    pub base_url: String,
    pub token: TokenSource,
    pub rules: Vec<ItemRule>,
    /// The Coral status id a started item moves to.
    #[serde(default)]
    pub start_status: Option<String>,
}

impl Default for CoralItems {
    fn default() -> Self {
        CoralItems {
            enabled: false,
            base_url: String::new(),
            token: TokenSource::Stored,
            rules: vec![ItemRule { assignee: Assignee::Me, labels: vec![], repos: vec![], statuses: vec![] }],
            start_status: None,
        }
    }
}

impl CoralItems {
    /// The variable to read, `CORAL_TOKEN` when blank; None for a stored token.
    pub fn env_name(&self) -> Option<String> {
        match &self.token {
            TokenSource::Stored => None,
            TokenSource::Env { name } => {
                let name = name.trim();
                Some(if name.is_empty() { "CORAL_TOKEN" } else { name }.to_string())
            }
        }
    }
}

/// The Work Items tab's settings.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkItemsConfig {
    pub github: ForgeItems,
    pub gitlab: ForgeItems,
    #[serde(default)]
    pub coral: CoralItems,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub custom: Vec<CustomTool>,
}

impl WorkItemsConfig {
    /// The custom tool with this id, if there is one.
    pub fn tool(&self, source: &str) -> Option<&CustomTool> {
        self.custom.iter().find(|t| t.id == source)
    }

    pub fn for_forge(&self, p: GitProvider) -> &ForgeItems {
        match p {
            GitProvider::Github => &self.github,
            GitProvider::Gitlab => &self.gitlab,
        }
    }
}

/// Why the work items settings cannot be saved, if they cannot.
pub fn validate_work_items(w: &WorkItemsConfig) -> Result<(), String> {
    for f in [&w.github, &w.gitlab] {
        for r in &f.rules {
            match &r.assignee {
                Assignee::Anyone if r.repos.iter().all(|x| clean_repo(x).is_empty()) => {
                    return Err("A rule for anyone's issues must name its repositories.".into());
                }
                Assignee::User { login } if login.trim().is_empty() => {
                    return Err("A rule for someone else's issues needs their login.".into());
                }
                // GitHub's `assignee:<login>` would turn the rest into free text.
                Assignee::User { login } if login.trim().contains(char::is_whitespace) => {
                    return Err("A login cannot contain spaces.".into());
                }
                _ => {}
            }
        }
    }
    if w.coral.enabled {
        let url = w.coral.base_url.trim();
        // `http://localhost:1@other.example` is other.example: no user part.
        let authority = url.split_once("://").map_or("", |(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""));
        if authority.contains('@') {
            return Err("The Coral address cannot contain @ before its path.".into());
        }
        let local = ["http://localhost", "http://127.0.0.1"].iter().any(|h| url.strip_prefix(h).is_some_and(|r| r.is_empty() || r.starts_with(':') || r.starts_with('/')));
        if !(url.strip_prefix("https://").is_some_and(|r| !r.is_empty()) || local) {
            return Err("The Coral address must start with https://.".into());
        }
        // Only the origin is kept, so a host-less one would leave nothing to ask.
        if authority.is_empty() || authority.starts_with(':') || !valid_port(authority) {
            return Err("The Coral address needs a host, like https://coral.example.com.".into());
        }
    }
    if let TokenSource::Env { name } = &w.coral.token {
        let n = name.trim();
        if !n.is_empty() && !valid_env_name(n) {
            return Err("The Coral token variable must be a name like CORAL_TOKEN.".into());
        }
    }
    for r in &w.coral.rules {
        match &r.assignee {
            Assignee::Anyone if r.repos.iter().all(|x| x.trim().is_empty()) => {
                return Err("A Coral rule for anyone's work items must name its products.".into());
            }
            Assignee::User { login } if login.trim().is_empty() => {
                return Err("A rule for someone else's issues needs their login.".into());
            }
            _ => {}
        }
    }
    Ok(())
}

/// Gives each custom tool a unique `custom-<n>` id: a valid id is kept (its
/// first holder only), and every other tool gets a new one numbered from
/// the clock, never below a kept one, so a new tool never takes the id of a
/// removed tool whose started items are still on file.
fn assign_tool_ids(tools: &mut [CustomTool], now_ms: u64) {
    assign_ids(tools.iter_mut().map(|t| &mut t.id).collect(), "custom-", now_ms);
}

/// `assign_tool_ids`' numbering for any list of ids with a prefix.
fn assign_ids(mut ids: Vec<&mut String>, prefix: &str, now_ms: u64) {
    let valid = |id: &str| id.strip_prefix(prefix).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let mut used: Vec<String> = Vec::new();
    for id in ids.iter_mut() {
        if valid(id) && !used.contains(id) {
            used.push(id.to_string());
        } else {
            id.clear();
        }
    }
    let kept = used.iter().filter_map(|id| id[prefix.len()..].parse::<u64>().ok()).max().unwrap_or(0);
    let mut n = kept.max(now_ms.saturating_sub(1));
    for id in ids.iter_mut().filter(|id| id.is_empty()) {
        n += 1;
        **id = format!("{prefix}{n}");
    }
}

/// A repository as typed: trimmed, without a pasted `https://<host>/` or a
/// trailing `.git`.
fn clean_repo(r: &str) -> String {
    let r = r.trim();
    let r = r.strip_prefix("https://").or_else(|| r.strip_prefix("http://")).map_or(r, |rest| rest.split_once('/').map_or("", |(_, path)| path));
    r.trim_end_matches('/').trim_end_matches(".git").to_string()
}

fn clean_all(list: &mut Vec<String>, f: impl Fn(&str) -> String) {
    *list = list.iter().map(|s| f(s)).filter(|s| !s.is_empty()).collect();
}

impl GitConnection {
    /// GitHub on, GitLab off, each reading its default variable.
    pub fn default_for(provider: GitProvider) -> Self {
        GitConnection { provider, enabled: provider == GitProvider::Github, base_url: None, token: TokenSource::Env { name: provider.default_env().into() }, clone: CloneProtocol::Ssh }
    }

    /// The web address repos live under, without a trailing slash.
    pub fn web_base(&self) -> String {
        match self.provider {
            GitProvider::Github => GITHUB_URL.into(),
            GitProvider::Gitlab => self.base_url.as_deref().map(str::trim).filter(|u| !u.is_empty()).unwrap_or(GITLAB_DEFAULT_URL).trim_end_matches('/').to_string(),
        }
    }

    /// The variable to read, the provider's default when blank; None for a stored token.
    pub fn env_name(&self) -> Option<String> {
        match &self.token {
            TokenSource::Stored => None,
            TokenSource::Env { name } => {
                let name = name.trim();
                Some(if name.is_empty() { self.provider.default_env() } else { name }.to_string())
            }
        }
    }
}

/// True for a shell variable name: letters, digits and `_`, not starting
/// with a digit. Only such a name goes into the login-shell probe.
pub fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// True when the authority `host[:port]` has no port, or a numeric one.
/// A `:` inside `[...]` (an IPv6 address) is not a port separator; outside
/// it, only one `:` is allowed.
fn valid_port(authority: &str) -> bool {
    let after_host = match authority.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((_, tail)) => tail,
            None => return false,
        },
        None if authority.matches(':').count() > 1 => return false,
        None => match authority.rfind(':') {
            Some(i) => &authority[i..],
            None => return true,
        },
    };
    match after_host.strip_prefix(':') {
        Some(port) => !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()),
        None => after_host.is_empty(),
    }
}

/// Why the Git settings cannot be saved, if they cannot. A URL carrying
/// credentials (`user:token@host`) is refused: the token has its own field.
pub fn validate_git(conns: &[GitConnection]) -> Result<(), String> {
    for c in conns {
        if let Some(url) = c.base_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            let host = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .filter(|_| !url.contains(|ch: char| ch.is_whitespace() || ch == '?' || ch == '#'))
                .and_then(|r| r.split('/').next())
                .filter(|h| !h.is_empty() && !h.contains('@') && valid_port(h));
            if host.is_none() {
                return Err(format!("{} URL must be an http(s) address.", c.provider.label()));
            }
        }
        if let TokenSource::Env { name } = &c.token {
            let n = name.trim();
            if !n.is_empty() && !valid_env_name(n) {
                return Err(format!("The {} token variable must be a name like {}.", c.provider.label(), c.provider.default_env()));
            }
        }
    }
    Ok(())
}

/// The connections the first start saves: GitHub on with `gh`'s token when
/// it could be stored, else reading `GH_TOKEN`; GitLab off.
pub fn git_after_import(stored: bool) -> Vec<GitConnection> {
    let mut github = GitConnection::default_for(GitProvider::Github);
    if stored {
        github.token = TokenSource::Stored;
    }
    vec![github, GitConnection::default_for(GitProvider::Gitlab)]
}

/// The whisper model used until the user picks another.
pub const DEFAULT_MODEL: &str = "base.en-q5_1";

fn default_true() -> bool {
    true
}

/// The quietest the voice goes: at 0 a line would still play, in silence.
pub const MIN_VOICE_VOLUME: u8 = 10;
/// The engines' own volume, in percent, that the slider's 100% plays at:
/// their full volume was too loud.
pub const FULL_VOICE_LOUDNESS: u8 = 60;

fn default_voice_volume() -> u8 {
    100
}

fn default_whisper_model() -> String {
    DEFAULT_MODEL.into()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            completed_timeout_minutes: 30,
            projects_dir: None,
            notify_on_awaiting: true,
            notify_on_completed: true,
            notify_on_pr_review: true,
            speak_notifications: true,
            wake_word: false,
            debug_mode: false,
            muted: false,
            voice_provider: Default::default(),
            elevenlabs_enabled: None,
            voice_server: VoiceServer::default(),
            voice_volume: default_voice_volume(),
            elevenlabs_voice_id: None,
            clones_dir: None,
            listen: false,
            listen_word: None,
            microphone: None,
            agent: None,
            agent_model: String::new(),
            custom_agents: Vec::new(),
            agent_custom: None,
            review_prompt: String::new(),
            action_prompt: String::new(),
            interpreter_model: None,
            recognizer: if cfg!(any(windows, target_os = "linux")) { Recognizer::Builtin } else { Recognizer::System },
            whisper_model: DEFAULT_MODEL.into(),
            git: None,
            last_shown_version: None,
            dismissed_deployments: Vec::new(),
            viewer_theme: ViewerTheme::Chat,
            color_theme: ColorTheme::Dark,
            card_size: None,
            legacy_card_size: None,
            release_notes_art: true,
            format_terminal_replies: true,
            new_session_terminal: NewSessionTerminal::Terminal,
            keys: None,
            network: NetworkConfig::default(),
            work_items: WorkItemsConfig::default(),
        }
    }
}

/// The brain's agent and the custom agent it runs through, if any: what
/// `Config::brain_pick` takes from the config.
#[derive(Clone, Debug, PartialEq)]
pub struct BrainPick {
    pub agent: Harness,
    pub custom: Option<CustomAgent>,
}

impl BrainPick {
    /// How Maya's own one-off runs start the brain: its custom agent's
    /// command, else the brain's binary, which may ask the login shell.
    /// Never call it under the store lock.
    pub fn program(&self) -> Result<crate::program::Program, String> {
        crate::program::program_for(self.agent, self.custom.as_ref())
    }
}

impl Config {
    /// The word Maya answers to: the typed one, or "Maya" when it is blank.
    pub fn listen_word(&self) -> String {
        crate::wake::wake_word(self.listen_word.as_deref())
    }

    /// Whether ElevenLabs speaks: its own switch when it is set, otherwise
    /// only where it was the chosen voice before the switch existed.
    pub fn elevenlabs_on(&self) -> bool {
        self.elevenlabs_enabled.unwrap_or(self.voice_provider == VoiceProvider::Elevenlabs)
    }

    /// The voice volume in percent, kept within `MIN_VOICE_VOLUME`..=100.
    pub fn voice_volume(&self) -> u8 {
        self.voice_volume.clamp(MIN_VOICE_VOLUME, 100)
    }

    /// What the voice engines are told, in percent of their own full
    /// volume: the slider's value scaled so that 100% is `FULL_VOICE_LOUDNESS`.
    pub fn voice_loudness(&self) -> u8 {
        (u16::from(self.voice_volume()) * u16::from(FULL_VOICE_LOUDNESS) / 100) as u8
    }

    pub fn completed_timeout_ms(&self) -> u64 {
        self.completed_timeout_minutes * 60_000
    }

    /// The agent that powers Maya; Claude Code until one is chosen.
    pub fn brain(&self) -> Harness {
        self.agent.unwrap_or(Harness::ClaudeCode)
    }

    /// The custom agent that powers Maya: the one `agent_custom` names, only
    /// while it is of the brain's kind.
    pub fn brain_custom(&self) -> Option<&CustomAgent> {
        self.agent_custom.as_deref().and_then(|id| self.custom_agent(id)).filter(|a| a.kind == self.brain())
    }

    /// What starts the brain, cheap to take under the store lock; its
    /// `program` may ask the login shell, so it is looked up after the lock.
    pub fn brain_pick(&self) -> BrainPick {
        BrainPick { agent: self.brain(), custom: self.brain_custom().cloned() }
    }

    pub fn custom_agent(&self, id: &str) -> Option<&CustomAgent> {
        self.custom_agents.iter().find(|a| a.id == id)
    }

    /// Trims the custom agents as typed: drops a blank command or a kind a
    /// custom agent cannot be, numbers the rest like `assign_tool_ids` with
    /// the `agent-` prefix, and clears `agent_custom` when its agent is gone
    /// or is not of the brain's kind (as Settings shows it).
    pub fn normalize_custom_agents(&mut self, now_ms: u64) {
        for a in &mut self.custom_agents {
            a.command = a.command.trim().to_string();
            a.config_dir = a.config_dir.take().map(|d| d.trim().to_string()).filter(|d| !d.is_empty());
        }
        self.custom_agents.retain(|a| !a.command.is_empty() && KINDS.contains(&a.kind));
        assign_ids(self.custom_agents.iter_mut().map(|a| &mut a.id).collect(), "agent-", now_ms);
        if self.agent_custom.is_some() && self.brain_custom().is_none() {
            self.agent_custom = None;
        }
    }

    /// Maya's agent's model, or None for the agent's own default.
    pub fn brain_model(&self) -> Option<&str> {
        Some(self.agent_model.trim()).filter(|m| !m.is_empty())
    }

    /// Carries a pre-0.10 `interpreterModel` into `agentModel`, only when
    /// Maya's agent is (still) Claude Code, whose aliases it named.
    pub fn migrate(mut self) -> Config {
        if let Some(m) = self.interpreter_model.take() {
            if self.agent_model.trim().is_empty() && self.brain() == Harness::ClaudeCode {
                self.agent_model = m;
            }
        }
        if let Some(old) = self.legacy_card_size.take() {
            // 0.57.0 saved Spacious, its default, for everyone who had not picked a size.
            if self.card_size.is_none() && old != CardSize::Spacious {
                self.card_size = Some(old);
            }
        }
        self.network.drop_insecure_pairings();
        self.network.list_main();
        self
    }

    /// The projects directory with `~` expanded, if configured.
    pub fn projects_dir_path(&self) -> Option<PathBuf> {
        self.projects_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(expand_home)
    }

    /// The clones directory with `~` expanded; `DEFAULT_CLONES_DIR` when unset or blank.
    pub fn clones_dir_path(&self) -> PathBuf {
        expand_home(self.clones_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_CLONES_DIR))
    }

    pub fn listen_port(&self) -> u16 {
        if self.network.port == 0 {
            crate::net::protocol::DEFAULT_PORT
        } else {
            self.network.port
        }
    }

    pub fn main_port(&self) -> u16 {
        if self.network.main_port == 0 {
            crate::net::protocol::DEFAULT_PORT
        } else {
            self.network.main_port
        }
    }

    /// One GitHub and one GitLab connection, in that order: the saved ones,
    /// with defaults for any missing.
    pub fn git_connections(&self) -> Vec<GitConnection> {
        [GitProvider::Github, GitProvider::Gitlab]
            .into_iter()
            .map(|p| self.git.as_ref().and_then(|g| g.iter().find(|c| c.provider == p)).cloned().unwrap_or_else(|| GitConnection::default_for(p)))
            .collect()
    }

    /// Trims the Git settings as typed: the URL's spaces, trailing slashes
    /// and a pasted `/api/v4` (blank becomes None), and the variable name.
    pub fn normalize_git(&mut self) {
        for c in self.git.iter_mut().flatten() {
            c.base_url = c.base_url.as_deref().map(|u| {
                let u = u.trim().trim_end_matches('/');
                u.strip_suffix("/api/v4").unwrap_or(u).trim_end_matches('/').to_string()
            }).filter(|u| !u.is_empty());
            if let TokenSource::Env { name } = &mut c.token {
                *name = name.trim().to_string();
            }
        }
    }

    /// Trims the work items settings as typed: every string, dropping the
    /// blank labels and repositories, and a repository pasted as a URL.
    /// A start status that is not a status label is cleared.
    pub fn normalize_work_items(&mut self) {
        let w = &mut self.work_items;
        w.prompt = w.prompt.trim().to_string();
        for f in [&mut w.github, &mut w.gitlab] {
            for r in &mut f.rules {
                if let Assignee::User { login } = &mut r.assignee {
                    *login = login.trim().to_string();
                }
                clean_all(&mut r.labels, |s| s.trim().to_string());
                clean_all(&mut r.repos, clean_repo);
            }
            clean_all(&mut f.status_labels, |s| s.trim().to_string());
            clean_all(&mut f.tracker_repos, clean_repo);
            f.start_status = f.start_status.as_deref().map(str::trim).filter(|s| f.status_labels.iter().any(|l| l == s)).map(String::from);
        }
        w.coral.base_url = crate::work_items::coral::origin(&w.coral.base_url);
        if let TokenSource::Env { name } = &mut w.coral.token {
            *name = name.trim().to_string();
        }
        for r in &mut w.coral.rules {
            if let Assignee::User { login } = &mut r.assignee {
                *login = login.trim().to_string();
            }
            clean_all(&mut r.labels, |s| s.trim().to_string());
            clean_all(&mut r.repos, |s| s.trim().to_string());
            clean_all(&mut r.statuses, |s| s.trim().to_string());
            let mut seen = std::collections::HashSet::new();
            r.statuses.retain(|s| seen.insert(s.clone()));
        }
        w.coral.start_status = w.coral.start_status.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        assign_tool_ids(&mut w.custom, crate::now_ms());
        for t in &mut w.custom {
            for f in [&mut t.name, &mut t.list_command, &mut t.start_command, &mut t.me] {
                *f = f.trim().to_string();
            }
        }
    }
}

/// Expands a leading `~` or `~/` to the home directory.
pub fn expand_home(s: &str) -> PathBuf {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    if s == "~" {
        home
    } else if let Some(rest) = s.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(s)
    }
}

/// Missing or unreadable file gives `Config::default()`.
pub fn load(path: &Path) -> Config {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Config>(&t).ok()).unwrap_or_default().migrate().for_this_platform()
}

impl Config {
    /// This config as this platform can run it: Windows and Linux have no
    /// system recogniser Maya drives, so the listener there always runs the
    /// built-in one.
    pub fn for_this_platform(mut self) -> Config {
        if cfg!(any(windows, target_os = "linux")) {
            self.recognizer = Recognizer::Builtin;
        }
        self
    }
}

/// Whether the first-start Git import may save the config: only when the
/// file is missing or parses, so a file `load` could not read is never
/// replaced by the defaults it fell back to.
pub fn import_allowed(path: &Path) -> bool {
    match std::fs::read_to_string(path) {
        Ok(t) => serde_json::from_str::<Config>(&t).is_ok(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Writes the config readable by its owner only.
pub fn save(path: &Path, config: &Config) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    write_private(path, text.as_bytes()).map_err(|e| e.to_string())
}

/// Writes `bytes` to `path` with mode 0600: created that way, and an
/// existing file's mode is tightened before it is written.
#[cfg(unix)]
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(bytes)
}

/// Writes `bytes` to `path`. On Windows the file inherits the ACL of its
/// folder under the user's profile, which only the user (and SYSTEM and
/// administrators) can read.
#[cfg(windows)]
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

/// Writes `bytes` to a sibling temp file with the same private permissions as
/// `write_private`, then renames it over `path`, so a crash mid-write leaves
/// the old file whole. `std::fs::rename` replaces an existing file on Windows
/// too (it uses MoveFileEx with replace).
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut name = path.file_name().ok_or("no file name")?.to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    write_private(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_items_default_to_my_issues_anywhere_on_both_services() {
        let w = Config::default().work_items;
        for f in [&w.github, &w.gitlab] {
            assert!(f.enabled);
            assert_eq!(f.rules, vec![ItemRule { assignee: Assignee::Me, labels: vec![], repos: vec![], statuses: vec![] }]);
            assert!(f.status_labels.is_empty() && f.start_status.is_none() && f.tracker_repos.is_empty());
        }
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":5}"#).unwrap();
        assert_eq!(older.work_items, WorkItemsConfig::default(), "a file from before 0.51 reads as the defaults");
    }

    #[test]
    fn custom_tools_default_to_none_and_round_trip_in_camel_case() {
        assert!(Config::default().work_items.custom.is_empty());
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":5,"workItems":{"github":{"enabled":true,"rules":[]},"gitlab":{"enabled":true,"rules":[]}}}"#).unwrap();
        assert!(older.work_items.custom.is_empty(), "a file from before 0.53 has no custom tools");
        let t = CustomTool { id: "custom-1".into(), name: "Jira".into(), enabled: true, list_command: "jira-list".into(), start_command: "jira-start".into(), me: "maria".into() };
        let text = serde_json::to_string(&t).unwrap();
        assert!(text.contains(r#""listCommand":"jira-list""#) && text.contains(r#""startCommand":"jira-start""#) && text.contains(r#""me":"maria""#), "{text}");
        assert_eq!(serde_json::from_str::<CustomTool>(&text).unwrap(), t);
    }

    #[test]
    fn normalize_gives_each_tool_a_unique_id_and_trims() {
        let mut c = Config::default();
        c.work_items.custom = ["", "custom-2", "custom-2", "Bad Id!"].iter().map(|id| CustomTool { id: id.to_string(), name: " N ".into(), list_command: " ls ".into(), start_command: " go ".into(), me: " me ".into(), ..Default::default() }).collect();
        c.normalize_work_items();
        let ids: Vec<&str> = c.work_items.custom.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids[1], "custom-2", "a valid id is kept");
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 4, "{ids:?}");
        assert!(ids.iter().all(|id| id.strip_prefix("custom-").is_some_and(|n| n.parse::<u64>().is_ok())), "{ids:?}");
        let t = &c.work_items.custom[0];
        assert_eq!((t.name.as_str(), t.list_command.as_str(), t.start_command.as_str(), t.me.as_str()), ("N", "ls", "go", "me"));
    }

    #[test]
    fn a_new_tool_never_takes_an_id_used_before() {
        let ids = |given: &[&str], now: u64| {
            let mut tools: Vec<CustomTool> = given.iter().map(|id| CustomTool { id: id.to_string(), ..Default::default() }).collect();
            assign_tool_ids(&mut tools, now);
            tools.into_iter().map(|t| t.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(&["", "custom-2", "custom-2", "Bad Id!"], 1000), ["custom-1000", "custom-2", "custom-1001", "custom-1002"]);
        // custom-2 was removed and custom-1 kept: the new tool is numbered by the clock, not custom-2.
        assert_eq!(ids(&["custom-1", ""], 1000), ["custom-1", "custom-1000"]);
        assert_eq!(ids(&["", "custom-7"], 5), ["custom-8", "custom-7"], "never below a kept id");
        assert_eq!(ids(&["custom-", "custom-x"], 1000), ["custom-1000", "custom-1001"]);
    }

    fn agent(id: &str, command: &str, kind: Harness) -> CustomAgent {
        CustomAgent { id: id.into(), command: command.into(), kind, config_dir: None }
    }

    #[test]
    fn custom_agents_default_to_none_and_round_trip_in_camel_case() {
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":5}"#).unwrap();
        assert!(older.custom_agents.is_empty() && older.agent_custom.is_none());
        let text = r#"{"customAgents":[{"id":"agent-1","command":"claude-max","kind":"claude-code","configDir":"/h/.claude-max"}],"agentCustom":"agent-1"}"#;
        let c: Config = serde_json::from_str(&format!(r#"{{"completedTimeoutMinutes":5,{}"#, &text[1..])).unwrap();
        assert_eq!(c.custom_agents, vec![CustomAgent { id: "agent-1".into(), command: "claude-max".into(), kind: Harness::ClaudeCode, config_dir: Some("/h/.claude-max".into()) }]);
        assert_eq!(c.agent_custom.as_deref(), Some("agent-1"));
        let out = serde_json::to_string(&c).unwrap();
        assert!(out.contains(r#""customAgents":[{"id":"agent-1","command":"claude-max","kind":"claude-code","configDir":"/h/.claude-max"}]"#) && out.contains(r#""agentCustom":"agent-1""#), "{out}");
        let none = serde_json::to_string(&Config::default()).unwrap();
        assert!(!none.contains("customAgents") && !none.contains("agentCustom"), "{none}");
    }

    #[test]
    fn normalize_custom_agents_trims_drops_and_numbers() {
        let mut c = Config::default();
        c.custom_agents = vec![
            agent("", " claude-max ", Harness::ClaudeCode),
            agent("", "", Harness::Codex),
            agent("", "oc", Harness::OpenCode),
            agent("agent-7", "grok-w", Harness::Grok),
            agent("agent-7", "x", Harness::Kiro),
        ];
        c.normalize_custom_agents(100);
        let got: Vec<(&str, &str)> = c.custom_agents.iter().map(|a| (a.id.as_str(), a.command.as_str())).collect();
        assert_eq!(got, [("agent-100", "claude-max"), ("agent-7", "grok-w"), ("agent-101", "x")]);
    }

    #[test]
    fn a_new_custom_agent_never_takes_an_id_used_before() {
        let ids = |given: &[&str], now: u64| {
            let mut c = Config::default();
            c.custom_agents = given.iter().map(|id| agent(id, "a", Harness::Codex)).collect();
            c.normalize_custom_agents(now);
            c.custom_agents.into_iter().map(|a| a.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(&["", "agent-2", "agent-2", "Bad Id!"], 1000), ["agent-1000", "agent-2", "agent-1001", "agent-1002"]);
        assert_eq!(ids(&["agent-1", ""], 1000), ["agent-1", "agent-1000"]);
        assert_eq!(ids(&["", "agent-7"], 5), ["agent-8", "agent-7"], "never below a kept id");
        assert_eq!(ids(&["custom-3", ""], 1000), ["agent-1000", "agent-1001"], "a tool's prefix is not an agent's");
    }

    #[test]
    fn agent_custom_is_cleared_when_its_agent_is_gone() {
        let mut c = Config::default();
        c.custom_agents = vec![agent("agent-1", "claude-max", Harness::ClaudeCode)];
        c.agent_custom = Some("agent-1".into());
        c.normalize_custom_agents(100);
        assert_eq!(c.agent_custom.as_deref(), Some("agent-1"));
        c.custom_agents.clear();
        c.normalize_custom_agents(100);
        assert_eq!(c.agent_custom, None);
    }

    #[test]
    fn agent_custom_is_cleared_when_its_kind_is_not_the_brains() {
        let mut c = Config { custom_agents: vec![agent("agent-1", "cx", Harness::Codex)], agent_custom: Some("agent-1".into()), agent: Some(Harness::Codex), ..Default::default() };
        c.normalize_custom_agents(100);
        assert_eq!(c.agent_custom.as_deref(), Some("agent-1"));
        c.agent = Some(Harness::ClaudeCode);
        c.normalize_custom_agents(100);
        assert_eq!(c.agent_custom, None);
    }

    #[test]
    fn brain_pick_takes_the_brain_and_its_custom_agent_without_a_lookup() {
        let mut c = Config { custom_agents: vec![agent("agent-1", "claude-max", Harness::ClaudeCode)], agent_custom: Some("agent-1".into()), ..Default::default() };
        let pick = c.brain_pick();
        assert_eq!((pick.agent, pick.custom.as_ref().map(|a| a.command.as_str())), (Harness::ClaudeCode, Some("claude-max")));
        #[cfg(unix)]
        assert!(matches!(pick.program(), Ok(crate::program::Program::Shell { command, .. }) if command == "claude-max"));
        c.agent_custom = None;
        assert_eq!(c.brain_pick().custom, None);
    }

    #[test]
    fn brain_custom_needs_the_same_kind() {
        let mut c = Config::default();
        c.custom_agents = vec![agent("agent-1", "cx", Harness::Codex)];
        c.agent_custom = Some("agent-1".into());
        c.agent = Some(Harness::ClaudeCode);
        assert!(c.brain_custom().is_none());
        c.agent = Some(Harness::Codex);
        assert_eq!(c.brain_custom().map(|a| a.id.as_str()), Some("agent-1"));
        assert_eq!(c.custom_agent("agent-1").map(|a| a.command.as_str()), Some("cx"));
        assert!(c.custom_agent("agent-2").is_none());
    }

    #[test]
    fn label_names_command_and_kind() {
        assert_eq!(agent("agent-1", "claude-max", Harness::ClaudeCode).label(), "claude-max · Claude Code");
    }

    #[test]
    fn a_tool_is_found_by_its_id_and_labelled_by_its_name() {
        let mut w = WorkItemsConfig::default();
        w.custom.push(CustomTool { id: "custom-1".into(), ..Default::default() });
        assert_eq!(w.tool("custom-1").map(|t| t.id.as_str()), Some("custom-1"));
        assert!(w.tool("github").is_none());
        assert_eq!(w.custom[0].label(), "Custom tool");
        w.custom[0].name = "Jira".into();
        assert_eq!(w.custom[0].label(), "Jira");
    }

    #[test]
    fn work_items_round_trip_in_camel_case() {
        let mut c = Config::default();
        c.work_items.github.rules.push(ItemRule { assignee: Assignee::User { login: "maria".into() }, labels: vec!["in progress".into()], repos: vec!["acme/api".into()], statuses: vec![] });
        c.work_items.github.status_labels = vec!["todo".into(), "in progress".into()];
        c.work_items.github.start_status = Some("in progress".into());
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains(r#""workItems":{"github":{"enabled":true,"rules":[{"assignee":{"kind":"me"},"#), "{text}");
        assert!(text.contains(r#"{"assignee":{"kind":"user","login":"maria"},"labels":["in progress"],"repos":["acme/api"]}"#), "{text}");
        assert!(text.contains(r#""statusLabels":["todo","in progress"],"startStatus":"in progress""#), "{text}");
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), c);
    }

    #[test]
    fn a_rule_for_anyone_must_name_its_repositories() {
        let mut w = WorkItemsConfig::default();
        w.gitlab.rules.push(ItemRule { assignee: Assignee::Anyone, labels: vec!["urgent".into()], repos: vec![], statuses: vec![] });
        assert_eq!(validate_work_items(&w).unwrap_err(), "A rule for anyone's issues must name its repositories.");
        w.gitlab.rules[1].repos = vec!["grp/r".into()];
        assert!(validate_work_items(&w).is_ok());
        w.github.rules.push(ItemRule { assignee: Assignee::User { login: " ".into() }, labels: vec![], repos: vec![], statuses: vec![] });
        assert_eq!(validate_work_items(&w).unwrap_err(), "A rule for someone else's issues needs their login.");
    }

    #[test]
    fn coral_is_off_by_default_and_an_old_file_reads() {
        let w: WorkItemsConfig = serde_json::from_str(r#"{"github":{"enabled":true,"rules":[]},"gitlab":{"enabled":true,"rules":[]}}"#).unwrap();
        assert!(!w.coral.enabled);
        assert_eq!(w.coral.rules, vec![ItemRule { assignee: Assignee::Me, labels: vec![], repos: vec![], statuses: vec![] }]);
        assert_eq!(w.coral, CoralItems::default());
    }

    #[test]
    fn validate_refuses_a_coral_rule_for_anyone_without_products() {
        let mut w = WorkItemsConfig::default();
        w.coral.rules.push(ItemRule { assignee: Assignee::Anyone, labels: vec![], repos: vec![" ".into()], statuses: vec![] });
        assert_eq!(validate_work_items(&w).unwrap_err(), "A Coral rule for anyone's work items must name its products.");
        w.coral.rules[1].repos = vec!["PAY".into()];
        assert!(validate_work_items(&w).is_ok());
    }

    #[test]
    fn validate_refuses_a_bad_coral_address() {
        let mut w = WorkItemsConfig::default();
        w.coral.base_url = "ftp://x".into();
        assert!(validate_work_items(&w).is_ok(), "only when enabled");
        w.coral.enabled = true;
        for bad in ["ftp://x", "", "https://", "http://localhost.evil.com", "http://example.com"] {
            w.coral.base_url = bad.into();
            assert_eq!(validate_work_items(&w).unwrap_err(), "The Coral address must start with https://.", "{bad}");
        }
        for ok in ["https://coral.test", "http://localhost:3000", "http://127.0.0.1:3000", "https://coral.test/items/a@b"] {
            w.coral.base_url = ok.into();
            assert!(validate_work_items(&w).is_ok(), "{ok}");
        }
        // A user part would send the token to the host after the `@`.
        for bad in ["http://localhost:1@other.example", "http://localhost@other.example/", "https://user@coral.test"] {
            w.coral.base_url = bad.into();
            assert_eq!(validate_work_items(&w).unwrap_err(), "The Coral address cannot contain @ before its path.", "{bad}");
        }
        for bad in ["https:///", "https://?x", "https://#x", "https://:443", "https://coral.test:abc", "https://coral.test:1:2", "http://localhost:abc"] {
            w.coral.base_url = bad.into();
            assert_eq!(validate_work_items(&w).unwrap_err(), "The Coral address needs a host, like https://coral.example.com.", "{bad}");
        }
        w.coral.base_url = "https://[::1]:8443".into();
        assert!(validate_work_items(&w).is_ok(), "an IPv6 host with a port");
    }

    #[test]
    fn validate_refuses_a_bad_coral_token_variable() {
        let mut w = WorkItemsConfig::default();
        w.coral.token = TokenSource::Env { name: "CORAL_TOKEN;x".into() };
        assert_eq!(validate_work_items(&w).unwrap_err(), "The Coral token variable must be a name like CORAL_TOKEN.");
        for ok in ["", "  ", " MY_CORAL ", "_X1"] {
            w.coral.token = TokenSource::Env { name: ok.into() };
            assert!(validate_work_items(&w).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn coral_env_name_defaults_to_coral_token() {
        let mut c = CoralItems::default();
        assert_eq!(c.env_name(), None);
        c.token = TokenSource::Env { name: " ".into() };
        assert_eq!(c.env_name().as_deref(), Some("CORAL_TOKEN"));
        c.token = TokenSource::Env { name: " MY_CORAL ".into() };
        assert_eq!(c.env_name().as_deref(), Some("MY_CORAL"));
    }

    #[test]
    fn item_rule_statuses_default_to_empty_and_stay_out_of_the_json() {
        let r: ItemRule = serde_json::from_str(r#"{"assignee":{"kind":"me"},"labels":[],"repos":[]}"#).unwrap();
        assert!(r.statuses.is_empty());
        assert!(!serde_json::to_string(&r).unwrap().contains("statuses"));
        let r = ItemRule { statuses: vec!["s-1".into()], ..r };
        assert!(serde_json::to_string(&r).unwrap().contains(r#""statuses":["s-1"]"#));
    }

    #[test]
    fn normalize_trims_a_coral_rules_statuses() {
        let mut c = Config::default();
        c.work_items.coral.rules.push(ItemRule { assignee: Assignee::Me, labels: vec![], repos: vec![], statuses: vec![" s-1 ".into(), " ".into(), "s-1".into()] });
        c.normalize_work_items();
        assert_eq!(c.work_items.coral.rules.last().unwrap().statuses, vec!["s-1".to_string()]);
    }

    #[test]
    fn normalize_trims_the_coral_address() {
        let mut c = Config::default();
        c.work_items.coral.base_url = " https://coral.test/ ".into();
        c.normalize_work_items();
        assert_eq!(c.work_items.coral.base_url, "https://coral.test");
        c.work_items.coral.base_url = "https://coral.test/items/AB-1".into();
        c.normalize_work_items();
        assert_eq!(c.work_items.coral.base_url, "https://coral.test");
    }

    #[test]
    fn a_login_with_a_space_is_refused() {
        let mut w = WorkItemsConfig::default();
        w.github.rules.push(ItemRule { assignee: Assignee::User { login: "maria silva".into() }, labels: vec![], repos: vec![], statuses: vec![] });
        assert_eq!(validate_work_items(&w).unwrap_err(), "A login cannot contain spaces.");
        w.github.rules[1].assignee = Assignee::User { login: " maria\t".into() };
        assert!(validate_work_items(&w).is_ok(), "the spaces around it are trimmed when saved");
    }

    #[test]
    fn a_rule_for_anyone_whose_repositories_clean_to_nothing_is_refused() {
        for blank in ["https://github.com/", ".git", "/", " "] {
            let mut w = WorkItemsConfig::default();
            w.github.rules.push(ItemRule { assignee: Assignee::Anyone, labels: vec![], repos: vec![blank.into()], statuses: vec![] });
            assert!(validate_work_items(&w).is_err(), "{blank}");
        }
    }

    #[test]
    fn normalize_trims_and_drops_what_is_not_a_status() {
        let mut c = Config::default();
        c.work_items.github.rules[0].labels = vec![" bug ".into(), "".into()];
        c.work_items.github.rules[0].repos = vec!["https://github.com/acme/api.git".into(), " acme/web ".into()];
        c.work_items.github.status_labels = vec![" todo ".into(), "".into()];
        c.work_items.github.start_status = Some("doing".into());
        c.normalize_work_items();
        let g = &c.work_items.github;
        assert_eq!(g.rules[0].labels, vec!["bug"]);
        assert_eq!(g.rules[0].repos, vec!["acme/api", "acme/web"]);
        assert_eq!(g.status_labels, vec!["todo"]);
        assert_eq!(g.start_status, None, "not one of the status labels");
    }

    #[test]
    fn dismissed_deployments_round_trip_and_default_to_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let c = Config { dismissed_deployments: vec![DismissedRun { repo: "O/r".into(), run_id: 7 }], ..Config::default() };
        save(&path, &c).unwrap();
        assert_eq!(load(&path).dismissed_deployments, c.dismissed_deployments);
        let written: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["dismissedDeployments"], serde_json::json!([{"repo": "O/r", "runId": 7}]));
        let old = serde_json::from_str::<Config>(r#"{"completedTimeoutMinutes":5}"#).unwrap();
        assert!(old.dismissed_deployments.is_empty());
        assert!(!serde_json::to_string(&Config::default()).unwrap().contains("dismissedDeployments"), "none is not written");
    }

    #[test]
    fn last_shown_version_round_trips_and_defaults_to_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let c = Config { last_shown_version: Some("0.48.0".into()), ..Config::default() };
        save(&path, &c).unwrap();
        assert_eq!(load(&path).last_shown_version.as_deref(), Some("0.48.0"));
        let old = serde_json::from_str::<Config>(r#"{"completedTimeoutMinutes":5}"#).unwrap();
        assert_eq!(old.last_shown_version, None);
        assert!(!serde_json::to_string(&Config::default()).unwrap().contains("lastShownVersion"), "none is not written");
    }

    #[test]
    fn an_assistant_from_0_44_lists_its_main() {
        let old = r#"{"completedTimeoutMinutes":5,"network":{"role":"assistant","mainHost":"desk.local","mainPort":7000,"mainKey":"bWFpbg=="}}"#;
        let c = serde_json::from_str::<Config>(old).unwrap().migrate();
        assert_eq!(c.network.assistants.len(), 1);
        assert_eq!(c.network.assistants[0].key, "bWFpbg==");
        assert_eq!(c.network.assistants[0].hostname, "desk.local");
        let rows = crate::net::group::device_rows(&c.network, &crate::net::group::me(&c.network, "me"));
        assert!(rows.iter().any(|r| r.key == "bWFpbg==" && r.is_main));
    }

    #[test]
    fn migration_does_not_duplicate_the_main() {
        let old = r#"{"completedTimeoutMinutes":5,"network":{"role":"assistant","mainHost":"desk.local","mainKey":"bWFpbg=="}}"#;
        let once = serde_json::from_str::<Config>(old).unwrap().migrate();
        let twice = once.clone().migrate();
        assert_eq!(twice.network.assistants.len(), 1);
        assert_eq!(once, twice);
        assert_eq!(once.network.assistants[0].id, "bWFpbg==", "the id is the key, as for this device");
        assert_eq!(once, serde_json::from_str::<Config>(old).unwrap().migrate(), "deterministic");
        let no_key = r#"{"completedTimeoutMinutes":5,"network":{"role":"assistant","mainHost":"desk.local"}}"#;
        assert!(serde_json::from_str::<Config>(no_key).unwrap().migrate().network.assistants.is_empty());
    }

    #[test]
    fn a_paired_entry_saved_before_mirroring_existed_may_not_mirror() {
        let old = r#"{"id":"a","name":"laptop","hostname":"h","platform":"macos","token":"t"}"#;
        let a: PairedAssistant = serde_json::from_str(old).unwrap();
        assert!(!a.mirror);
    }

    #[cfg(unix)]
    #[test]
    fn save_leaves_the_config_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("maya/config.json");
        save(&p, &Config::default()).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        // A config an older version left world-readable is tightened too.
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        save(&p, &Config::default()).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(load(&p), Config::default());
    }

    #[test]
    fn the_import_saves_only_over_a_missing_or_readable_config() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.json");
        assert!(import_allowed(&p), "missing");
        std::fs::write(&p, r#"{"completedTimeoutMinutes":5,"projectsDir":"~/dev"}"#).unwrap();
        assert!(import_allowed(&p), "valid, no git yet");
        std::fs::write(&p, r#"{"completedTimeoutMinutes":5,"projectsDir":"#).unwrap();
        assert!(!import_allowed(&p), "unparseable");
    }

    #[test]
    fn defaults_to_thirty_minutes_when_missing() {
        let c = load(Path::new("/nonexistent/config.json"));
        assert_eq!(c.completed_timeout_minutes, 30);
        assert_eq!(c.completed_timeout_ms(), 1_800_000);
    }

    #[test]
    fn expands_home_and_round_trips_projects_dir() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_home("~/dev"), home.join("dev"));
        assert_eq!(expand_home("/abs/path"), Path::new("/abs/path"));
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5}"#).unwrap();
        assert!(c.projects_dir.is_none());
        let c = Config { completed_timeout_minutes: 5, projects_dir: Some("~/dev".into()), ..Default::default() };
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains("\"projectsDir\":\"~/dev\""));
        assert_eq!(c.projects_dir_path(), Some(home.join("dev")));
    }

    #[test]
    fn notifications_default_on_and_round_trip() {
        assert!(Config::default().notify_on_awaiting);
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5}"#).unwrap();
        assert!(c.notify_on_awaiting, "older config files without the field keep notifying");
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5, "notifyOnAwaiting": false}"#).unwrap();
        assert!(!c.notify_on_awaiting);
        assert!(serde_json::to_string(&c).unwrap().contains("\"notifyOnAwaiting\":false"));
    }

    #[test]
    fn debug_mode_defaults_off_and_round_trips() {
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30}"#).unwrap();
        assert!(!c.debug_mode);
        assert!(!Config::default().debug_mode);
        let mut on = Config::default();
        on.debug_mode = true;
        let text = serde_json::to_string(&on).unwrap();
        assert!(text.contains("\"debugMode\":true"), "{text}");
    }

    #[test]
    fn the_wake_word_defaults_off_and_round_trips() {
        assert!(!Config::default().wake_word);
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30,"wakeWord":true}"#).unwrap();
        assert!(c.wake_word);
        let old: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30}"#).unwrap();
        assert!(!old.wake_word);
    }

    #[test]
    fn the_listen_word_defaults_to_maya_and_round_trips() {
        assert_eq!(Config::default().listen_word(), "Maya");
        assert!(!serde_json::to_string(&Config::default()).unwrap().contains("listenWord"));
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30,"listenWord":" Jarvis "}"#).unwrap();
        assert_eq!(c.listen_word(), "Jarvis");
        let blank: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30,"listenWord":""}"#).unwrap();
        assert_eq!(blank.listen_word(), "Maya");
    }

    #[test]
    fn speaking_defaults_on_and_round_trips() {
        assert!(Config::default().speak_notifications);
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5}"#).unwrap();
        assert!(c.speak_notifications);
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5, "speakNotifications": false}"#).unwrap();
        assert!(!c.speak_notifications);
        assert!(serde_json::to_string(&c).unwrap().contains("\"speakNotifications\":false"));
    }

    #[test]
    fn muting_defaults_off_and_round_trips() {
        assert!(!Config::default().muted);
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5}"#).unwrap();
        assert!(!c.muted, "older config files without the field are not muted");
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5, "muted": true}"#).unwrap();
        assert!(c.muted);
        assert!(serde_json::to_string(&c).unwrap().contains("\"muted\":true"));
    }

    #[test]
    fn the_cards_are_compact_until_a_size_is_picked_and_only_a_pick_is_written() {
        assert_eq!(Config::default().card_size, None);
        assert_eq!(CardSize::default(), CardSize::Compact);
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30}"#).unwrap();
        assert_eq!(older.migrate().card_size, None);
        assert!(!serde_json::to_string(&Config::default()).unwrap().contains("cards"), "no pick, nothing written");
        for size in [CardSize::Compact, CardSize::Roomy, CardSize::Spacious] {
            let text = serde_json::to_string(&Config { card_size: Some(size), ..Config::default() }).unwrap();
            assert!(!text.contains("cardSize"), "{text}");
            assert_eq!(serde_json::from_str::<Config>(&text).unwrap().migrate().card_size, Some(size));
        }
        assert!(serde_json::to_string(&Config { card_size: Some(CardSize::Spacious), ..Config::default() }).unwrap().contains(r#""cards":"spacious""#));
    }

    #[test]
    fn a_size_from_0_57_0_counts_as_picked_only_when_it_is_not_spacious() {
        // 0.57.0 wrote `cardSize` for everyone, as Spacious when nobody had picked one.
        let parse = |fields: &str| serde_json::from_str::<Config>(&format!(r#"{{"completedTimeoutMinutes":30,{fields}}}"#)).unwrap();
        let read = |fields: &str| parse(fields).migrate().card_size;
        assert_eq!(read(r#""cardSize":"spacious""#), None);
        assert_eq!(read(r#""cardSize":"roomy""#), Some(CardSize::Roomy));
        assert_eq!(read(r#""cardSize":"compact""#), Some(CardSize::Compact));
        assert_eq!(read(r#""cardSize":"roomy","cards":"spacious""#), Some(CardSize::Spacious), "a pick since then wins");
        let saved = serde_json::to_string(&parse(r#""cardSize":"roomy""#).migrate()).unwrap();
        assert!(saved.contains(r#""cards":"roomy""#) && !saved.contains("cardSize"), "{saved}");
    }

    #[test]
    fn the_colour_theme_defaults_to_dark_and_round_trips() {
        assert_eq!(Config::default().color_theme, ColorTheme::Dark);
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30}"#).unwrap();
        assert_eq!(older.color_theme, ColorTheme::Dark);
        let set = Config { color_theme: ColorTheme::Light, ..Config::default() };
        let text = serde_json::to_string(&set).unwrap();
        assert!(text.contains(r#""colorTheme":"light""#), "{text}");
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap().color_theme, ColorTheme::Light);
    }

    #[test]
    fn the_message_keys_are_absent_until_chosen_and_round_trip() {
        assert_eq!(Config::default().keys, None);
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30}"#).unwrap();
        assert_eq!(older.keys, None);
        assert!(!serde_json::to_string(&older).unwrap().contains("keys"));
        let keys = KeyBindings { send: vec!["Meta+Enter".into(), "Ctrl+Enter".into()], new_line: vec![] };
        let set = Config { keys: Some(keys.clone()), ..Config::default() };
        let text = serde_json::to_string(&set).unwrap();
        assert!(text.contains(r#""keys":{"send":["Meta+Enter","Ctrl+Enter"],"newLine":[]}"#), "{text}");
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap().keys, Some(keys));
    }

    #[test]
    fn new_sessions_open_in_terminal_by_default_and_the_choice_round_trips() {
        assert_eq!(Config::default().new_session_terminal, NewSessionTerminal::Terminal);
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30}"#).unwrap();
        assert_eq!(older.new_session_terminal, NewSessionTerminal::Terminal);
        let set = Config { new_session_terminal: NewSessionTerminal::Iterm, ..Config::default() };
        let text = serde_json::to_string(&set).unwrap();
        assert!(text.contains(r#""newSessionTerminal":"iterm""#), "{text}");
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap().new_session_terminal, NewSessionTerminal::Iterm);
    }

    #[test]
    fn native_round_trips_as_native() {
        let set = Config { new_session_terminal: NewSessionTerminal::Native, ..Config::default() };
        let text = serde_json::to_string(&set).unwrap();
        assert!(text.contains(r#""newSessionTerminal":"native""#), "{text}");
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap().new_session_terminal, NewSessionTerminal::Native);
    }

    #[test]
    fn the_viewer_look_defaults_to_chat_and_round_trips() {
        assert_eq!(Config::default().viewer_theme, ViewerTheme::Chat);
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30}"#).unwrap();
        assert_eq!(older.viewer_theme, ViewerTheme::Chat);
        let set = Config { viewer_theme: ViewerTheme::Terminal, ..Config::default() };
        let text = serde_json::to_string(&set).unwrap();
        assert!(text.contains(r#""viewerTheme":"terminal""#), "{text}");
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap().viewer_theme, ViewerTheme::Terminal);
    }

    #[test]
    fn elevenlabs_is_on_only_where_it_was_the_chosen_voice() {
        let old = |json: &str| serde_json::from_str::<Config>(json).unwrap();
        assert!(old(r#"{"completedTimeoutMinutes": 5, "voiceProvider": "elevenlabs", "elevenlabsVoiceId": "abc"}"#).elevenlabs_on());
        assert!(!old(r#"{"completedTimeoutMinutes": 5, "voiceProvider": "builtin", "elevenlabsVoiceId": "abc"}"#).elevenlabs_on(), "set up but not chosen stays off");
        assert!(!Config::default().elevenlabs_on());
        assert!(!old(r#"{"completedTimeoutMinutes": 5, "voiceProvider": "elevenlabs", "elevenlabsEnabled": false}"#).elevenlabs_on());
        assert!(old(r#"{"completedTimeoutMinutes": 5, "elevenlabsEnabled": true}"#).elevenlabs_on());
    }

    #[test]
    fn voice_server_defaults_off_and_round_trips() {
        assert_eq!(Config::default().voice_server, VoiceServer::default());
        assert!(!Config::default().voice_server.enabled);
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5, "voiceServer": {"enabled": true, "url": "http://localhost:8004", "voice": "tiago.wav"}}"#).unwrap();
        assert_eq!(c.voice_server, VoiceServer { enabled: true, url: "http://localhost:8004".into(), voice: "tiago.wav".into(), model: String::new() });
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains("\"voiceServer\":{\"enabled\":true"));
        assert!(!text.contains("elevenlabsEnabled"), "unset stays unwritten");
    }

    #[test]
    fn voice_provider_defaults_to_builtin_and_round_trips() {
        assert_eq!(Config::default().voice_provider, VoiceProvider::Builtin);
        assert!(Config::default().elevenlabs_voice_id.is_none());
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5, "voiceProvider": "elevenlabs", "elevenlabsVoiceId": "abc"}"#).unwrap();
        assert_eq!(c.voice_provider, VoiceProvider::Elevenlabs);
        assert_eq!(c.elevenlabs_voice_id.as_deref(), Some("abc"));
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains("\"voiceProvider\":\"elevenlabs\""));
        assert!(text.contains("\"elevenlabsVoiceId\":\"abc\""));
    }

    #[test]
    fn clones_dir_defaults_under_home_and_expands() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(Config::default().clones_dir_path(), home.join("dev/reviews"));
        let c = Config { clones_dir: Some("~/tmp/clones".into()), ..Default::default() };
        assert_eq!(c.clones_dir_path(), home.join("tmp/clones"));
        let blank = Config { clones_dir: Some("  ".into()), ..Default::default() };
        assert_eq!(blank.clones_dir_path(), home.join("dev/reviews"));
        assert!(serde_json::to_string(&c).unwrap().contains("\"clonesDir\":\"~/tmp/clones\""));
    }

    #[test]
    fn voice_settings_default_off() {
        let c = Config::default();
        assert!(!c.listen);
        assert!(c.microphone.is_none());
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5, "listen": true, "microphone": "USB Mic"}"#).unwrap();
        assert!(c.listen);
        assert_eq!(c.microphone.as_deref(), Some("USB Mic"));
    }

    #[test]
    fn agent_defaults_to_none_and_the_brain_to_claude_code() {
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30}"#).unwrap();
        assert_eq!(c.agent, None);
        assert_eq!(c.brain(), crate::model::Harness::ClaudeCode);
        assert_eq!(c.brain_model(), None);
        assert_eq!(c.review_prompt, "");
        let text = serde_json::to_string(&c).unwrap();
        assert!(!text.contains("\"agent\""), "an unset agent is not written: {text}");
        assert!(!text.contains("interpreterModel"), "{text}");
    }

    #[test]
    fn an_old_interpreter_model_becomes_the_claude_agent_model_only() {
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30,"interpreterModel":"sonnet"}"#).unwrap();
        let c = c.migrate();
        assert_eq!(c.agent_model, "sonnet");
        assert_eq!(c.interpreter_model, None);
        assert_eq!(c.brain_model(), Some("sonnet"));
        let codex: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30,"agent":"codex","interpreterModel":"sonnet"}"#).unwrap();
        assert_eq!(codex.migrate().agent_model, "", "a Claude alias is not carried to another agent");
        let kept: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30,"agentModel":"haiku","interpreterModel":"sonnet"}"#).unwrap();
        assert_eq!(kept.migrate().agent_model, "haiku", "a model already chosen wins");
    }

    #[test]
    fn action_prompt_round_trips_and_defaults_blank() {
        let c = Config { action_prompt: "/fix {title}".into(), ..Default::default() };
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains("\"actionPrompt\":\"/fix {title}\""), "{text}");
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap().action_prompt, "/fix {title}");
        // A config saved before the setting existed reads it as blank.
        let mut older = serde_json::to_value(Config::default()).unwrap();
        older.as_object_mut().unwrap().remove("actionPrompt");
        assert_eq!(serde_json::from_value::<Config>(older).unwrap().action_prompt, "");
    }

    #[test]
    fn agent_model_and_review_prompt_round_trip() {
        let c = Config { agent: Some(crate::model::Harness::Grok), agent_model: "grok-4.7".into(), review_prompt: "/should-i-approve".into(), ..Default::default() };
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains("\"agent\":\"grok\""), "{text}");
        assert!(text.contains("\"agentModel\":\"grok-4.7\""), "{text}");
        assert!(text.contains("\"reviewPrompt\":\"/should-i-approve\""), "{text}");
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(back.brain(), crate::model::Harness::Grok);
        assert_eq!(back.brain_model(), Some("grok-4.7"));
        assert_eq!(Config { agent_model: "   ".into(), ..Default::default() }.brain_model(), None, "blank means the agent's default");
    }

    #[test]
    fn recogniser_defaults_to_system_and_round_trips() {
        let c: Config = serde_json::from_str::<Config>(r#"{"completedTimeoutMinutes": 5}"#).unwrap().for_this_platform();
        assert_eq!(c.recognizer, if cfg!(any(windows, target_os = "linux")) { Recognizer::Builtin } else { Recognizer::System });
        assert_eq!(c.whisper_model, "base.en-q5_1");
        let c = Config { recognizer: Recognizer::Builtin, whisper_model: "tiny.en".into(), ..Default::default() };
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains("\"recognizer\":\"builtin\""));
        assert!(text.contains("\"whisperModel\":\"tiny.en\""));
    }

    #[test]
    fn windows_and_linux_always_run_the_built_in_recogniser() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.json");
        save(&p, &Config { recognizer: Recognizer::System, ..Default::default() }).unwrap();
        let expected = if cfg!(any(windows, target_os = "linux")) { Recognizer::Builtin } else { Recognizer::System };
        assert_eq!(load(&p).recognizer, expected);
        assert_eq!(Config { recognizer: Recognizer::System, ..Default::default() }.for_this_platform().recognizer, expected);
    }

    #[test]
    fn round_trips_and_uses_camel_case() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("nested/config.json");
        save(&p, &Config { completed_timeout_minutes: 5, projects_dir: None, ..Default::default() }).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains("completedTimeoutMinutes"));
        assert_eq!(load(&p).completed_timeout_minutes, 5);
    }

    #[test]
    fn voice_volume_defaults_to_full_and_stays_in_range() {
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 30}"#).unwrap();
        assert_eq!(c.voice_volume(), 100, "a config from before the slider reads as the slider's 100%");
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 30, "voiceVolume": 60}"#).unwrap();
        assert_eq!(c.voice_volume(), 60);
        assert_eq!(serde_json::to_value(&c).unwrap()["voiceVolume"], 60);
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 30, "voiceVolume": 3}"#).unwrap();
        assert_eq!(c.voice_volume(), MIN_VOICE_VOLUME, "never so quiet that a line plays in silence");
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 30, "voiceVolume": 200}"#).unwrap();
        assert_eq!(c.voice_volume(), 100);
    }

    #[test]
    fn the_slider_full_volume_is_sixty_percent_of_the_engines() {
        let at = |v: u8| Config { voice_volume: v, ..Config::default() }.voice_loudness();
        assert_eq!(Config::default().voice_loudness(), 60, "100% on the slider is what 60% used to be");
        assert_eq!(at(100), 60);
        assert_eq!(at(50), 30);
        assert_eq!(at(10), 6);
        assert_eq!(at(0), 6, "clamped to the slider's minimum first");
    }

    #[test]
    fn network_defaults_to_off_and_round_trips() {
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5}"#).unwrap();
        assert_eq!(c.network.role, NetworkRole::Off);
        assert_eq!(c.network.port, 0, "0 means the default port");
        assert!(c.network.assistants.is_empty());
        let mut c = Config::default();
        c.network.role = NetworkRole::Assistant;
        c.network.main_host = "10.0.0.2".into();
        c.network.main_key = "abc".into();
        c.network.assistants.push(PairedAssistant { id: "x".into(), name: "laptop".into(), hostname: "h".into(), platform: "macos".into(), key: "k".into(), address: "192.168.55.70".into(), last_seen: Some(1_700_000_000_000), mirror: false, generation: 0 });
        let text = serde_json::to_string(&c).unwrap();
        assert!(text.contains("\"role\":\"assistant\"") && text.contains("\"mainHost\":\"10.0.0.2\"") && text.contains("\"assistants\":[{"), "{text}");
        assert!(text.contains("\"address\":\"192.168.55.70\"") && text.contains("\"lastSeen\":1700000000000"), "{text}");
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), c);
    }

    #[test]
    fn a_paired_assistant_saved_before_addresses_loads_without_one() {
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 5, "network": {"assistants": [{"id": "x", "name": "laptop", "hostname": "h", "platform": "macos", "token": "t"}]}}"#).unwrap();
        assert_eq!(c.network.assistants[0].address, "");
        assert_eq!(c.network.assistants[0].last_seen, None);
    }

    #[test]
    fn protocol_1_pairings_are_dropped_and_the_user_told_to_pair_again() {
        let old = r#"{"completedTimeoutMinutes":5,"network":{"role":"main","assistants":[{"id":"x","name":"laptop","hostname":"h","platform":"macos","token":"t"},{"id":"y","name":"mini","hostname":"h","platform":"macos","key":"a2V5"}]}}"#;
        let c = serde_json::from_str::<Config>(old).unwrap().migrate();
        assert_eq!(c.network.assistants.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["y"]);
        assert!(c.network.pair_again);
        let old_link = r#"{"completedTimeoutMinutes":5,"network":{"role":"assistant","mainHost":"desk.local","assistantId":"a","token":"t"}}"#;
        assert!(serde_json::from_str::<Config>(old_link).unwrap().migrate().network.pair_again);
        let switched_off = r#"{"completedTimeoutMinutes":5,"network":{"role":"off","mainHost":"desk.local","assistantId":"a","token":"t"}}"#;
        assert!(serde_json::from_str::<Config>(switched_off).unwrap().migrate().network.pair_again, "an old link switched Off is told too");
        let typed_only = r#"{"completedTimeoutMinutes":5,"network":{"role":"assistant","mainHost":"desk.local"}}"#;
        assert!(!serde_json::from_str::<Config>(typed_only).unwrap().migrate().network.pair_again, "a host typed but never paired");
        let resaved = serde_json::to_string(&serde_json::from_str::<Config>(old_link).unwrap()).unwrap();
        assert!(!resaved.contains(r#""token":"t""#), "the protocol 1 token is never written back");
        let fresh = Config::default().migrate();
        assert!(!fresh.network.pair_again, "nothing was paired, nothing to say");
    }

    #[test]
    fn notify_on_pr_review_defaults_on_and_reads_from_older_files() {
        assert!(Config::default().notify_on_pr_review);
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 30}"#).unwrap();
        assert!(older.notify_on_pr_review, "a file written before the field reads as on");
        let text = serde_json::to_string(&Config { notify_on_pr_review: false, ..Config::default() }).unwrap();
        assert!(text.contains(r#""notifyOnPrReview":false"#));
    }

    #[test]
    fn release_notes_art_defaults_on_and_reads_from_older_files() {
        assert!(Config::default().release_notes_art);
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 30}"#).unwrap();
        assert!(older.release_notes_art, "a file written before the field shows her");
        let text = serde_json::to_string(&Config { release_notes_art: false, ..Config::default() }).unwrap();
        assert!(text.contains(r#""releaseNotesArt":false"#));
    }

    #[test]
    fn format_terminal_replies_defaults_on_and_reads_from_older_files() {
        assert!(Config::default().format_terminal_replies);
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 30}"#).unwrap();
        assert!(older.format_terminal_replies, "a file written before the field formats");
        let text = serde_json::to_string(&Config { format_terminal_replies: false, ..Config::default() }).unwrap();
        assert!(text.contains(r#""formatTerminalReplies":false"#));
        assert!(!serde_json::from_str::<Config>(&text).unwrap().format_terminal_replies);
    }

    #[test]
    fn notify_on_completed_defaults_on_and_reads_from_older_files() {
        assert!(Config::default().notify_on_completed);
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes": 30, "notifyOnAwaiting": false}"#).unwrap();
        assert!(older.notify_on_completed, "a file written before the field reads as on");
        assert!(!older.notify_on_awaiting);
        let text = serde_json::to_string(&Config { notify_on_completed: false, ..Config::default() }).unwrap();
        assert!(text.contains(r#""notifyOnCompleted":false"#));
    }

    #[test]
    fn git_defaults_to_github_on_reading_gh_token_and_gitlab_off() {
        let c = Config::default();
        assert_eq!(c.git, None, "no git field until the first start imports gh's token");
        let conns = c.git_connections();
        assert_eq!(conns.len(), 2);
        assert_eq!((conns[0].provider, conns[0].enabled), (GitProvider::Github, true));
        assert_eq!(conns[0].token, TokenSource::Env { name: "GH_TOKEN".into() });
        assert_eq!((conns[1].provider, conns[1].enabled, conns[1].base_url.clone()), (GitProvider::Gitlab, false, None));
        assert_eq!(conns[1].token, TokenSource::Env { name: "GITLAB_TOKEN".into() });
    }

    #[test]
    fn an_older_config_reads_with_no_git_field_and_round_trips_once_set() {
        let older: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30}"#).unwrap();
        assert_eq!(older.git, None);
        let set = Config { git: Some(git_after_import(true)), ..Config::default() };
        let text = serde_json::to_string(&set).unwrap();
        assert!(text.contains(r#""git":[{"provider":"github","enabled":true,"token":{"kind":"stored"},"clone":"ssh"}"#), "{text}");
        assert!(text.contains(r#"{"provider":"gitlab","enabled":false,"token":{"kind":"env","name":"GITLAB_TOKEN"},"clone":"ssh"}"#), "{text}");
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(back.git, set.git);
    }

    #[test]
    fn an_old_config_has_no_relay() {
        let c: Config = serde_json::from_str(r#"{"completedTimeoutMinutes":30,"network":{"role":"main","groupVersion":2}}"#).unwrap();
        assert_eq!(c.network.relay, None);
    }

    #[test]
    fn a_git_connection_clones_over_ssh_unless_set_to_https() {
        assert_eq!(GitConnection::default_for(GitProvider::Github).clone, CloneProtocol::Ssh);
        assert_eq!(CloneProtocol::default(), CloneProtocol::Ssh);
        let older: GitConnection = serde_json::from_str(r#"{"provider":"gitlab","enabled":true,"token":{"kind":"stored"}}"#).unwrap();
        assert_eq!(older.clone, CloneProtocol::Ssh);
        let https: GitConnection = serde_json::from_str(r#"{"provider":"github","enabled":true,"token":{"kind":"stored"},"clone":"https"}"#).unwrap();
        assert_eq!(https.clone, CloneProtocol::Https);
        let text = serde_json::to_string(&https).unwrap();
        assert!(text.contains(r#""clone":"https""#), "{text}");
        assert_eq!(serde_json::from_str::<GitConnection>(&text).unwrap(), https);
    }

    #[test]
    fn git_connections_fills_in_a_missing_provider_and_keeps_the_order() {
        let only_gitlab = GitConnection { provider: GitProvider::Gitlab, enabled: true, base_url: Some("https://gitlab.acme.io".into()), token: TokenSource::Stored, clone: CloneProtocol::Ssh };
        let c = Config { git: Some(vec![only_gitlab.clone()]), ..Config::default() };
        let conns = c.git_connections();
        assert_eq!(conns[0], GitConnection::default_for(GitProvider::Github));
        assert_eq!(conns[1], only_gitlab);
    }

    #[test]
    fn the_import_stores_github_as_a_pasted_token_or_falls_back_to_gh_token() {
        assert_eq!(git_after_import(true)[0].token, TokenSource::Stored);
        assert_eq!(git_after_import(false)[0].token, TokenSource::Env { name: "GH_TOKEN".into() });
        assert!(git_after_import(true)[0].enabled);
        assert!(!git_after_import(true)[1].enabled, "GitLab starts off");
    }

    #[test]
    fn web_base_is_github_or_the_gitlab_url_defaulting_to_gitlab_com() {
        assert_eq!(GitConnection::default_for(GitProvider::Github).web_base(), "https://github.com");
        let mut gl = GitConnection::default_for(GitProvider::Gitlab);
        assert_eq!(gl.web_base(), "https://gitlab.com");
        gl.base_url = Some("  ".into());
        assert_eq!(gl.web_base(), "https://gitlab.com", "blank is the default");
        gl.base_url = Some("https://acme.io/gitlab/".into());
        assert_eq!(gl.web_base(), "https://acme.io/gitlab");
    }

    #[test]
    fn env_name_is_the_default_when_blank() {
        let mut c = GitConnection::default_for(GitProvider::Github);
        c.token = TokenSource::Env { name: " ".into() };
        assert_eq!(c.env_name().as_deref(), Some("GH_TOKEN"));
        c.token = TokenSource::Env { name: " MY_TOKEN ".into() };
        assert_eq!(c.env_name().as_deref(), Some("MY_TOKEN"));
        c.token = TokenSource::Stored;
        assert_eq!(c.env_name(), None);
    }

    #[test]
    fn env_names_are_letters_digits_and_underscores_only() {
        for ok in ["GH_TOKEN", "_x", "a1"] {
            assert!(valid_env_name(ok), "{ok}");
        }
        for bad in ["", "1A", "GH TOKEN", "GH_TOKEN; rm -rf ~", "$(id)", "A-B", "É"] {
            assert!(!valid_env_name(bad), "{bad}");
        }
    }

    #[test]
    fn validate_git_refuses_a_bad_url_or_variable_name() {
        let gl = |url: &str| GitConnection { base_url: Some(url.into()), ..GitConnection::default_for(GitProvider::Gitlab) };
        assert!(validate_git(&[gl("https://gitlab.acme.io")]).is_ok());
        assert!(validate_git(&[gl("http://10.0.0.5:8080/gitlab")]).is_ok());
        assert!(validate_git(&[gl("")]).is_ok(), "blank means gitlab.com");
        assert_eq!(validate_git(&[gl("gitlab.acme.io")]).unwrap_err(), "GitLab URL must be an http(s) address.");
        assert_eq!(validate_git(&[gl("https://")]).unwrap_err(), "GitLab URL must be an http(s) address.");
        assert_eq!(validate_git(&[gl("https://oauth2:glpat-x@gitlab.acme.io")]).unwrap_err(), "GitLab URL must be an http(s) address.", "no credentials in the URL");
        for bad in ["https://gitlab.acme.io?x", "https://gitlab.acme.io#x", "https://gitlab.acme.io:bad", "https://gitlab.acme.io:", "https://gitlab acme.io", "https://gitlab.acme.io:80a/x", "https://[::1", "https://gitlab.example:8443:9443"] {
            assert_eq!(validate_git(&[gl(bad)]).unwrap_err(), "GitLab URL must be an http(s) address.", "{bad}");
        }
        assert!(validate_git(&[gl("https://[::1]:8443/gitlab")]).is_ok());
        assert!(validate_git(&[gl("https://[::1]")]).is_ok());
        let bad_env = GitConnection { token: TokenSource::Env { name: "GH_TOKEN; rm -rf ~".into() }, ..GitConnection::default_for(GitProvider::Github) };
        assert_eq!(validate_git(&[bad_env]).unwrap_err(), "The GitHub token variable must be a name like GH_TOKEN.");
        let blank_env = GitConnection { token: TokenSource::Env { name: "".into() }, ..GitConnection::default_for(GitProvider::Github) };
        assert!(validate_git(&[blank_env]).is_ok(), "blank means the default");
    }

    #[test]
    fn normalize_git_trims_the_url_and_a_pasted_api_suffix_and_the_name() {
        let mut c = Config {
            git: Some(vec![
                GitConnection { token: TokenSource::Env { name: " GH_TOKEN ".into() }, ..GitConnection::default_for(GitProvider::Github) },
                GitConnection { base_url: Some(" https://gitlab.acme.io/api/v4/ ".into()), ..GitConnection::default_for(GitProvider::Gitlab) },
            ]),
            ..Config::default()
        };
        c.normalize_git();
        let g = c.git.unwrap();
        assert_eq!(g[0].token, TokenSource::Env { name: "GH_TOKEN".into() });
        assert_eq!(g[1].base_url.as_deref(), Some("https://gitlab.acme.io"));
        let mut blank = Config { git: Some(vec![GitConnection { base_url: Some("  ".into()), ..GitConnection::default_for(GitProvider::Gitlab) }]), ..Config::default() };
        blank.normalize_git();
        assert_eq!(blank.git.unwrap()[0].base_url, None);
        let mut none = Config::default();
        none.normalize_git();
        assert_eq!(none.git, None, "nothing to normalise stays unimported");
    }
}
