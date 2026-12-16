//! The saved record of her session, and whether to resume it or start fresh.

use std::path::Path;

use crate::custom_agent::CustomAgent;
use crate::model::Harness;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub agent: Harness,
    pub model: Option<String>,
    pub session_id: String,
    /// When her brain went dormant on this machine (epoch ms): it stopped
    /// because the machine became an assistant. None while she runs here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dormant_since: Option<u64>,
    /// The custom agent (its id) her session ran on; None for the built-in
    /// agent, as in a record from before custom agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Start {
    Resume(String),
    Fresh { reason: Option<String> },
}

pub fn load(path: &Path) -> Option<Record> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn save(path: &Path, r: &Record) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(r).map_err(|e| e.to_string())?;
    crate::config::write_private_atomic(path, &bytes)
}

/// Marks the record dormant from `now`, keeping an earlier mark. True when
/// it changed and must be saved.
pub fn mark_dormant(r: &mut Record, now: u64) -> bool {
    if r.dormant_since.is_some() {
        return false;
    }
    r.dormant_since = Some(now);
    true
}

/// Since when her brain has been dormant on an assistant: None when this
/// machine never ran one (no record); `now` for a record not marked yet.
pub fn dormant_since(saved: Option<&Record>, now: u64) -> Option<u64> {
    saved.map(|r| r.dormant_since.unwrap_or(now))
}

