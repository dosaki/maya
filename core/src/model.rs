use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Awaiting,
    Working,
    Completed,
    Idle,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AwaitKind {
    Question,
    Plan,
    Permission,
    /// A question asked in prose at the end of a turn, with no picker in the terminal.
    Text,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub question: String,
    #[serde(default)]
    pub header: String,
    #[serde(default)]
    pub options: Vec<Choice>,
    #[serde(default)]
    pub multi_select: bool,
    /// The terminal's row for answering in your own words, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<OwnRow>,
    /// The terminal's row for setting the question aside ("Chat about this").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_row: Option<usize>,
}

/// A row of a question's menu that takes typed text instead of a choice.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct OwnRow {
    pub label: String,
    pub row: usize,
}

/// Reads `input["questions"]` from an AskUserQuestion tool input. Anything
/// missing or malformed yields an empty list rather than an error. All or
/// nothing: a partial list would shift indices away from the terminal's picker.
pub fn parse_questions(input: &serde_json::Value) -> Vec<Question> {
    input
        .get("questions")
        .and_then(|q| q.as_array())
        .map(|arr| arr.iter().map(|q| serde_json::from_value::<Question>(q.clone())).collect::<Result<Vec<_>, _>>().unwrap_or_default())
        .unwrap_or_default()
}

/// The agent runner a session belongs to. A new harness adds a variant here
/// and its own reader module. `Other` is what an unknown wire name decodes
/// to, so a board from a newer Maya still reads; it has no binary, no
/// listing and no controls.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Harness {
    ClaudeCode,
    Codex,
    Antigravity,
    Grok,
    Kiro,
    #[serde(rename = "opencode")]
    OpenCode,
    #[serde(other)]
    Other,
}

/// A new session runs Claude Code unless the caller picks another agent.
impl Default for Harness {
    fn default() -> Self {
        Harness::ClaudeCode
    }
}

/// The pull request for a session directory's current branch.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    /// "open", "draft", "merged" or "closed".
    pub state: String,
    /// GitHub or GitLab; a card from an older Maya has none and is GitHub.
    #[serde(default)]
    pub forge: crate::config::GitProvider,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Awaiting {
    pub kind: AwaitKind,
    pub detail: String,
    /// The questions being asked, with their options; empty unless `kind` is `Question`.
    #[serde(default)]
    pub questions: Vec<Question>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub session_id: String,
    pub pid: i32,
    pub name: String,
    pub cwd: String,
    pub state: State,
    /// Epoch millis when the session entered `state`.
    pub state_since: u64,
    /// Last assistant text, trimmed to 200 chars.
    pub snippet: String,
    pub awaiting: Option<Awaiting>,
    /// True when the session has an inbox socket the app can post replies to.
    pub has_inbox: bool,
    pub harness: Harness,
    /// The PR for the directory's branch, once the background lookup has run.
    pub pr: Option<PullRequest>,
    /// Context window usage after the last assistant turn.
    pub context: Option<crate::context::ContextUsage>,
    /// The assistant machine this card came from; None for a local session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// That machine's IP address as the main sees it; None for a local session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_address: Option<String>,
    /// That machine's platform as it reported it (`macos`, `linux`,
    /// `windows`); None for a local session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_platform: Option<String>,
    /// The assistant's terminal name for this session (a tmux session), if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// True when the machine has not reported for a while or is disconnected.
    #[serde(default)]
    pub stale: bool,
    /// The model the session runs on, when its agent says (OpenCode's
    /// `provider/model`): the modal offers that model's own efforts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The branch checked out in `cwd`, from the same lookup as `pr`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Maya's own resident session: shown on the board only in debug mode,
    /// never counted, announced or mirrored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub brain: bool,
    /// Running in a terminal Maya hosts herself (Native), not in one of the
    /// user's terminal apps.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub native: bool,
    /// True when the card is Working only because a background shell the
    /// turn started still runs: there is no turn to stop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shell: bool,
    /// Tokens and cost the session has used so far, when its agent reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::usage::SessionUsage>,
    /// The account's usage limits as last read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<crate::usage::AccountLimits>,
    /// The line the agent's own status line shows, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_line: Option<String>,
    /// This card's live terminal can be opened from the Maya showing it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live: bool,
    /// How long the session's transcript is, in bytes, when Maya reads one:
    /// the open window reads the history again only once it moved. Not a
    /// change the window needs to be sent on its own (see `last_sent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_size: Option<u64>,
    /// The config folder of the custom Claude agent the session runs on;
    /// `None` for `~/.claude`. The path is normalised by component (no trailing
    /// slash), so compare folders by component, not by string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
}

