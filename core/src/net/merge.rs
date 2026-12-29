//! Local and remote cards as one board, and where a session id lives.

use crate::model::Card;
use std::collections::HashSet;

pub const STALE_MS: u64 = 30_000;
pub const EXPIRE_MS: u64 = 5 * 60_000;

/// The last snapshot from one assistant.
#[derive(Clone, Debug)]
pub struct RemoteBoard {
    pub machine: String,
    pub hostname: String,
    pub platform: String,
    /// The assistant's IP address as the main sees it.
    pub address: String,
    pub cards: Vec<Card>,
    pub dirs: Vec<String>,
    /// The agents this machine can start, as it last reported them; `None`
    /// for an older Maya, which starts Claude Code only.
    pub agents: Option<Vec<crate::agents::AgentInfo>>,
    /// What was running on it when its Maya last stopped, as it last said;
    /// `None` for an older Maya. Kept in memory for this run only.
    pub remembered: Option<Vec<crate::remembered::Remembered>>,
    /// Whether its Maya starts a session in a worktree when asked: it is
    /// connected and announced `CAP_WORKTREE`.
    pub worktrees: bool,
    /// Whether its native cards' live terminals can be opened from here:
    /// its Maya announced `CAP_TERMINAL` and this main hosts terminals too.
    pub terminals: bool,
    /// The terminals a new or resumed session there can open in: it is
    /// connected and announced `CAP_PICK_TERMINAL`; `None` otherwise.
    pub terminal_choices: Option<crate::terminal_choice::TerminalChoices>,
    /// Its machine-wide slash commands, per agent, as its last `commands`
    /// said; `None` for an older Maya, which never sends them. Kept in
    /// memory for this run only.
    pub commands: Option<Vec<crate::commands::AgentCommands>>,
    pub received_at: u64,
    pub connected: bool,
    /// The custom agents a new session there can start, as its last board
    /// said: it announced `CAP_CUSTOM_AGENTS`; `None` for an older Maya,
    /// which would start the built-in agent instead.
    pub custom_agents: Option<Vec<crate::custom_agent::CustomAgent>>,
    /// Whether it announced `CAP_CUSTOM_RESUME`: it resumes with a custom
    /// agent. An older Maya would resume from `~/.claude`.
    pub custom_resume: bool,
    /// Whether it announced `CAP_IMAGES`: it answers a request for an image.
    pub images: bool,
    /// Whether it announced `CAP_REPLIES`: it answers a request for a session's replies.
    pub replies: bool,
    /// Its routines, runs and questions, as its last `routines` said, with
    /// `machine` set to this label and `away` set while it is not connected;
    /// `None` until it sends them, and always from an older Maya.
    pub routines: Option<crate::routine::view::MachineRoutines>,
}

/// Whether the assistant shown as `machine` is connected now.
pub fn is_connected(remotes: &[RemoteBoard], machine: &str) -> bool {
    remotes.iter().any(|b| b.machine == machine && b.connected)
}

/// The terminals the assistant shown as `machine` offers, if it is connected
/// and announced them.
pub fn terminal_choices_of(remotes: &[RemoteBoard], machine: &str) -> Option<crate::terminal_choice::TerminalChoices> {
    remotes.iter().find(|b| b.machine == machine).and_then(|b| b.terminal_choices.clone())
}

/// The machine-wide slash commands of the assistant shown as `machine`, as
/// it last sent them; `None` when its Maya is too old to send them.
pub fn commands_of(remotes: &[RemoteBoard], machine: &str) -> Option<Vec<crate::commands::AgentCommands>> {
    remotes.iter().find(|b| b.machine == machine).and_then(|b| b.commands.clone())
}

/// Every assistant's routines, as each last sent them, each named by its own
/// board so a copy can't pose as the main or another machine.
pub fn routines_of(remotes: &[RemoteBoard]) -> Vec<crate::routine::view::MachineRoutines> {
    remotes.iter().filter_map(|b| b.routines.clone().map(|r| crate::routine::view::MachineRoutines { machine: b.machine.clone(), ..r })).collect()
}