/// Resume the saved session, or start fresh: `agent` (on `custom`, the
/// custom agent about to start, if any) and `model` are what starts now.
pub fn decide(saved: Option<&Record>, agent: Harness, custom: Option<&CustomAgent>, model: Option<&str>) -> Start {
    let Some(r) = saved else {
        return Start::Fresh { reason: None };
    };
    // Another custom agent of the same kind may keep its sessions in
    // another config folder: no resume across one.
    if r.agent != agent || r.custom.as_deref() != custom.map(|c| c.id.as_str()) {
        let label = custom.map_or_else(|| crate::launch::label(agent).to_string(), CustomAgent::label);
        return Start::Fresh { reason: Some(format!("You switched my brain to {label}, so I've started fresh.")) };
    }
    // Claude Code applies `--model` on `--resume`; the others cannot.
    if r.model.as_deref() != model && agent != Harness::ClaudeCode {
        return Start::Fresh { reason: Some("You changed my brain's model, so I've started fresh.".into()) };
    }
    Start::Resume(r.session_id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_agent_starts_fresh_and_says_why() {
        let r = Record { agent: Harness::ClaudeCode, model: None, session_id: "u".into(), dormant_since: None, custom: None };
        assert!(matches!(decide(Some(&r), Harness::ClaudeCode, None, None), Start::Resume(id) if id == "u"));
        assert!(matches!(decide(Some(&r), Harness::Grok, None, None), Start::Fresh { reason: Some(_) }));
        assert!(matches!(decide(None, Harness::ClaudeCode, None, None), Start::Fresh { reason: None }));
    }
    #[test]
    fn the_reason_names_the_new_agent() {
        let r = Record { agent: Harness::ClaudeCode, model: None, session_id: "u".into(), dormant_since: None, custom: None };
        assert_eq!(decide(Some(&r), Harness::Grok, None, None), Start::Fresh { reason: Some("You switched my brain to Grok Build, so I've started fresh.".into()) });
    }
    #[test]
    fn a_new_model_resumes_on_claude_and_starts_fresh_elsewhere() {
        let c = Record { agent: Harness::ClaudeCode, model: Some("opus".into()), session_id: "u".into(), dormant_since: None, custom: None };
        assert_eq!(decide(Some(&c), Harness::ClaudeCode, None, Some("sonnet")), Start::Resume("u".into()));
        let x = Record { agent: Harness::Codex, model: None, session_id: "v".into(), dormant_since: None, custom: None };
        assert!(matches!(decide(Some(&x), Harness::Codex, None, Some("gpt")), Start::Fresh { reason: Some(r) } if r.contains("model")));
        assert_eq!(decide(Some(&x), Harness::Codex, None, None), Start::Resume("v".into()));
    }
    #[test]
    fn a_record_round_trips_dormant_since_and_an_old_record_has_none() {
        let r = Record { agent: Harness::ClaudeCode, model: None, session_id: "u".into(), dormant_since: Some(42), custom: None };
        let s = serde_json::to_string(&r).unwrap();
        assert!(s.contains(r#""dormantSince":42"#), "{s}");
        assert_eq!(serde_json::from_str::<Record>(&s).unwrap(), r);
        let old: Record = serde_json::from_str(r#"{"agent":"claude-code","model":null,"sessionId":"u"}"#).unwrap();
        assert_eq!(old.dormant_since, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("dormantSince"), "awake, no field");
    }

    #[test]
    fn switching_between_custom_agents_starts_fresh_and_names_the_new_one() {
        let agent = |id: &str, command: &str| CustomAgent { id: id.into(), command: command.into(), kind: Harness::ClaudeCode, config_dir: None };
        let (max, personal) = (agent("agent-1", "claude-max"), agent("agent-2", "claude-personal"));
        let built_in = Record { agent: Harness::ClaudeCode, model: None, session_id: "u".into(), dormant_since: None, custom: None };
        assert_eq!(decide(Some(&built_in), Harness::ClaudeCode, Some(&max), None), Start::Fresh { reason: Some("You switched my brain to claude-max · Claude Code, so I've started fresh.".into()) });
        let on_max = Record { custom: Some("agent-1".into()), ..built_in.clone() };
        assert_eq!(decide(Some(&on_max), Harness::ClaudeCode, Some(&max), None), Start::Resume("u".into()));
        assert_eq!(decide(Some(&on_max), Harness::ClaudeCode, Some(&personal), None), Start::Fresh { reason: Some("You switched my brain to claude-personal · Claude Code, so I've started fresh.".into()) });
        assert_eq!(decide(Some(&on_max), Harness::ClaudeCode, None, None), Start::Fresh { reason: Some("You switched my brain to Claude Code, so I've started fresh.".into()) });
        let old: Record = serde_json::from_str(r#"{"agent":"claude-code","model":null,"sessionId":"u"}"#).unwrap();
        assert_eq!(old.custom, None);
        assert_eq!(decide(Some(&old), Harness::ClaudeCode, None, None), Start::Resume("u".into()), "an old record is the built-in agent's");
        assert!(!serde_json::to_string(&built_in).unwrap().contains("custom"), "built-in, no field");
        assert!(serde_json::to_string(&on_max).unwrap().contains(r#""custom":"agent-1""#));
    }

    #[test]
    fn going_dormant_marks_the_record_once_and_keeps_the_first_time() {
        let mut r = Record { agent: Harness::ClaudeCode, model: None, session_id: "u".into(), dormant_since: None, custom: None };
        assert!(mark_dormant(&mut r, 10));
        assert_eq!(r.dormant_since, Some(10));
        assert!(!mark_dormant(&mut r, 20), "already dormant: nothing to save");
        assert_eq!(r.dormant_since, Some(10));
    }

    #[test]
    fn dormant_since_is_none_without_a_record_and_now_for_an_unmarked_one() {
        assert_eq!(dormant_since(None, 99), None, "never ran a brain");
        let r = Record { agent: Harness::ClaudeCode, model: None, session_id: "u".into(), dormant_since: None, custom: None };
        assert_eq!(dormant_since(Some(&r), 99), Some(99));
        let d = Record { dormant_since: Some(5), ..r };
        assert_eq!(dormant_since(Some(&d), 99), Some(5));
    }

    #[test]
    fn a_record_round_trips_and_a_bad_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("brain").join("record.json");
        assert!(load(&p).is_none());
        let r = Record { agent: Harness::Codex, model: Some("m".into()), session_id: "s".into(), dormant_since: None, custom: None };
        save(&p, &r).unwrap();
        assert_eq!(load(&p), Some(r.clone()));
        let r2 = Record { session_id: "t".into(), ..r };
        save(&p, &r2).unwrap();
        assert_eq!(load(&p), Some(r2));
        std::fs::write(&p, "{nope").unwrap();
        assert!(load(&p).is_none());
    }
}
