//! `maya-hook mcp`: an MCP server over stdio for My Work action items.
//!
//! JSON-RPC 2.0, one request per line, one reply line per request that has
//! an `id`. A write drops an operation in the inbox and waits a short while
//! for the running Maya's answer; the list is read from `actions.json`.
use maya_core::work::action::{validate, ActionItem, CloseHow, CreatedBy, Op, OpKind, Origin};
use maya_core::routine::inbox as routine_inbox;
use maya_core::routine::inbox::{Note, NoteKind};
use maya_core::work::{inbox, store};
use maya_core::model::Harness;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PROTOCOL: &str = "2025-06-18";
const QUEUED: &str = "Queued: Maya will apply it when she next runs.";
const LEAD: &str = "An action item is something the user has to do or decide, which you cannot do yourself. Do not use it as your own task list.";
const WEEK_MS: u64 = 7 * 86_400_000;

/// What the server needs from its surroundings.
pub struct McpEnv {
    pub claude_dir: PathBuf,
    pub ppid: u32,
    pub cwd: String,
    pub wait: Duration,
    /// Set when this server runs for a routine's run.
    pub routine: Option<RoutineEnv>,
}

/// The routine run this server belongs to.
#[derive(Debug, Clone)]
pub struct RoutineEnv {
    pub id: String,
    pub run: String,
    pub name: String,
    pub agent: Harness,
}

impl RoutineEnv {
    /// From `MAYA_ROUTINE`, `MAYA_RUN`, `MAYA_ROUTINE_NAME` and `MAYA_AGENT`; all four must be set.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Option<RoutineEnv> {
        let agent = serde_json::from_value(Value::String(get("MAYA_AGENT")?)).ok()?;
        let non_empty = |k: &str| get(k).filter(|v| !v.is_empty());
        Some(RoutineEnv { id: non_empty("MAYA_ROUTINE")?, run: non_empty("MAYA_RUN")?, name: non_empty("MAYA_ROUTINE_NAME")?, agent })
    }
}

/// Answers each line of `input` on `output` until `input` ends.
pub fn serve(input: impl BufRead, mut output: impl Write, env: &McpEnv) {
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = handle_line(&line, env) {
            if writeln!(output, "{reply}").and_then(|_| output.flush()).is_err() {
                break;
            }
        }
    }
}

fn handle_line(line: &str, env: &McpEnv) -> Option<Value> {
    let Ok(req) = serde_json::from_str::<Value>(line) else {
        return Some(error_reply(Value::Null, -32700, "parse error"));
    };
    // A request without an id is a notification: it gets no reply.
    let id = req.get("id").cloned()?;
    let Some(method) = req.get("method").and_then(Value::as_str) else {
        return Some(error_reply(id, -32600, "invalid request"));
    };
    let params = req.get("params").cloned().unwrap_or(Value::Null);
    Some(match dispatch(method, &params, env) {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err((code, msg)) => error_reply(id, code, &msg),
    })
}

fn error_reply(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn dispatch(method: &str, params: &Value, env: &McpEnv) -> Result<Value, (i32, String)> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "maya", "version": env!("CARGO_PKG_VERSION")},
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools(env)})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).ok_or((-32602, "tools/call needs a tool name".to_string()))?;
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if !TOOL_NAMES.contains(&name) {
                return Err((-32602, format!("unknown tool {name}")));
            }
            let (text, is_error) = match call_tool(name, &args, env)? {
                Ok(t) => (t, false),
                Err(e) => (e, true),
            };
            let mut result = json!({"content": [{"type": "text", "text": text}]});
            if is_error {
                result["isError"] = json!(true);
            }
            Ok(result)
        }
        other => Err((-32601, format!("method not found: {other}"))),
    }
}

const RUN_TOOLS: [&str; 3] = ["notify", "tell_maya", "ask_user"];
const TOOL_NAMES: [&str; 9] = ["add_action_item", "list_action_items", "update_action_item", "complete_action_item", "reopen_action_item", "delete_action_item", "notify", "tell_maya", "ask_user"];

fn tool(name: &str, what: &str, props: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": format!("{LEAD} {what}"),
        "inputSchema": {"type": "object", "properties": props, "required": required},
    })
}

/// A tool a routine run has, beside the action item ones.
fn run_tool(name: &str, what: &str, props: Value, required: &[&str]) -> Value {
    json!({"name": name, "description": what, "inputSchema": {"type": "object", "properties": props, "required": required}})
}