/// Whether the assistant shown as `machine` sends its routines: its Maya is
/// new enough to be asked about them.
pub fn takes_routines(remotes: &[RemoteBoard], machine: &str) -> bool {
    remotes.iter().any(|b| b.machine == machine && b.routines.is_some())
}

/// The custom agents of the assistant shown as `machine`, as its board last
/// listed them; `None` when its Maya is too old to start one.
pub fn custom_agents_of(remotes: &[RemoteBoard], machine: &str) -> Option<Vec<crate::custom_agent::CustomAgent>> {
    remotes.iter().find(|b| b.machine == machine).and_then(|b| b.custom_agents.clone())
}

/// Whether the assistant shown as `machine` resumes with a custom agent.
pub fn custom_resume_of(remotes: &[RemoteBoard], machine: &str) -> bool {
    remotes.iter().any(|b| b.machine == machine && b.custom_resume)
}

/// Whether the assistant shown as `machine` answers requests for a session's replies.
pub fn replies_of(remotes: &[RemoteBoard], machine: &str) -> bool {
    remotes.iter().any(|b| b.machine == machine && b.replies)
}

/// Whether the assistant shown as `machine` answers requests for images.
pub fn images_of(remotes: &[RemoteBoard], machine: &str) -> bool {
    remotes.iter().any(|b| b.machine == machine && b.images)
}

/// Local cards first, then each machine's cards with `machine` set and
/// `stale` when the snapshot is old or the link is down; machines quiet for
/// `EXPIRE_MS` are left out.
///
/// A session id shows once: a local session wins over any remote card with
/// its id (what `route` does too), a disconnected board's card gives way to a
/// connected board listing the same id (a machine paired again, whose old
/// snapshot lingers), and otherwise the first board listing it wins.
pub fn merged(local: Vec<Card>, remotes: &[RemoteBoard], now_ms: u64) -> Vec<Card> {
    let connected: HashSet<&str> = remotes.iter().filter(|b| b.connected && live(b, now_ms)).flat_map(|b| b.cards.iter().map(|c| c.session_id.as_str())).collect();
    let mut seen: HashSet<String> = local.iter().map(|c| c.session_id.clone()).collect();
    let mut out = local;
    for b in remotes {
        let age = now_ms.saturating_sub(b.received_at);
        if !live(b, now_ms) {
            continue;
        }
        let stale = !b.connected || age > STALE_MS;
        for c in &b.cards {
            if seen.contains(&c.session_id) || (!b.connected && connected.contains(c.session_id.as_str())) {
                continue;
            }
            seen.insert(c.session_id.clone());
            let mut c = c.clone();
            c.machine = Some(b.machine.clone());
            c.machine_address = Some(b.address.clone()).filter(|a| !a.is_empty());
            c.machine_platform = Some(b.platform.clone()).filter(|p| !p.is_empty());
            c.stale = stale;
            c.live = c.native && b.terminals && b.connected;
            out.push(c);
        }
    }
    out
}

/// The "was running" list the banner shows: this machine's first, then each
/// assistant's last list, labelled with its machine and marked waiting while
/// it is not connected. Kept for this run however old the board.
pub fn remembered(local: Vec<crate::remembered::Remembered>, remotes: &[RemoteBoard]) -> Vec<crate::remembered::RememberedRow> {
    use crate::remembered::RememberedRow;
    let mut out: Vec<RememberedRow> = local.into_iter().map(|entry| RememberedRow { machine: None, waiting: false, entry }).collect();
    for b in remotes {
        for e in b.remembered.iter().flatten() {
            out.push(RememberedRow { machine: Some(b.machine.clone()), waiting: !b.connected, entry: e.clone() });
        }
    }
    out
}

/// A board heard from within `EXPIRE_MS`; older ones are left out everywhere.
fn live(b: &RemoteBoard, now_ms: u64) -> bool {
    now_ms.saturating_sub(b.received_at) <= EXPIRE_MS
}