#[cfg(test)]
impl Card {
    /// A local Claude Code card with every field empty, for tests.
    pub fn test_default() -> Card {
        Card {
            session_id: String::new(),
            pid: 0,
            name: String::new(),
            cwd: String::new(),
            state: State::Idle,
            state_since: 0,
            snippet: String::new(),
            awaiting: None,
            has_inbox: false,
            harness: Harness::ClaudeCode,
            pr: None,
            context: None,
            machine: None,
            machine_address: None,
            machine_platform: None,
            terminal: None,
            stale: false,
            model: None,
            branch: None,
            brain: false,
            native: false,
            shell: false,
            usage: None,
            limits: None,
            status_line: None,
            live: false,
            transcript_size: None,
            config_dir: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_without_own_or_chat_rows_round_trips_unchanged() {
        let q: Question = serde_json::from_str(r#"{"question":"Q","header":"H","options":[],"multiSelect":false}"#).unwrap();
        assert_eq!((q.own.clone(), q.chat_row), (None, None));
        let json = serde_json::to_value(&q).unwrap();
        assert!(json.get("own").is_none() && json.get("chatRow").is_none());
        let with = Question { own: Some(OwnRow { label: "Type something".into(), row: 2 }), chat_row: Some(3), ..q };
        let json = serde_json::to_value(&with).unwrap();
        assert_eq!((json["own"]["row"].as_u64(), json["chatRow"].as_u64()), (Some(2), Some(3)));
    }

    #[test]
    fn a_pull_request_from_an_older_maya_is_a_github_one() {
        let pr: PullRequest = serde_json::from_str(r#"{"number":7,"url":"https://github.com/o/r/pull/7","state":"open"}"#).unwrap();
        assert_eq!(pr.forge, crate::config::GitProvider::Github);
        let json = serde_json::to_value(PullRequest { forge: crate::config::GitProvider::Gitlab, ..pr }).unwrap();
        assert_eq!(json["forge"], "gitlab");
    }

    #[test]
    fn a_brain_flag_is_omitted_when_false_and_read_back_when_true() {
        let mut c: Card = serde_json::from_value(serde_json::json!({
            "sessionId": "s", "pid": 1, "name": "n", "cwd": "/x", "state": "idle", "stateSince": 0,
            "snippet": "", "awaiting": null, "hasInbox": false, "harness": "claude-code", "pr": null, "context": null
        }))
        .unwrap();
        assert!(!serde_json::to_string(&c).unwrap().contains("\"brain\""));
        c.brain = true;
        let back: Card = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert!(back.brain);
    }

    #[test]
    fn a_native_flag_is_omitted_when_false_and_read_back_when_true() {
        let mut c: Card = serde_json::from_value(serde_json::json!({
            "sessionId": "s", "pid": 1, "name": "n", "cwd": "/x", "state": "idle", "stateSince": 0,
            "snippet": "", "awaiting": null, "hasInbox": false, "harness": "claude-code", "pr": null, "context": null
        }))
        .unwrap();
        assert!(!serde_json::to_string(&c).unwrap().contains("\"native\""));
        c.native = true;
        let back: Card = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert!(back.native);
    }

    #[test]
    fn opencode_has_a_wire_name() {
        assert_eq!(serde_json::to_string(&Harness::OpenCode).unwrap(), "\"opencode\"");
        assert_eq!(serde_json::from_str::<Harness>("\"opencode\"").unwrap(), Harness::OpenCode);
    }

    #[test]
    fn kiro_and_unknown_harnesses_have_wire_names() {
        assert_eq!(serde_json::to_string(&Harness::Kiro).unwrap(), "\"kiro\"");
        assert_eq!(serde_json::from_str::<Harness>("\"kiro\"").unwrap(), Harness::Kiro);
        // A harness this build has never heard of decodes to Other instead of failing the whole board.
        assert_eq!(serde_json::from_str::<Harness>("\"future-agent\"").unwrap(), Harness::Other);
        assert_eq!(serde_json::to_string(&Harness::Other).unwrap(), "\"other\"");
    }

    #[test]
    fn parses_questions_from_tool_input_tolerantly() {
        let v = serde_json::json!({"questions": [
            {"question": "Size?", "header": "Size", "options": [{"label": "S", "description": "small"}, {"label": "L"}]},
            {"question": "Toppings?", "header": "Top", "multiSelect": true, "options": [{"label": "A", "description": "a"}]}
        ]});
        let q = parse_questions(&v);
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].options[1], Choice { label: "L".into(), description: "".into() });
        assert!(!q[0].multi_select);
        assert!(q[1].multi_select);
        assert!(parse_questions(&serde_json::json!({})).is_empty());
        assert!(parse_questions(&serde_json::json!({"questions": "nope"})).is_empty());
        // One bad element must not shift the indices of the others: all or nothing.
        let mixed = serde_json::json!({"questions": [{"header": "no question field"}, {"question": "ok?", "options": []}]});
        assert!(parse_questions(&mixed).is_empty());
        let json = serde_json::to_value(&q[1]).unwrap();
        assert_eq!(json["multiSelect"], true);
    }

    #[test]
    fn card_serialises_camel_case_and_lowercase_enums() {
        let card = Card {
            session_id: "s1".into(),
            pid: 42,
            name: "eye-3b".into(),
            cwd: "/Users/x/dev/eye".into(),
            state: State::Awaiting,
            state_since: 1000,
            snippet: "hi".into(),
            awaiting: Some(Awaiting { kind: AwaitKind::Permission, detail: "Bash: rm -rf".into(), questions: vec![] }),
            has_inbox: false,
            harness: Harness::ClaudeCode,
            pr: Some(PullRequest { number: 781, url: "https://github.com/o/r/pull/781".into(), state: "merged".into(), forge: Default::default() }),
            context: Some(crate::context::ContextUsage { used: 124_000, window: 200_000, percent: 62 }),
            machine: None,
            machine_address: None, machine_platform: None,
            terminal: None,
            stale: false, model: None, branch: None, brain: false, native: false, shell: false, usage: None, limits: None, status_line: None, live: false, transcript_size: None, config_dir: None
        };
        let json = serde_json::to_value(&card).unwrap();
        assert_eq!(json["context"]["percent"], 62);
        assert_eq!(json["context"]["window"], 200_000);
        assert_eq!(json["harness"], "claude-code");
        assert_eq!(json["pr"]["number"], 781);
        assert_eq!(json["pr"]["state"], "merged");
        assert_eq!(json["sessionId"], "s1");
        assert_eq!(json["stateSince"], 1000);
        assert_eq!(json["state"], "awaiting");
        assert_eq!(json["awaiting"]["kind"], "permission");
        assert_eq!(serde_json::to_value(AwaitKind::Text).unwrap(), "text");
    }

    #[test]
    fn a_card_carries_its_branch_and_an_older_cards_has_none() {
        let older = serde_json::json!({"sessionId": "s1", "pid": 1, "name": "n", "cwd": "/x", "state": "idle", "stateSince": 0, "snippet": "", "awaiting": null, "hasInbox": false, "harness": "claude-code", "pr": null, "context": null});
        let card: Card = serde_json::from_value(older).unwrap();
        assert_eq!(card.branch, None);
        let with = Card { branch: Some("feat/x".into()), ..card };
        assert_eq!(serde_json::to_value(&with).unwrap()["branch"], "feat/x");
        assert!(serde_json::to_value(Card { branch: None, ..with }).unwrap().get("branch").is_none(), "left out when unknown");
    }

    #[test]
    fn a_card_without_usage_fields_deserializes_with_none_and_serializes_none_of_them() {
        let older = serde_json::json!({"sessionId": "s1", "pid": 1, "name": "n", "cwd": "/x", "state": "idle", "stateSince": 0, "snippet": "", "awaiting": null, "hasInbox": false, "harness": "claude-code", "pr": null, "context": null});
        let card: Card = serde_json::from_value(older).unwrap();
        assert_eq!(card.usage, None);
        assert_eq!(card.limits, None);
        assert_eq!(card.status_line, None);
        let json = serde_json::to_value(&card).unwrap();
        assert!(json.get("usage").is_none());
        assert!(json.get("limits").is_none());
        assert!(json.get("statusLine").is_none());
    }
}