fn run_tools() -> Vec<Value> {
    vec![
        run_tool(
            "notify",
            "Tells the user something, as a notification on their machine. Use it for what they should see now.",
            json!({"title": {"type":"string","description":"A short heading, up to 100 characters."}, "body": {"type":"string","description":"What to say, up to 2000 characters."}}),
            &["title", "body"],
        ),
        run_tool(
            "tell_maya",
            "Leaves a note for Maya about this run. With urgent, the user is told at once.",
            json!({"text": {"type":"string","description":"The note, up to 2000 characters."}, "urgent": {"type":"boolean","description":"Tell the user at once."}}),
            &["text"],
        ),
        run_tool(
            "ask_user",
            "Asks the user a question you need answered. The answer starts a new run of this routine, so end this run after you ask.",
            json!({"question": {"type":"string","description":"The question, up to 2000 characters."}, "options": {"type":"array","items":{"type":"string"},"description":"Up to 6 answers to offer, each up to 60 characters."}}),
            &["question"],
        ),
    ]
}

fn tools(env: &McpEnv) -> Vec<Value> {
    let mut all = action_tools();
    if env.routine.is_some() {
        all.extend(run_tools());
    }
    all
}

fn action_tools() -> Vec<Value> {
    let title = json!({"type":"string","description":"What the user has to do, in 1 to 200 characters."});
    let detail = json!({"type":["string","null"],"description":"More about it, up to 4096 bytes. Null clears it."});
    let link = json!({"type":["string","null"],"description":"An http or https address to open. Null clears it."});
    let id = json!({"type":"string","description":"The id of the action item."});
    let due = json!({"type":["string","null"],"description":"Local date and time it is due, YYYY-MM-DDTHH:MM; null clears it (update)"});
    vec![
        tool("add_action_item", "Adds one to the user's My Work list.", json!({"title": title, "detail": detail, "link": link, "due": due}), &["title"]),
        tool(
            "list_action_items",
            "Lists the open ones; with include_closed, also the ones closed in the last 7 days.",
            json!({"include_closed": {"type":"boolean","description":"Also list items closed in the last 7 days."}}),
            &[],
        ),
        tool("update_action_item", "Changes the title, detail, link or due time of one.", json!({"id": id, "title": title, "detail": detail, "link": link, "due": due}), &["id"]),
        tool("complete_action_item", "Marks one as done.", json!({"id": id}), &["id"]),
        tool("reopen_action_item", "Opens a closed one again.", json!({"id": id}), &["id"]),
        tool("delete_action_item", "Removes one from the list.", json!({"id": id}), &["id"]),
    ]
}

/// An optional string argument: absent is `None`, null is `Some(None)`.
fn clearable(args: &Value, key: &str) -> Result<Option<Option<String>>, (i32, String)> {
    match args.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(s.clone()))),
        Some(_) => Err((-32602, format!("{key} must be a string"))),
    }
}

/// The `due` argument as ms: absent is `None`, null is `Some(None)`. The inner error
/// is a tool error: a time that cannot be read, or has already passed.
fn due_arg(args: &Value) -> Result<Result<Option<Option<u64>>, String>, (i32, String)> {
    Ok(match clearable(args, "due")? {
        None => Ok(None),
        Some(None) => Ok(Some(None)),
        Some(Some(text)) => maya_core::work::due::parse_local(&text).and_then(|ms| maya_core::work::due::check_future(ms, maya_core::now_ms()).map(|_| Some(Some(ms)))),
    })
}

fn required_string(args: &Value, key: &str) -> Result<String, (i32, String)> {
    args.get(key).and_then(Value::as_str).map(String::from).ok_or((-32602, format!("{key} is required and must be a string")))
}