/// Labels as shown on cards and said by Maya, from `(name, address)`: the
/// plain name, or `name (address)` for every entry sharing its name.
/// Machines are told apart by address; names are only labels.
pub fn display_names(entries: &[(String, String)]) -> Vec<String> {
    entries
        .iter()
        .map(|(name, address)| {
            if entries.iter().filter(|(n, _)| n == name).count() < 2 {
                name.clone()
            } else if address.is_empty() {
                format!("{name} (address unknown)")
            } else {
                format!("{name} ({address})")
            }
        })
        .collect()
}

/// The machine a session id runs on; a connected board wins over a
/// disconnected one listing the same id, and an expired board (one `merged`
/// leaves out) lists nothing.
pub fn machine_of(remotes: &[RemoteBoard], session_id: &str, now_ms: u64) -> Option<String> {
    let listing = || remotes.iter().filter(|b| live(b, now_ms) && b.cards.iter().any(|c| c.session_id == session_id));
    listing().find(|b| b.connected).or_else(|| listing().next()).map(|b| b.machine.clone())
}

/// Where a command for `session_id` goes: `None` (this Mac) when it is one
/// of `local_ids`, the live local sessions, else the machine listing it.
/// The same precedence as `merged`, so a command reaches the card shown.
pub fn route(local_ids: &[String], remotes: &[RemoteBoard], session_id: &str, now_ms: u64) -> Option<String> {
    if local_ids.iter().any(|id| id == session_id) {
        return None;
    }
    machine_of(remotes, session_id, now_ms)
}

pub fn dirs_of(remotes: &[RemoteBoard], machine: &str) -> Vec<String> {
    remotes.iter().find(|b| b.machine == machine).map(|b| b.dirs.clone()).unwrap_or_default()
}

/// The agents `machine` can start, as it last reported them; None for an
/// older Maya, which starts Claude Code only.
pub fn agents_of(remotes: &[RemoteBoard], machine: &str) -> Option<Vec<crate::agents::AgentInfo>> {
    remotes.iter().find(|b| b.machine == machine).and_then(|b| b.agents.clone())
}

/// Whether `machine`'s Maya starts a session in a worktree when asked; an
/// older Maya, or one not connected, does not.
pub fn worktrees_of(remotes: &[RemoteBoard], machine: &str) -> bool {
    remotes.iter().find(|b| b.machine == machine).is_some_and(|b| b.worktrees)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Card, Harness, State};

    fn card(id: &str, name: &str) -> Card {
        Card { session_id: id.into(), pid: 1, name: name.into(), cwd: "/x/p".into(), state: State::Idle, state_since: 0, snippet: "".into(), awaiting: None, has_inbox: true, harness: Harness::ClaudeCode, pr: None, context: None, machine: None, machine_address: None, machine_platform: None, terminal: None, stale: false, model: None, branch: None, brain: false, native: false, shell: false, usage: None, limits: None, status_line: None, live: false, transcript_size: None, config_dir: None }
    }

    fn board(machine: &str, hostname: &str, ids: &[&str], received_at: u64, connected: bool) -> RemoteBoard {
        RemoteBoard { machine: machine.into(), hostname: hostname.into(), platform: "macos".into(), address: "10.0.0.9".into(), cards: ids.iter().map(|i| card(i, i)).collect(), dirs: vec!["proj".into()], agents: None, remembered: None, worktrees: false, terminals: false, terminal_choices: None, commands: None, received_at, connected, custom_agents: None, custom_resume: false, images: false, replies: false, routines: None }
    }

    #[test]
    fn a_routines_copy_is_named_by_its_board_not_by_itself() {
        let mut b = board("laptop", "h1", &[], 1_000, true);
        b.routines = Some(crate::routine::view::MachineRoutines { machine: "Mac".into(), ..Default::default() });
        let got = routines_of(&[b]);
        assert_eq!(got.iter().map(|m| m.machine.as_str()).collect::<Vec<_>>(), ["laptop"]);
    }

    #[test]
    fn remote_cards_follow_local_ones_and_carry_their_machine() {
        let m = merged(vec![card("l1", "local")], &[board("laptop", "h1", &["r1", "r2"], 1_000, true)], 1_500);
        assert_eq!(m.iter().map(|c| c.session_id.as_str()).collect::<Vec<_>>(), ["l1", "r1", "r2"]);
        assert_eq!(m[0].machine, None);
        assert_eq!(m[1].machine.as_deref(), Some("laptop"));
        assert_eq!(m[1].machine_address.as_deref(), Some("10.0.0.9"));
        assert_eq!(m[0].machine_address, None);
        assert_eq!(m[1].machine_platform.as_deref(), Some("macos"), "the platform rides along for the tooltip");
        assert_eq!(m[0].machine_platform, None);
        let json = serde_json::to_value(&m[1]).unwrap();
        assert_eq!(json["machinePlatform"], "macos");
        assert!(serde_json::to_value(&m[0]).unwrap().get("machinePlatform").is_none(), "a local card carries none");
        assert!(!m[1].stale);
    }

    #[test]
    fn custom_agents_of_reads_the_machines_board() {
        let max = crate::custom_agent::CustomAgent { id: "agent-1".into(), command: "claude-max".into(), kind: Harness::ClaudeCode, config_dir: None };
        let boards = vec![board("old", "h", &[], 0, true), RemoteBoard { custom_agents: Some(vec![max.clone()]), ..board("new", "h", &[], 0, true) }];
        assert_eq!(custom_agents_of(&boards, "old"), None);
        assert_eq!(custom_agents_of(&boards, "new"), Some(vec![max]));
        assert_eq!(custom_agents_of(&boards, "nope"), None);
    }

    #[test]
    fn replies_of_reads_the_machines_board() {
        let boards = vec![board("old", "h", &[], 0, true), RemoteBoard { replies: true, ..board("new", "h", &[], 0, true) }];
        assert!(!replies_of(&boards, "old"));
        assert!(replies_of(&boards, "new"));
        assert!(!replies_of(&boards, "nope"));
    }

    #[test]
    fn images_of_reads_the_machines_board() {
        let boards = vec![board("old", "h", &[], 0, true), RemoteBoard { images: true, ..board("new", "h", &[], 0, true) }];
        assert!(!images_of(&boards, "old"));
        assert!(images_of(&boards, "new"));
        assert!(!images_of(&boards, "nope"));
    }

    #[test]
    fn custom_resume_of_reads_the_machines_board() {
        let boards = vec![board("old", "h", &[], 0, true), RemoteBoard { custom_resume: true, ..board("new", "h", &[], 0, true) }];
        assert!(!custom_resume_of(&boards, "old"));
        assert!(custom_resume_of(&boards, "new"));
        assert!(!custom_resume_of(&boards, "nope"));
    }

    #[test]
    fn a_remote_cards_terminal_name_survives_the_merge() {
        let mut b = board("laptop", "h", &["r1"], 1_000, true);
        b.cards[0].terminal = Some("maya-1a2b3c4d".into());
        let out = merged(vec![], &[b], 1_000);
        assert_eq!(out[0].terminal.as_deref(), Some("maya-1a2b3c4d"));
    }

    #[test]
    fn stale_after_thirty_seconds_or_disconnect_and_gone_after_five_minutes() {
        let fresh = merged(vec![], &[board("a", "h", &["r"], 1_000, true)], 1_000 + STALE_MS);
        assert!(!fresh[0].stale);
        let stale = merged(vec![], &[board("a", "h", &["r"], 1_000, true)], 1_000 + STALE_MS + 1);
        assert!(stale[0].stale);
        let dropped = merged(vec![], &[board("a", "h", &["r"], 1_000, false)], 1_500);
        assert!(dropped[0].stale, "a disconnect greys at once");
        assert!(merged(vec![], &[board("a", "h", &["r"], 1_000, false)], 1_000 + EXPIRE_MS + 1).is_empty());
    }

    #[test]
    fn a_session_id_shows_once_and_a_connected_board_wins() {
        // The old pairing's snapshot sorts first but is disconnected.
        let boards = [board("laptop (10.0.0.5)", "h", &["r1", "old"], 1_000, false), board("laptop (10.0.0.6)", "h", &["r1", "r2"], 1_000, true)];
        let m = merged(vec![], &boards, 1_500);
        let ids: Vec<(&str, &str)> = m.iter().map(|c| (c.session_id.as_str(), c.machine.as_deref().unwrap())).collect();
        assert_eq!(ids, [("old", "laptop (10.0.0.5)"), ("r1", "laptop (10.0.0.6)"), ("r2", "laptop (10.0.0.6)")]);
        // Two connected boards listing the same id: the first wins.
        let both = [board("a", "h1", &["r1"], 1_000, true), board("b", "h2", &["r1"], 1_000, true)];
        assert_eq!(merged(vec![], &both, 1_500).iter().map(|c| c.machine.clone().unwrap()).collect::<Vec<_>>(), ["a"]);
    }

    #[test]
    fn routing_prefers_the_connected_board() {
        let boards = [board("laptop (10.0.0.5)", "h", &["r1"], 0, false), board("laptop (10.0.0.6)", "h", &["r1"], 0, true)];
        assert_eq!(machine_of(&boards, "r1", 0).as_deref(), Some("laptop (10.0.0.6)"));
        let none_connected = [board("a", "h", &["r1"], 0, false), board("b", "h", &["r1"], 0, false)];
        assert_eq!(machine_of(&none_connected, "r1", 0).as_deref(), Some("a"));
        // An expired board is off the board, so its sessions route nowhere.
        let expired = [board("a", "h", &["r1"], 1_000, false), board("b", "h", &["r2"], 1_000 + EXPIRE_MS, true)];
        let now = 1_000 + EXPIRE_MS + 1;
        assert_eq!(machine_of(&expired, "r1", now), None);
        assert_eq!(machine_of(&expired, "r2", now).as_deref(), Some("b"));
        assert!(merged(vec![], &expired, now).iter().all(|c| c.session_id != "r1"), "the same rule as merged");
    }

    #[test]
    fn two_equal_names_both_carry_their_address() {
        let e = |n: &str, a: &str| (n.to_string(), a.to_string());
        let names = display_names(&[e("Gnowee", "192.168.55.70"), e("Gnowee", "192.168.55.71"), e("desk", "192.168.55.72")]);
        assert_eq!(names, ["Gnowee (192.168.55.70)", "Gnowee (192.168.55.71)", "desk"]);
        assert_eq!(display_names(&[e("laptop", "10.0.0.5")]), ["laptop"], "a unique name stays plain");
        assert_eq!(display_names(&[e("laptop", ""), e("laptop", "10.0.0.5")]), ["laptop (address unknown)", "laptop (10.0.0.5)"], "an entry saved before addresses were kept");
    }

    #[test]
    fn a_local_session_wins_over_a_remote_card_with_its_id() {
        let mut local = card("same", "mine");
        local.cwd = "/here".into();
        let m = merged(vec![local, card("l2", "l2")], &[board("laptop", "h", &["same", "r1"], 1_000, true)], 1_500);
        let ids: Vec<(&str, Option<&str>)> = m.iter().map(|c| (c.session_id.as_str(), c.machine.as_deref())).collect();
        assert_eq!(ids, [("same", None), ("l2", None), ("r1", Some("laptop"))], "one card for the id, the local one");
        assert_eq!(m[0].cwd, "/here");
        // Routing follows the board: the live local session is not routed away.
        let boards = [board("laptop", "h", &["same", "r1"], 0, true)];
        let local_ids = vec!["same".to_string(), "l2".to_string()];
        assert_eq!(route(&local_ids, &boards, "same", 0), None);
        assert_eq!(route(&local_ids, &boards, "r1", 0).as_deref(), Some("laptop"));
        assert_eq!(route(&[], &boards, "same", 0).as_deref(), Some("laptop"), "once the local session ends, the remote one routes");
    }

    #[test]
    fn only_a_board_from_a_maya_with_live_terminals_marks_its_native_cards_live() {
        let native = |b: &mut RemoteBoard| b.cards[0].native = true;
        let mut hosts = board("desk", "h1", &["d1", "d2"], 1_000, true);
        native(&mut hosts);
        hosts.terminals = true;
        let mut older = board("laptop", "h2", &["l1"], 1_000, true);
        native(&mut older);
        let mut away = board("mini", "h3", &["m1"], 1_000, false);
        native(&mut away);
        away.terminals = true;
        let live: Vec<(String, bool)> = merged(vec![], &[hosts, older, away], 1_500).into_iter().map(|c| (c.session_id, c.live)).collect();
        let want = [("d1", true), ("d2", false), ("l1", false), ("m1", false)].map(|(id, l)| (id.to_string(), l));
        assert_eq!(live, want, "only the native card of a connected board whose Maya hosts terminals");
    }

    #[test]
    fn routes_a_session_id_to_its_machine() {
        let boards = [board("a", "h1", &["r1"], 0, true), board("b", "h2", &["r2"], 0, true)];
        assert_eq!(machine_of(&boards, "r2", 0).as_deref(), Some("b"));
        assert_eq!(machine_of(&boards, "l1", 0), None);
        assert_eq!(dirs_of(&boards, "a"), vec!["proj".to_string()]);
        assert!(dirs_of(&boards, "zzz").is_empty());
    }

    #[test]
    fn agents_of_names_a_machines_agents_or_none_for_an_older_maya() {
        let mut a = board("a", "h", &[], 0, true);
        a.agents = Some(vec![crate::agents::claude()]);
        let b = board("b", "h", &[], 0, true);
        let boards = vec![a, b];
        assert_eq!(agents_of(&boards, "a").unwrap()[0].harness, crate::model::Harness::ClaudeCode);
        assert_eq!(agents_of(&boards, "b"), None);
        assert_eq!(agents_of(&boards, "zzz"), None);
    }

    #[test]
    fn commands_of_is_none_for_an_older_maya() {
        use crate::commands::{AgentCommands, CommandInfo, CommandSource};
        let list = vec![AgentCommands { harness: Harness::ClaudeCode, commands: vec![CommandInfo::new("compact", "Compact the chat", CommandSource::Builtin)] }];
        let mut newer = board("newer", "h", &[], 0, true);
        newer.commands = Some(list.clone());
        let older = board("older", "h", &[], 0, true);
        let boards = vec![newer, older];
        assert_eq!(commands_of(&boards, "newer"), Some(list));
        assert_eq!(commands_of(&boards, "older"), None, "an older Maya never sends its commands");
        assert_eq!(commands_of(&boards, "zzz"), None);
    }

    #[test]
    fn remembered_rows_put_this_machine_first_and_mark_an_away_assistant_waiting() {
        let was = |id: &str| crate::remembered::Remembered { agent: Harness::ClaudeCode, session_id: id.into(), dir: "/x".into(), name: id.into(), first_seen_ms: 1, last_seen_ms: 2, gone_at_ms: None, offered: true, offered_at_ms: None, error: None, native: false, config_dir: None };
        let mut laptop = board("laptop", "laptop", &[], 1, false);
        laptop.remembered = Some(vec![was("r1")]);
        let mut pi = board("pi", "pi", &[], 1, true);
        pi.remembered = Some(vec![was("p1")]);
        let older = board("old", "old", &[], 1, true);
        let rows = remembered(vec![was("l1")], &[laptop, pi, older]);
        let got: Vec<(Option<&str>, bool, &str)> = rows.iter().map(|r| (r.machine.as_deref(), r.waiting, r.entry.session_id.as_str())).collect();
        assert_eq!(got, [(None, false, "l1"), (Some("laptop"), true, "r1"), (Some("pi"), false, "p1")], "kept however old the board, for this run");
    }
}