/// The outer error is a protocol problem; the inner one a tool error.
fn call_tool(name: &str, args: &Value, env: &McpEnv) -> Result<Result<String, String>, (i32, String)> {
    if RUN_TOOLS.contains(&name) {
        return run_call(name, args, env);
    }
    let kind = match name {
        "list_action_items" => {
            let all = args.get("include_closed").and_then(Value::as_bool).unwrap_or(false);
            return Ok(list(env, all));
        }
        "add_action_item" => {
            let title = required_string(args, "title")?;
            let detail = clearable(args, "detail")?.flatten();
            let link = clearable(args, "link")?.flatten();
            if let Err(e) = validate(&title, detail.as_deref(), link.as_deref()) {
                return Ok(Err(e));
            }
            let due = match due_arg(args)? {
                Ok(d) => d.flatten(),
                Err(e) => return Ok(Err(e)),
            };
            OpKind::Add { title, detail, link, source: None, title_by: None, due }
        }
        "update_action_item" => {
            let item = required_string(args, "id")?;
            let title = match args.get("title") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                Some(_) => return Err((-32602, "title must be a string".into())),
            };
            let detail = clearable(args, "detail")?;
            let link = clearable(args, "link")?;
            let checked = validate(title.as_deref().unwrap_or("x"), detail.as_ref().and_then(|d| d.as_deref()), link.as_ref().and_then(|l| l.as_deref()));
            if let Err(e) = checked {
                return Ok(Err(e));
            }
            let due = match due_arg(args)? {
                Ok(d) => d,
                Err(e) => return Ok(Err(e)),
            };
            OpKind::Edit { item, title, detail, link, due }
        }
        "complete_action_item" => OpKind::Close { item: required_string(args, "id")?, how: CloseHow::Done },
        "delete_action_item" => OpKind::Close { item: required_string(args, "id")?, how: CloseHow::Deleted },
        _ => OpKind::Reopen { item: required_string(args, "id")? },
    };
    Ok(write(kind, env))
}

/// The run tools: each leaves a note in the routines inbox.
fn run_call(name: &str, args: &Value, env: &McpEnv) -> Result<Result<String, String>, (i32, String)> {
    let Some(routine) = &env.routine else { return Ok(Err("Only a routine run can use this tool.".into())) };
    // A text up to `max` characters; too long is a tool error the agent can fix.
    fn text(args: &Value, key: &str, max: usize) -> Result<Result<String, String>, (i32, String)> {
        let v = required_string(args, key)?;
        Ok(if v.trim().is_empty() {
            Err(format!("{key} may not be empty."))
        } else if v.chars().count() > max {
            Err(format!("{key} may be at most {max} characters."))
        } else {
            Ok(v)
        })
    }
    macro_rules! tri {
        ($e:expr) => {
            match $e? {
                Ok(v) => v,
                Err(e) => return Ok(Err(e)),
            }
        };
    }
    let (kind, reply) = match name {
        "notify" => (NoteKind::Notify { title: tri!(text(args, "title", 100)), body: tri!(text(args, "body", 2000)) }, "Sent."),
        "tell_maya" => {
            let urgent = args.get("urgent").and_then(Value::as_bool).unwrap_or(false);
            (NoteKind::TellMaya { text: tri!(text(args, "text", 2000)), urgent }, "Sent.")
        }
        _ => {
            let question = tri!(text(args, "question", 2000));
            let options = match args.get("options") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(a)) => {
                    let mut out = Vec::new();
                    for o in a {
                        let Some(o) = o.as_str() else { return Err((-32602, "options must be strings".into())) };
                        if o.trim().is_empty() || o.chars().count() > 60 {
                            return Ok(Err("An option must be 1 to 60 characters.".into()));
                        }
                        out.push(o.to_string());
                    }
                    if out.len() > 6 {
                        return Ok(Err("At most 6 options.".into()));
                    }
                    out
                }
                Some(_) => return Err((-32602, "options must be a list of strings".into())),
            };
            (NoteKind::AskUser { question, options }, "Asked. The user's answer starts a new run of this routine; end this run now.")
        }
    };
    let note = Note { id: maya_core::net::protocol::new_id(), at: maya_core::now_ms(), routine: routine.id.clone(), run: routine.run.clone(), kind };
    Ok(routine_inbox::write(&routine_inbox::dir(&env.claude_dir), &note).map(|_| reply.to_string()))
}

fn write(kind: OpKind, env: &McpEnv) -> Result<String, String> {
    // Under a routine, the item names it as its source.
    let by = match &env.routine {
        Some(r) => CreatedBy::Agent { harness: r.agent, label: Some(r.name.clone()) },
        None => CreatedBy::Agent { harness: Harness::Other, label: None },
    };
    let op = Op {
        id: maya_core::net::protocol::new_id(),
        at: maya_core::now_ms(),
        by,
        kind,
        origin: Some(Origin { pid: env.ppid, cwd: env.cwd.clone() }),
    };
    let dir = inbox::dir(&env.claude_dir);
    inbox::write_op(&dir, &op)?;
    let start = Instant::now();
    loop {
        if let Some(result) = inbox::read_result(&dir, &op.id) {
            return result.and_then(|item| serde_json::to_string(&item).map_err(|e| e.to_string()));
        }
        if start.elapsed() >= env.wait {
            return Ok(QUEUED.into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn list(env: &McpEnv, include_closed: bool) -> Result<String, String> {
    // Read only: setting a bad file aside is the app's to do, not a reader's.
    let file = store::read_only(&store::path(&env.claude_dir))?;
    let now = maya_core::now_ms();
    let items: Vec<&ActionItem> = file
        .items
        .iter()
        .filter(|i| match &i.closed {
            None => true,
            Some(c) => include_closed && now.saturating_sub(c.at) <= WEEK_MS,
        })
        .collect();
    let mut out = serde_json::to_value(&items).map_err(|e| e.to_string())?;
    // `due` is epoch ms; `dueText` is the local form the tools take, so an agent can read it and pass it back.
    for (v, i) in out.as_array_mut().into_iter().flatten().zip(&items) {
        if let Some(d) = i.due {
            v["dueText"] = Value::from(maya_core::work::due::local_text(d));
        }
    }
    serde_json::to_string(&out).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use maya_core::work::action::*;
    use maya_core::work::{inbox, store};
    use serde_json::{json, Value};

    fn env(dir: &std::path::Path, wait_ms: u64) -> McpEnv {
        McpEnv { claude_dir: dir.to_path_buf(), ppid: 42, cwd: "/work/x".into(), wait: Duration::from_millis(wait_ms), routine: None }
    }

    fn run_env(dir: &std::path::Path, wait_ms: u64) -> McpEnv {
        let mut e = env(dir, wait_ms);
        e.routine = Some(RoutineEnv { id: "r1".into(), run: "run1".into(), name: "Nightly check".into(), agent: Harness::Codex });
        e
    }

    fn notes(t: &std::path::Path) -> Vec<maya_core::routine::inbox::Note> {
        maya_core::routine::inbox::claim(&maya_core::routine::inbox::dir(t))
    }

    fn tool_names(e: &McpEnv) -> Vec<String> {
        let r = run(e, &[json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})]);
        r[0]["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn run_tools_are_listed_only_for_a_routine_run() {
        let t = tempfile::tempdir().unwrap();
        let outside = tool_names(&env(t.path(), 10));
        assert_eq!(outside.len(), 6);
        assert!(!outside.contains(&"notify".to_string()));
        let inside = tool_names(&run_env(t.path(), 10));
        assert_eq!(inside.len(), 9);
        for n in ["notify", "tell_maya", "ask_user"] {
            assert!(inside.contains(&n.to_string()), "{n}");
        }
    }

    #[test]
    fn the_routine_comes_from_four_variables_all_set() {
        let all = |k: &str| match k {
            "MAYA_ROUTINE" => Some("r1".to_string()),
            "MAYA_RUN" => Some("run1".to_string()),
            "MAYA_ROUTINE_NAME" => Some("Nightly".to_string()),
            "MAYA_AGENT" => Some("codex".to_string()),
            _ => None,
        };
        let r = RoutineEnv::from_env(all).unwrap();
        assert_eq!((r.id.as_str(), r.run.as_str(), r.name.as_str(), r.agent), ("r1", "run1", "Nightly", Harness::Codex));
        assert!(RoutineEnv::from_env(|k| if k == "MAYA_RUN" { None } else { all(k) }).is_none());
        assert!(RoutineEnv::from_env(|k| if k == "MAYA_ROUTINE_NAME" { Some(String::new()) } else { all(k) }).is_none());
    }

    #[test]
    fn notify_writes_a_note_for_the_run() {
        let t = tempfile::tempdir().unwrap();
        let r = run(&run_env(t.path(), 10), &[call(1, "notify", json!({"title":"Done","body":"All fine"})), call(2, "tell_maya", json!({"text":"hi","urgent":true})), call(3, "tell_maya", json!({"text":"quiet"}))]);
        assert_eq!(text(&r[0]), "Sent.");
        assert_eq!(text(&r[1]), "Sent.");
        let mut got = notes(t.path());
        got.sort_by(|a, b| a.at.cmp(&b.at));
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(|n| n.routine == "r1" && n.run == "run1" && n.at > 0));
        assert!(got.iter().any(|n| n.kind == NoteKind::Notify { title: "Done".into(), body: "All fine".into() }));
        assert!(got.iter().any(|n| n.kind == NoteKind::TellMaya { text: "hi".into(), urgent: true }));
        assert!(got.iter().any(|n| n.kind == NoteKind::TellMaya { text: "quiet".into(), urgent: false }));
    }

    #[test]
    fn ask_user_keeps_its_options() {
        let t = tempfile::tempdir().unwrap();
        let r = run(&run_env(t.path(), 10), &[call(1, "ask_user", json!({"question":"Deploy?","options":["yes","no"]}))]);
        assert_eq!(text(&r[0]), "Asked. The user's answer starts a new run of this routine; end this run now.");
        assert_eq!(notes(t.path())[0].kind, NoteKind::AskUser { question: "Deploy?".into(), options: vec!["yes".into(), "no".into()] });
        let long = "x".repeat(2001);
        let many: Vec<String> = (0..7).map(|i| i.to_string()).collect();
        let r = run(&run_env(t.path(), 10), &[
            call(1, "notify", json!({"title":"x".repeat(101),"body":"b"})),
            call(2, "notify", json!({"title":"t","body":long})),
            call(3, "ask_user", json!({"question":"q","options":many})),
            call(4, "ask_user", json!({"question":"q","options":["y".repeat(61)]})),
        ]);
        for reply in &r {
            assert_eq!(reply["result"]["isError"], true);
        }
        assert!(notes(t.path()).is_empty());
    }

    #[test]
    fn a_run_tool_outside_a_run_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let r = run(&env(t.path(), 10), &[call(1, "notify", json!({"title":"a","body":"b"}))]);
        assert_eq!(r[0]["result"]["isError"], true);
        assert_eq!(text(&r[0]), "Only a routine run can use this tool.");
        assert!(notes(t.path()).is_empty());
    }

    #[test]
    fn an_item_a_routine_adds_names_the_routine() {
        let t = tempfile::tempdir().unwrap();
        run(&run_env(t.path(), 20), &[call(1, "add_action_item", json!({"title":"Look at it"}))]);
        assert_eq!(only_op(t.path()).by, CreatedBy::Agent { harness: Harness::Codex, label: Some("Nightly check".into()) });
    }

    fn run(env: &McpEnv, lines: &[Value]) -> Vec<Value> {
        let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let mut out = Vec::new();
        serve(input.as_bytes(), &mut out, env);
        String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn call(id: u32, name: &str, args: Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})
    }

    fn text(reply: &Value) -> String {
        reply["result"]["content"][0]["text"].as_str().unwrap().to_string()
    }

    fn item(id: &str, title: &str, closed: Option<Closed>) -> ActionItem {
        ActionItem {
            id: id.into(),
            title: title.into(),
            detail: None,
            link: None,
            source: None,
            created_by: CreatedBy::You,
            title_by: CreatedBy::You,
            created_at: 1,
            updated_at: 1,
            closed,
            due: None,
        }
    }

    #[test]
    fn initialize_answers_with_the_protocol_and_tools_capability() {
        let t = tempfile::tempdir().unwrap();
        let r = run(&env(t.path(), 10), &[json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}})]);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0]["id"], 1);
        assert_eq!(r[0]["result"]["protocolVersion"], "2025-06-18");
        assert!(r[0]["result"]["capabilities"]["tools"].is_object());
        assert_eq!(r[0]["result"]["serverInfo"]["name"], "maya");
    }

    #[test]
    fn tools_list_names_six_tools() {
        let t = tempfile::tempdir().unwrap();
        let r = run(&env(t.path(), 10), &[json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})]);
        let tools = r[0]["result"]["tools"].as_array().unwrap();
        let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        names.sort();
        assert_eq!(
            names,
            ["add_action_item", "complete_action_item", "delete_action_item", "list_action_items", "reopen_action_item", "update_action_item"]
        );
        for t in tools {
            assert!(t["description"].as_str().unwrap().starts_with("An action item is something the user has to do or decide, which you cannot do yourself. Do not use it as your own task list."));
            assert_eq!(t["inputSchema"]["type"], "object");
        }
    }

    #[test]
    fn add_writes_an_op_and_returns_the_result() {
        let t = tempfile::tempdir().unwrap();
        let e = env(t.path(), 5000);
        let inbox_dir = inbox::dir(t.path());
        let helper_dir = inbox_dir.clone();
        let helper = std::thread::spawn(move || {
            for _ in 0..500 {
                if let Ok(rd) = std::fs::read_dir(&helper_dir) {
                    for f in rd.flatten() {
                        let p = f.path();
                        if p.extension().is_some_and(|x| x == "json") {
                            let op: Op = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
                            assert_eq!(op.origin, Some(Origin { pid: 42, cwd: "/work/x".into() }));
                            assert!(matches!(op.by, CreatedBy::Agent { .. }));
                            let it = item(&op.id, "Review the plan", None);
                            let body = json!({"ok":true,"item":it});
                            std::fs::write(helper_dir.join(format!("{}.result", op.id)), body.to_string()).unwrap();
                            return;
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let r = run(&e, &[call(1, "add_action_item", json!({"title":"Review the plan"}))]);
        helper.join().unwrap();
        assert!(r[0]["result"].get("isError").is_none());
        let v: Value = serde_json::from_str(&text(&r[0])).unwrap();
        assert_eq!(v["title"], "Review the plan");
    }

    #[test]
    fn add_with_no_result_says_queued() {
        let t = tempfile::tempdir().unwrap();
        let r = run(&env(t.path(), 50), &[call(1, "add_action_item", json!({"title":"Sign it"}))]);
        assert_eq!(text(&r[0]), "Queued: Maya will apply it when she next runs.");
        assert!(r[0]["result"].get("isError").is_none());
        assert_eq!(std::fs::read_dir(inbox::dir(t.path())).unwrap().count(), 1);
    }

    #[test]
    fn a_bad_add_is_a_tool_error_and_writes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let r = run(&env(t.path(), 50), &[call(1, "add_action_item", json!({"title":"  "})), call(2, "add_action_item", json!({"title":"x","link":"javascript:1"}))]);
        for reply in &r {
            assert_eq!(reply["result"]["isError"], true);
            assert!(!text(reply).is_empty());
        }
        assert!(!inbox::dir(t.path()).exists() || std::fs::read_dir(inbox::dir(t.path())).unwrap().count() == 0);
    }

    #[test]
    fn list_gives_a_due_time_as_local_text_an_agent_can_pass_back() {
        let t = tempfile::tempdir().unwrap();
        let due = maya_core::now_ms() + 86_400_000;
        let mut with = item("a", "has a due", None);
        with.due = Some(due);
        let file = WorkFile { version: 1, items: vec![with, item("b", "none", None)], applied: vec![], recent: vec![], mirrored: false };
        store::save(&store::path(t.path()), &file).unwrap();
        let r = run(&env(t.path(), 10), &[call(1, "list_action_items", json!({}))]);
        let items: Vec<Value> = serde_json::from_str(&text(&r[0])).unwrap();
        assert_eq!(items[0]["due"], due);
        let local = items[0]["dueText"].as_str().unwrap();
        assert_eq!(maya_core::work::due::parse_local(local), Ok(due - due % 60_000));
        assert!(items[1].get("dueText").is_none());
    }

    #[test]
    fn list_reads_the_file() {
        let t = tempfile::tempdir().unwrap();
        let e = env(t.path(), 10);
        let r = run(&e, &[call(1, "list_action_items", json!({}))]);
        assert_eq!(text(&r[0]), "[]");
        let now = maya_core::now_ms();
        let closed = |at| Some(Closed { how: CloseHow::Done, by: CreatedBy::You, at });
        let file = WorkFile {
            version: 1,
            items: vec![item("a", "open one", None), item("b", "closed now", closed(now)), item("c", "closed long ago", closed(now - 8 * 86_400_000))],
            applied: vec![],
            recent: vec![],
            mirrored: false,
        };
        store::save(&store::path(t.path()), &file).unwrap();
        let r = run(&e, &[call(1, "list_action_items", json!({})), call(2, "list_action_items", json!({"include_closed":true}))]);
        let open: Vec<Value> = serde_json::from_str(&text(&r[0])).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0]["id"], "a");
        let all: Vec<Value> = serde_json::from_str(&text(&r[1])).unwrap();
        let ids: Vec<&str> = all.iter().map(|v| v["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn a_corrupt_file_is_a_tool_error_and_left_as_it_is() {
        let t = tempfile::tempdir().unwrap();
        let p = store::path(t.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "not json {").unwrap();
        let r = run(&env(t.path(), 10), &[call(1, "list_action_items", json!({}))]);
        assert_eq!(r[0]["result"]["isError"], true);
        assert!(text(&r[0]).contains("actions.json"), "{}", text(&r[0]));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "not json {", "untouched");
        assert!(!p.with_file_name("actions.json.bad").exists());
    }

    #[test]
    fn notifications_get_no_reply() {
        let t = tempfile::tempdir().unwrap();
        let r = run(&env(t.path(), 10), &[json!({"jsonrpc":"2.0","method":"notifications/initialized"})]);
        assert!(r.is_empty());
    }

    #[test]
    fn an_unknown_method_is_a_jsonrpc_error() {
        let t = tempfile::tempdir().unwrap();
        let r = run(&env(t.path(), 10), &[json!({"jsonrpc":"2.0","id":7,"method":"nope"})]);
        assert_eq!(r[0]["error"]["code"], -32601);
        assert_eq!(r[0]["id"], 7);
    }

    #[test]
    fn a_line_that_is_not_json_is_a_parse_error() {
        let t = tempfile::tempdir().unwrap();
        let mut out = Vec::new();
        serve("not json\n".as_bytes(), &mut out, &env(t.path(), 10));
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["error"]["code"], -32700);
    }

    fn only_op(t: &std::path::Path) -> Op {
        let f = std::fs::read_dir(inbox::dir(t)).unwrap().next().unwrap().unwrap().path();
        serde_json::from_slice(&std::fs::read(f).unwrap()).unwrap()
    }

    #[test]
    fn add_action_item_carries_due() {
        let t = tempfile::tempdir().unwrap();
        run(&env(t.path(), 50), &[call(1, "add_action_item", json!({"title":"Call the bank","due":"2100-01-07T15:00"}))]);
        match only_op(t.path()).kind {
            OpKind::Add { due, .. } => assert_eq!(due, Some(maya_core::work::due::parse_local("2100-01-07T15:00").unwrap())),
            k => panic!("{k:?}"),
        }
    }

    #[test]
    fn add_action_item_refuses_a_past_due() {
        let t = tempfile::tempdir().unwrap();
        let r = run(&env(t.path(), 50), &[call(1, "add_action_item", json!({"title":"x","due":"2000-01-01T09:00"})), call(2, "add_action_item", json!({"title":"x","due":"Thursday"}))]);
        assert_eq!(r[0]["result"]["isError"], true);
        assert_eq!(text(&r[0]), "That time has already passed.");
        assert_eq!(text(&r[1]), "I couldn't read that time.");
        assert!(!inbox::dir(t.path()).exists() || std::fs::read_dir(inbox::dir(t.path())).unwrap().count() == 0);
    }

    #[test]
    fn update_action_item_sets_and_clears_due() {
        let t = tempfile::tempdir().unwrap();
        run(&env(t.path(), 20), &[call(1, "update_action_item", json!({"id":"a","due":"2100-01-07T15:00"}))]);
        assert!(matches!(only_op(t.path()).kind, OpKind::Edit { due: Some(Some(_)), .. }));
        let t = tempfile::tempdir().unwrap();
        run(&env(t.path(), 20), &[call(1, "update_action_item", json!({"id":"a","due":null}))]);
        assert!(matches!(only_op(t.path()).kind, OpKind::Edit { due: Some(None), .. }));
        let t = tempfile::tempdir().unwrap();
        let r = run(&env(t.path(), 20), &[call(1, "update_action_item", json!({"id":"a","due":"2000-01-01T09:00"}))]);
        assert_eq!(text(&r[0]), "That time has already passed.");
    }

    #[test]
    fn an_edit_with_a_null_detail_clears_it_and_a_missing_id_is_a_param_error() {
        let t = tempfile::tempdir().unwrap();
        let r = run(&env(t.path(), 50), &[call(1, "update_action_item", json!({"id":"abc","detail":null})), call(2, "complete_action_item", json!({}))]);
        assert_eq!(text(&r[0]), "Queued: Maya will apply it when she next runs.");
        let f = std::fs::read_dir(inbox::dir(t.path())).unwrap().next().unwrap().unwrap().path();
        let op: Op = serde_json::from_slice(&std::fs::read(f).unwrap()).unwrap();
        assert!(matches!(op.kind, OpKind::Edit { detail: Some(None), title: None, .. }));
        assert_eq!(r[1]["error"]["code"], -32602);
    }
}
