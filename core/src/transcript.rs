use crate::diff::DiffLine;
use crate::model::{parse_questions, AwaitKind, Question};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const TAIL_BYTES: u64 = 262_144;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenQuestion {
    pub kind: AwaitKind,
    pub detail: String,
    pub questions: Vec<Question>,
}

/// The last finished turn: an assistant message that stopped with `end_turn`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnEnd {
    /// When the message was written, in ms since the epoch.
    pub at_ms: u64,
    /// The last text the assistant had said by then.
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptTail {
    pub last_assistant_text: Option<String>,
    pub open_question: Option<OpenQuestion>,
    /// Context in use after the last real assistant message: input plus
    /// cache-read plus cache-creation tokens. None before the first turn.
    pub context_tokens: Option<u64>,
    /// Model id of that message, e.g. `claude-opus-5[1m]`.
    pub model: Option<String>,
    /// The last finished turn, unless a prompt has been typed since.
    pub turn_end: Option<TurnEnd>,
}

/// The last `max_bytes` of `path` as text, with the first (possibly partial)
/// line dropped when the read did not start at offset zero. None when the
/// file cannot be read.
pub(crate) fn tail_text(path: &Path, max_bytes: u64) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let start = meta.len().saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if start > 0 {
        let i = text.find('\n')?;
        Some(text[i + 1..].to_string())
    } else {
        Some(text)
    }
}

/// Reads at most `max_bytes` from the end of `path` and parses it.
pub fn read_tail(path: &Path, max_bytes: u64) -> TranscriptTail {
    tail_text(path, max_bytes).map(|t| parse_tail(&t)).unwrap_or_default()
}

/// Like `read_tail` over `TAIL_BYTES`, but widens the window while it holds no
/// assistant record at all, so a long run of records written after the last
/// message (idle compaction) does not hide it. A turn of tool calls stops it.
pub fn read_last_turn(path: &Path) -> TranscriptTail {
    let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut window = TAIL_BYTES;
    loop {
        let (tail, assistant) = tail_text(path, window).map(|t| parse_window(&t)).unwrap_or_default();
        if assistant || window >= len || window >= TURNS_SCAN_MAX_BYTES {
            return tail;
        }
        window = (window * 2).min(TURNS_SCAN_MAX_BYTES);
    }
}

pub const TURNS_TAIL_BYTES: u64 = 1_048_576;
/// A transcript line longer than this (an image result, a huge paste) is
/// skipped whole when reading the history, unless emptying its long
/// `"data"` strings brings it within this.
pub const TURNS_LINE_MAX_BYTES: usize = 262_144;
/// The history reads at most this many bytes from the end of the file.
pub const TURNS_SCAN_MAX_BYTES: u64 = 8 * 1_048_576;
const TURNS_CHUNK_BYTES: u64 = 1_048_576;
/// A line longer than this is skipped without being held in memory.
pub const TURNS_LINE_CEILING_BYTES: usize = 16 * 1_048_576;

/// A `"data"` string longer than this is emptied before a long line's
/// length is checked: base64 image payloads sit under `source.data`.
const DATA_STRIP_MIN: usize = 1024;

/// `line` with every `"data":"…"` string over `DATA_STRIP_MIN` bytes
/// emptied, found by scanning bytes, not by parsing. Inside a JSON string
/// a quote is escaped, so `"data":"` can only be a key and its value.
fn strip_long_data(line: &[u8]) -> Vec<u8> {
    const KEY: &[u8] = b"\"data\":\"";
    let mut out = Vec::with_capacity(line.len().min(4096));
    let mut i = 0;
    while let Some(at) = line[i..].windows(KEY.len()).position(|w| w == KEY) {
        let start = i + at + KEY.len();
        let mut end = start;
        while end < line.len() && line[end] != b'"' {
            end += if line[end] == b'\\' { 2 } else { 1 };
        }
        let end = end.min(line.len());
        out.extend_from_slice(&line[i..start]);
        if end - start <= DATA_STRIP_MIN {
            out.extend_from_slice(&line[start..end]);
        }
        i = end;
    }
    out.extend_from_slice(&line[i..]);
    out
}

/// The newest whole lines of `path` that total `keep_bytes`, oldest first and
/// joined with `\n`. A line longer than `line_max` has its long `"data"`
/// strings (image payloads) emptied and is kept when that brings it within
/// `line_max`; otherwise it is skipped and costs nothing. Reads at most
/// `scan_max` bytes from the end; the partial line at the start of the
/// scanned region is dropped. None when the file cannot be read.
pub(crate) fn tail_lines(path: &Path, keep_bytes: u64, line_max: usize, scan_max: u64) -> Option<String> {
    tail_lines_chunked(path, keep_bytes, line_max, scan_max, TURNS_CHUNK_BYTES, TURNS_LINE_CEILING_BYTES)
}

/// `tail_lines`, reading `chunk` bytes at a time. A line is held whole
/// until its start is read, so it can be stripped, unless it grows past
/// `ceiling`: then it is skipped without holding the rest of it.
fn tail_lines_chunked(path: &Path, keep_bytes: u64, line_max: usize, scan_max: u64, chunk: u64, ceiling: usize) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let floor = len.saturating_sub(scan_max);
    let mut pos = len;
    // The front of the line whose start is still unread (newest side).
    let mut carry: Vec<u8> = Vec::new();
    // The line being skipped as past the ceiling; its start is still unread.
    let mut skipping = false;
    let mut kept: Vec<Vec<u8>> = Vec::new();
    let mut kept_bytes = 0u64;
    let take = |line: &[u8], kept: &mut Vec<Vec<u8>>, kept_bytes: &mut u64| {
        if line.is_empty() {
            return;
        }
        let line = if line.len() > line_max { strip_long_data(line) } else { line.to_vec() };
        if line.len() <= line_max {
            *kept_bytes += line.len() as u64 + 1;
            kept.push(line);
        }
    };
    while pos > floor && kept_bytes < keep_bytes {
        let start = pos.saturating_sub(chunk).max(floor);
        let mut buf = vec![0u8; (pos - start) as usize];
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut buf).ok()?;
        pos = start;
        if !skipping {
            buf.extend_from_slice(&carry);
        }
        carry.clear();
        let segs: Vec<&[u8]> = buf.split(|b| *b == b'\n').collect();
        let n = segs.len();
        if skipping && n == 1 {
            continue;
        }
        // The last segment starts a line that began after the newline; when
        // that line is being skipped, drop it.
        let end = if skipping { n - 1 } else { n };
        skipping = false;
        for line in segs[1..end].iter().rev() {
            take(line, &mut kept, &mut kept_bytes);
        }
        let first = segs[0];
        if pos == 0 {
            take(first, &mut kept, &mut kept_bytes);
        } else if first.len() > ceiling {
            skipping = true;
        } else {
            carry.extend_from_slice(first);
        }
    }
    kept.reverse();
    let mut out = Vec::new();
    for (i, line) in kept.iter().enumerate() {
        if i > 0 {
            out.push(b'\n');
        }
        out.extend_from_slice(line);
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnKind {
    User,
    Assistant,
    Tool,
    /// A message posted into the session's inbox (by Maya or another session).
    Peer,
    /// Something Claude Code noted in the conversation: a compaction or an interrupt.
    Notice,
}

const PEER_PREFIX: &str = "Another Claude session sent a message:";
const PEER_SUFFIX_MARK: &str = "\n\nThis came from another Claude session";

/// Strips Claude Code's peer-message framing, returning the inner message.
fn unwrap_peer_message(text: &str) -> Option<String> {
    let rest = text.strip_prefix(PEER_PREFIX)?.trim_start_matches('\n');
    let body = match rest.find(PEER_SUFFIX_MARK) {
        Some(i) => &rest[..i],
        None => rest,
    };
    Some(body.trim().to_string())
}

/// Claude Code's line when the user pressed Esc, sometimes with " for tool use".
const INTERRUPTED: &str = "[Request interrupted by user";

/// The user's text without Claude Code's `<pasted_content …>` wrappers.
fn strip_paste_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("<pasted_content") {
        out.push_str(&rest[..i]);
        match rest[i..].find('>') {
            Some(j) => rest = &rest[i + j + 1..],
            None => {
                rest = &rest[i..];
                break;
            }
        }
    }
    out.push_str(rest);
    out.replace("</pasted_content>", "").trim().to_string()
}

/// Most lines of a tool's output, or of an edit's diff, a turn keeps.
pub const TOOL_OUTPUT_LINES: usize = 200;
/// Most of those lines a history reply to another machine carries.
pub const REMOTE_OUTPUT_LINES: usize = 40;
/// Most characters of one output or diff line a turn keeps.
pub const TOOL_LINE_MAX_CHARS: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(into = "WireTurn", from = "WireTurn")]
pub struct Turn {
    pub kind: TurnKind,
    pub text: String,
    /// A tool call's result text, at most `TOOL_OUTPUT_LINES` lines.
    pub output: Option<String>,
    /// Lines in the whole result before any cap; 0 without output.
    pub output_lines: u32,
    /// The tool call failed.
    pub is_error: bool,
    /// An edit's lines, at most `TOOL_OUTPUT_LINES`.
    pub diff: Option<Vec<DiffLine>>,
    /// Lines the whole edit adds and removes.
    pub added: u32,
    pub removed: u32,
}

impl Turn {
    /// A turn with no tool details.
    pub fn new(kind: TurnKind, text: String) -> Turn {
        Turn { kind, text, output: None, output_lines: 0, is_error: false, diff: None, added: 0, removed: 0 }
    }

    /// The result text: its first `TOOL_OUTPUT_LINES` lines and the whole
    /// count. A blank result is none.
    pub fn set_output(&mut self, text: &str) {
        let (kept, total) = cap_lines(text, TOOL_OUTPUT_LINES);
        self.output_lines = if kept.is_empty() { 0 } else { total };
        self.output = (!kept.is_empty()).then_some(kept);
    }

    /// The edit's diff: every line counted, the first `TOOL_OUTPUT_LINES`
    /// kept, each clipped to `TOOL_LINE_MAX_CHARS`.
    pub fn set_diff(&mut self, mut diff: Vec<DiffLine>) {
        (self.added, self.removed) = crate::diff::counts(&diff);
        diff.truncate(TOOL_OUTPUT_LINES);
        for d in &mut diff {
            if let Some(clipped) = clip_line(&d.text) {
                d.text = clipped;
            }
        }
        self.diff = Some(diff);
    }
}

/// `line` cut to `TOOL_LINE_MAX_CHARS` characters and `…`, or None when it
/// is within them.
fn clip_line(line: &str) -> Option<String> {
    let (at, _) = line.char_indices().nth(TOOL_LINE_MAX_CHARS)?;
    Some(format!("{}…", &line[..at]))
}

/// The first `max` lines of `text` (trailing blank space dropped), each
/// clipped to `TOOL_LINE_MAX_CHARS`, and how many lines it had in all.
pub fn cap_lines(text: &str, max: usize) -> (String, u32) {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let kept: Vec<std::borrow::Cow<str>> = lines[..lines.len().min(max)].iter().map(|l| clip_line(l).map_or((*l).into(), Into::into)).collect();
    (kept.join("\n"), lines.len() as u32)
}

/// Turns as a history reply to another machine carries them: output and
/// diffs cut to `REMOTE_OUTPUT_LINES` lines, the whole output's line count
/// and the edit's counts kept so the page can say what was left out.
pub fn for_remote(turns: Vec<Turn>) -> Vec<Turn> {
    turns
        .into_iter()
        .map(|mut t| {
            if let Some(out) = t.output.take() {
                let (kept, total) = cap_lines(&out, REMOTE_OUTPUT_LINES);
                t.output_lines = t.output_lines.max(total);
                t.output = Some(kept);
            }
            if let Some(d) = t.diff.as_mut() {
                d.truncate(REMOTE_OUTPUT_LINES);
            }
            t
        })
        .collect()
}

/// A turn as it travels to the page and to other Mayas. A notice goes as a
/// tool line marked `notice`, so a Maya from before notices (0.14) still
/// reads the history and shows it as a plain line. The tool details are left
/// out when empty; an older Maya ignores them and an older one's turns
/// arrive without them.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireTurn {
    kind: TurnKind,
    text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    notice: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    output_lines: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_error: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diff: Option<Vec<DiffLine>>,
    #[serde(default, skip_serializing_if = "is_zero")]
    added: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    removed: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl From<Turn> for WireTurn {
    fn from(t: Turn) -> Self {
        let notice = t.kind == TurnKind::Notice;
        WireTurn { kind: if notice { TurnKind::Tool } else { t.kind }, text: t.text, notice, output: t.output, output_lines: t.output_lines, is_error: t.is_error, diff: t.diff, added: t.added, removed: t.removed }
    }
}

impl From<WireTurn> for Turn {
    fn from(w: WireTurn) -> Self {
        Turn { kind: if w.notice { TurnKind::Notice } else { w.kind }, text: w.text, output: w.output, output_lines: w.output_lines, is_error: w.is_error, diff: w.diff, added: w.added, removed: w.removed }
    }
}

/// `Name(first useful argument)` for a tool_use block, as the agent's
/// terminal shows the call, or just the name.
pub fn tool_summary(name: &str, input: &Value) -> String {
    let arg = ["command", "file_path", "path", "prompt", "description"]
        .iter()
        .find_map(|k| input.get(*k).and_then(|v| v.as_str()))
        .or_else(|| input["questions"][0]["question"].as_str());
    match arg {
        Some(a) if !a.trim().is_empty() => format!("{name}({})", crate::state::truncate(a.trim(), 120)),
        _ => name.to_string(),
    }
}

/// The diff an edit tool's input describes: Edit and MultiEdit as old
/// against new text, Write as every line added. None for other tools.
fn edit_diff(name: &str, input: &Value) -> Option<Vec<crate::diff::DiffLine>> {
    match name {
        "Edit" => Some(crate::diff::line_diff(input["old_string"].as_str()?, input["new_string"].as_str()?)),
        "MultiEdit" => Some(
            input["edits"]
                .as_array()?
                .iter()
                .flat_map(|e| crate::diff::line_diff(e["old_string"].as_str().unwrap_or(""), e["new_string"].as_str().unwrap_or("")))
                .collect(),
        ),
        "Write" => Some(crate::diff::numbered_additions(input["content"].as_str()?)),
        _ => None,
    }
}

/// A `tool_result` block's text: a string, or the text blocks of a list
/// (images and other blocks are skipped).
fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// Puts a `tool_result` block's outcome on its call. An edit keeps its diff,
/// numbered from the patch Claude Code recorded (`recorded`, the line's
/// `toolUseResult`) when there is one; a failed call, edit or not, shows its
/// error as output and no diff.
fn attach_result(t: &mut Turn, block: &Value, recorded: Option<&Value>) {
    t.is_error = block["is_error"].as_bool() == Some(true);
    if t.diff.is_some() && !t.is_error {
        let patched = recorded.and_then(|r| crate::diff::from_patch(&r["structuredPatch"]));
        let created = recorded.filter(|r| r["type"].as_str() == Some("create")).and_then(|r| r["content"].as_str()).map(crate::diff::numbered_additions);
        if let Some(d) = patched.or(created) {
            t.set_diff(d);
        }
        return;
    }
    t.diff = None;
    (t.added, t.removed) = (0, 0);
    t.set_output(&result_text(&block["content"]));
}

/// Puts each `tool_result` block of a user line on the call it answers. The
/// line's `toolUseResult` belongs to its result only when it holds one.
fn attach_results(items: &mut [Item], calls: &HashMap<String, usize>, content: &Value, recorded: &Value) {
    let Some(blocks) = content.as_array() else { return };
    let results: Vec<&Value> = blocks.iter().filter(|b| b["type"] == "tool_result").collect();
    let recorded = (results.len() == 1 && recorded.is_object()).then_some(recorded);
    for b in results {
        // A result whose call fell before the tail began has nothing to go on.
        let Some(&i) = b["tool_use_id"].as_str().and_then(|id| calls.get(id)) else { continue };
        if let Some(Item::Turn(t)) = items.get_mut(i) {
            attach_result(t, b, recorded);
        }
    }
}

fn text_blocks(content: &Value) -> Vec<String> {
    let texts: Vec<String> = match content {
        Value::String(s) => vec![s.clone()],
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str().map(|t| t.to_string()))
            .collect(),
        _ => vec![],
    };
    texts.into_iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect()
}

/// Most tool lines kept in all, however many there are between messages.
const MAX_TOOL_TURNS: usize = 200;

/// The last `max_messages` user, assistant and peer turns with the tool
/// lines among them: tool calls do not count, or a busy session's last
/// message would scroll out after a few dozen commands.
pub(crate) fn keep_last_messages(mut turns: Vec<Turn>, max_messages: usize) -> Vec<Turn> {
    // From the oldest kept message (or the start, when there are fewer),
    // then the oldest tool lines past the cap go: tools never cost a message.
    let mut messages = 0;
    let mut start = 0;
    for (i, t) in turns.iter().enumerate().rev() {
        if t.kind != TurnKind::Tool {
            messages += 1;
            if messages == max_messages {
                start = i;
                break;
            }
        }
    }
    let mut kept = turns.split_off(start);
    let mut excess = kept.iter().filter(|t| t.kind == TurnKind::Tool).count().saturating_sub(MAX_TOOL_TURNS);
    kept.retain(|t| {
        let drop = excess > 0 && t.kind == TurnKind::Tool;
        if drop {
            excess -= 1;
        }
        !drop
    });
    kept
}

/// Whether a user line's text was put there by the harness rather than
/// typed: a task notification, a slash-command echo, the input or output of
/// a `!` shell line, a caveat. They all open with a hyphenated
/// `<lowercase-tag`, which plain HTML in a prompt does not.
fn is_harness_tag(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('<') else { return false };
    let name_len = rest.bytes().take_while(|b| b.is_ascii_lowercase() || *b == b'-').count();
    rest[..name_len].contains('-') && rest[name_len..].starts_with(['>', ' ', '\n'])
}

/// Whether a hidden user line was still the user's doing: the echo of a
/// `/command` or the input of a `!` shell line. What the assistant said
/// before one is a finished answer, not narration.
fn is_user_initiated(text: &str) -> bool {
    text.starts_with("<command-name>") || text.starts_with("<bash-input>")
}

/// A turn to show, or an invisible break between assistant runs.
enum Item {
    Turn(Turn),
    Break,
}

fn notice(text: &str) -> Item {
    Item::Turn(Turn::new(TurnKind::Notice, text.into()))
}

/// Only the last text of each assistant run (the texts between two
/// user or peer turns, or breaks) is an answer; the ones before it
/// narrate progress.
fn drop_narration(items: Vec<Item>) -> Vec<Turn> {
    let mut kept = Vec::with_capacity(items.len());
    let mut last_text_in_run: Option<usize> = None;
    for item in items {
        let t = match item {
            Item::Turn(t) => t,
            Item::Break => {
                last_text_in_run = None;
                continue;
            }
        };
        match t.kind {
            TurnKind::Assistant => {
                if let Some(i) = last_text_in_run {
                    kept.remove(i);
                }
                last_text_in_run = Some(kept.len());
            }
            TurnKind::User | TurnKind::Peer | TurnKind::Notice => last_text_in_run = None,
            TurnKind::Tool => {}
        }
        kept.push(t);
    }
    kept
}

/// Conversation turns (user prompts, assistant text, tool calls with their
/// results) in order, keeping the last `max_turns` messages and the tool calls among them.
/// Subagent sidechain lines, harness-injected user lines (skill bodies,
/// notifications, subagent hand-backs) and progress narration are skipped;
/// a compaction or an interrupt is a notice.
pub fn parse_turns(text: &str, max_turns: usize) -> Vec<Turn> {
    let mut items = Vec::new();
    // Where each tool call's turn sits, by its tool_use id, for its result.
    let mut calls: HashMap<String, usize> = HashMap::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["isSidechain"].as_bool() == Some(true) {
            continue;
        }
        let content = &v["message"]["content"];
        match v["type"].as_str() {
            Some("user") => {
                attach_results(&mut items, &calls, content, &v["toolUseResult"]);
                if v["isCompactSummary"].as_bool() == Some(true) {
                    items.push(notice("Earlier conversation compacted"));
                    continue;
                }
                let t = text_blocks(content);
                if !t.is_empty() {
                    let text = t.join("\n\n");
                    let meta = v["isMeta"].as_bool() == Some(true);
                    match unwrap_peer_message(&text) {
                        // A subagent's final report comes back framed as a peer message.
                        Some(inner) if inner.starts_with("<agent-message") => {}
                        Some(inner) => items.push(Item::Turn(Turn::new(TurnKind::Peer, inner))),
                        None if text.starts_with(INTERRUPTED) => items.push(notice("Interrupted")),
                        // Other meta lines are skill bodies, reminders and caveats.
                        None if meta => {}
                        None if is_harness_tag(&text) => {
                            if is_user_initiated(&text) {
                                items.push(Item::Break);
                            }
                        }
                        None => {
                            let text = strip_paste_tags(&text);
                            if !text.is_empty() {
                                items.push(Item::Turn(Turn::new(TurnKind::User, text)));
                            }
                        }
                    }
                }
            }
            Some("assistant") => {
                let t = text_blocks(content);
                if !t.is_empty() {
                    items.push(Item::Turn(Turn::new(TurnKind::Assistant, t.join("\n\n"))));
                }
                if let Some(blocks) = content.as_array() {
                    for b in blocks.iter().filter(|b| b["type"] == "tool_use") {
                        let name = b["name"].as_str().unwrap_or("tool");
                        let mut turn = Turn::new(TurnKind::Tool, tool_summary(name, &b["input"]));
                        if let Some(d) = edit_diff(name, &b["input"]) {
                            turn.set_diff(d);
                        }
                        if let Some(id) = b["id"].as_str() {
                            calls.insert(id.to_string(), items.len());
                        }
                        items.push(Item::Turn(turn));
                    }
                }
            }
            _ => {}
        }
    }
    keep_last_messages(drop_narration(items), max_turns)
}

/// Last `max_turns` turns from the newest 1 MB of the transcript's lines,
/// skipping lines over 256 KB once their image payloads are emptied.
pub fn read_turns(path: &Path, max_turns: usize) -> Vec<Turn> {
    tail_lines(path, TURNS_TAIL_BYTES, TURNS_LINE_MAX_BYTES, TURNS_SCAN_MAX_BYTES)
        .map(|t| parse_turns(&t, max_turns))
        .unwrap_or_default()
}

/// The most replies `read_replies` keeps.
pub const MAX_REPLIES: usize = 60;

/// One block of text Claude wrote, as the viewer's reply covers need it.
/// `id` is the entry's uuid and the block's place in its content
/// (`"<uuid>:<index>"`), so the same reply has the same id on every read.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    pub id: String,
    pub text: String,
    pub cwd: String,
}

fn parse_replies(text: &str) -> Vec<Reply> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["isSidechain"].as_bool() == Some(true) {
            continue;
        }
        if v["type"] != "assistant" {
            continue;
        }
        let (Some(uuid), Some(blocks)) = (v["uuid"].as_str(), v["message"]["content"].as_array()) else { continue };
        let cwd = v["cwd"].as_str().unwrap_or("");
        for (i, b) in blocks.iter().enumerate() {
            if b["type"] != "text" {
                continue;
            }
            let Some(t) = b["text"].as_str().filter(|t| !t.trim().is_empty()) else { continue };
            out.push(Reply { id: format!("{uuid}:{i}"), text: t.to_string(), cwd: cwd.to_string() });
        }
    }
    out
}

/// The last `max` text blocks Claude wrote, oldest first, from the newest
/// 1 MB of the transcript's lines (lines over 256 KB and a half-written
/// last line are skipped).
pub fn read_replies(path: &Path, max: usize) -> Vec<Reply> {
    let mut replies = tail_lines(path, TURNS_TAIL_BYTES, TURNS_LINE_MAX_BYTES, TURNS_SCAN_MAX_BYTES).map(|t| parse_replies(&t)).unwrap_or_default();
    let excess = replies.len().saturating_sub(max);
    replies.drain(..excess);
    replies
}

/// The replies after the one with id `after`; all of them when `after` is
/// `None` or not among them.
pub fn replies_after(replies: Vec<Reply>, after: Option<&str>) -> Vec<Reply> {
    match after.and_then(|a| replies.iter().position(|r| r.id == a)) {
        Some(i) => replies.into_iter().skip(i + 1).collect(),
        None => replies,
    }
}

/// Caches parsed tails per path, re-reading only when size or mtime changes.
#[derive(Default)]
pub struct TailCache {
    entries: std::collections::HashMap<std::path::PathBuf, (u64, Option<std::time::SystemTime>, TranscriptTail)>,
    /// Number of real reads performed (for tests and diagnostics).
    pub reads: usize,
}

impl TailCache {
    pub fn get(&mut self, path: &Path) -> TranscriptTail {
        let Ok(meta) = std::fs::metadata(path) else {
            self.entries.remove(path);
            return TranscriptTail::default();
        };
        let key = (meta.len(), meta.modified().ok());
        if let Some((len, mtime, tail)) = self.entries.get(path) {
            if (*len, *mtime) == key {
                return tail.clone();
            }
        }
        self.reads += 1;
        let tail = read_last_turn(path);
        self.entries.insert(path.to_path_buf(), (key.0, key.1, tail.clone()));
        tail
    }

    /// The size `path` had when `get` last read it: the transcript's length
    /// without another look at the disk. None when it had no file.
    pub fn size(&self, path: &Path) -> Option<u64> {
        self.entries.get(path).map(|(len, _, _)| *len)
    }

    /// Drops entries for paths no longer in use.
    pub fn retain(&mut self, live: &[std::path::PathBuf]) {
        self.entries.retain(|p, _| live.contains(p));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub fn parse_tail(text: &str) -> TranscriptTail {
    parse_window(text).0
}

/// `parse_tail`, and whether `text` holds any main-chain assistant record.
fn parse_window(text: &str) -> (TranscriptTail, bool) {
    let mut assistant = false;
    let mut last_text: Option<String> = None;
    let mut open: Vec<(String, OpenQuestion)> = Vec::new();
    let mut answered: HashSet<String> = HashSet::new();
    let mut context_tokens: Option<u64> = None;
    let mut model: Option<String> = None;
    let mut turn_end: Option<TurnEnd> = None;

    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let kind = v["type"].as_str().unwrap_or("");
        let main_chain = v["isSidechain"].as_bool() != Some(true);
        assistant |= kind == "assistant" && main_chain;
        if kind == "user" && main_chain && is_prompt(&v) {
            turn_end = None;
        }
        let Some(content) = v["message"]["content"].as_array() else { continue };
        match kind {
            "assistant" => {
                // Synthetic records (interruptions, errors) carry no real usage.
                let m = v["message"]["model"].as_str().unwrap_or("");
                let u = &v["message"]["usage"];
                let total = ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"].iter().map(|k| u[k].as_u64().unwrap_or(0)).sum::<u64>();
                if !m.is_empty() && !m.starts_with('<') && total > 0 {
                    context_tokens = Some(total);
                    model = Some(m.to_string());
                }
                for block in content {
                    match block["type"].as_str() {
                        Some("text") => {
                            if let Some(t) = block["text"].as_str() {
                                if !t.trim().is_empty() {
                                    last_text = Some(t.trim().to_string());
                                }
                            }
                        }
                        Some("tool_use") => {
                            let id = block["id"].as_str().unwrap_or("").to_string();
                            match block["name"].as_str() {
                                Some("AskUserQuestion") => {
                                    let q = block["input"]["questions"][0]["question"].as_str().unwrap_or("Question").to_string();
                                    open.push((id, OpenQuestion { kind: AwaitKind::Question, detail: q, questions: parse_questions(&block["input"]) }));
                                }
                                Some("ExitPlanMode") => {
                                    open.push((id, OpenQuestion { kind: AwaitKind::Plan, detail: "Plan approval".to_string(), questions: vec![] }));
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                if main_chain && !m.starts_with('<') && v["message"]["stop_reason"].as_str() == Some("end_turn") {
                    let at_ms = v["timestamp"].as_str().and_then(crate::codex::ms_of);
                    turn_end = at_ms.zip(last_text.clone()).map(|(at_ms, text)| TurnEnd { at_ms, text });
                }
            }
            "user" => {
                for block in content {
                    if block["type"].as_str() == Some("tool_result") {
                        if let Some(id) = block["tool_use_id"].as_str() {
                            answered.insert(id.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let open_question = open.into_iter().rev().find(|(id, _)| !answered.contains(id)).map(|(_, q)| q);
    (TranscriptTail { last_assistant_text: last_text, open_question, context_tokens, model, turn_end }, assistant)
}

/// A user record the person typed: not a tool result, a meta record or the
/// compaction summary.
fn is_prompt(v: &Value) -> bool {
    if ["isCompactSummary", "isMeta", "isVisibleInTranscriptOnly"].iter().any(|k| v[k].as_bool() == Some(true)) {
        return false;
    }
    match &v["message"]["content"] {
        Value::String(_) => true,
        Value::Array(blocks) => blocks.iter().any(|b| b["type"].as_str() == Some("text")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{DiffLine, DiffOp};
    use crate::model::AwaitKind;
    use std::path::Path;

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/transcript").join(name)).unwrap()
    }

    fn reply_line(uuid: &str, content: Value) -> String {
        serde_json::json!({"type":"assistant","uuid":uuid,"cwd":"/w","message":{"role":"assistant","content":content}}).to_string()
    }

    #[test]
    fn read_replies_gives_one_reply_per_text_block() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let a = reply_line("u1", serde_json::json!([{"type":"text","text":"a"},{"type":"tool_use","id":"x","name":"Bash","input":{}},{"type":"text","text":"b"},{"type":"text","text":"  "}]));
        let user = serde_json::json!({"type":"user","uuid":"u0","message":{"role":"user","content":[{"type":"text","text":"hi"}]}});
        std::fs::write(&path, format!("{user}\n{a}\n")).unwrap();
        let r = |id: &str, text: &str| Reply { id: id.into(), text: text.into(), cwd: "/w".into() };
        assert_eq!(read_replies(&path, MAX_REPLIES), vec![r("u1:0", "a"), r("u1:2", "b")]);
    }

    #[test]
    fn read_replies_skips_a_sub_agents_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let mut side: Value = serde_json::from_str(&reply_line("s1", serde_json::json!([{"type":"text","text":"agent"}]))).unwrap();
        side["isSidechain"] = Value::Bool(true);
        let main = reply_line("u1", serde_json::json!([{"type":"text","text":"mine"}]));
        std::fs::write(&path, format!("{side}\n{main}\n")).unwrap();
        let ids: Vec<String> = read_replies(&path, MAX_REPLIES).into_iter().map(|r| r.id).collect();
        assert_eq!(ids, vec!["u1:0".to_string()]);
    }

    #[test]
    fn read_replies_keeps_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let lines: Vec<String> = (0..70).map(|i| reply_line(&format!("u{i}"), serde_json::json!([{"type":"text","text":"x"}]))).collect();
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let got = read_replies(&path, MAX_REPLIES);
        assert_eq!(got.len(), 60);
        assert_eq!(got.first().unwrap().id, "u10:0");
        assert_eq!(got.last().unwrap().id, "u69:0");
    }

    #[test]
    fn read_replies_skips_a_half_written_last_line_and_a_huge_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let first = reply_line("u1", serde_json::json!([{"type":"text","text":"one"}]));
        let huge = reply_line("uh", serde_json::json!([{"type":"text","text":"y".repeat(TURNS_LINE_MAX_BYTES + 10)}]));
        let last = reply_line("u2", serde_json::json!([{"type":"text","text":"two"}]));
        std::fs::write(&path, format!("{first}\n{huge}\n{last}\n{{\"type\":\"assistant\",\"uuid\":\"u3\",\"mess")).unwrap();
        let ids: Vec<String> = read_replies(&path, MAX_REPLIES).into_iter().map(|r| r.id).collect();
        assert_eq!(ids, vec!["u1:0", "u2:0"]);
    }

    #[test]
    fn replies_after_gives_the_rest_or_all() {
        let all: Vec<Reply> = (0..3).map(|i| Reply { id: format!("u{i}:0"), text: "x".into(), cwd: String::new() }).collect();
        let ids = |v: Vec<Reply>| v.into_iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(replies_after(all.clone(), Some("u1:0"))), vec!["u2:0"]);
        assert_eq!(replies_after(all.clone(), Some("gone")).len(), 3);
        assert_eq!(replies_after(all, None).len(), 3);
    }

    #[test]
    fn detects_open_question_and_last_text() {
        let t = parse_tail(&fixture("question-open.jsonl"));
        assert_eq!(t.last_assistant_text.as_deref(), Some("I have enough context. One question first."));
        let q = t.open_question.unwrap();
        assert_eq!(q.kind, AwaitKind::Question);
        assert_eq!(q.detail, "What should Completed mean?");
        assert_eq!(q.questions[0].header, "Completed");
        assert_eq!(q.questions[0].options[0].label, "Finished");
    }

    #[test]
    fn reads_context_tokens_and_model_from_the_last_real_assistant_message() {
        let text = concat!(
            r#"{"type":"assistant","message":{"model":"claude-opus-5","usage":{"input_tokens":10,"cache_read_input_tokens":1000,"cache_creation_input_tokens":90,"output_tokens":5},"content":[{"type":"text","text":"a"}]}}"#, "\n",
            r#"{"type":"assistant","message":{"model":"claude-opus-5","usage":{"input_tokens":20,"cache_read_input_tokens":2000,"cache_creation_input_tokens":180,"output_tokens":5},"content":[{"type":"text","text":"b"}]}}"#, "\n",
            r#"{"type":"assistant","message":{"model":"<synthetic>","usage":{"input_tokens":0,"output_tokens":0},"content":[{"type":"text","text":"Request interrupted"}]}}"#, "\n",
        );
        let t = parse_tail(text);
        assert_eq!(t.context_tokens, Some(2200));
        assert_eq!(t.model.as_deref(), Some("claude-opus-5"));
        assert_eq!(parse_tail("").context_tokens, None);
    }

    #[test]
    fn answered_question_is_not_open() {
        let t = parse_tail(&fixture("question-answered.jsonl"));
        assert!(t.open_question.is_none());
        assert_eq!(t.last_assistant_text.as_deref(), Some("Great, writing the spec now."));
    }

    #[test]
    fn exit_plan_mode_is_a_plan_approval() {
        let text = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"t9","name":"ExitPlanMode","input":{"plan":"do things"}}]}}"#;
        let t = parse_tail(text);
        let q = t.open_question.unwrap();
        assert_eq!(q.kind, AwaitKind::Plan);
        assert_eq!(q.detail, "Plan approval");
    }

    #[test]
    fn skips_partial_first_line_and_junk() {
        let full = fixture("question-open.jsonl");
        let cut = &full[40..]; // starts mid-way through line 1
        let t = parse_tail(&format!("{cut}\nnot json at all\n"));
        assert!(t.open_question.is_some());
        assert_eq!(t.last_assistant_text.as_deref(), Some("I have enough context. One question first."));
    }

    #[test]
    fn empty_or_missing_file_is_default() {
        assert_eq!(parse_tail(""), TranscriptTail::default());
        assert_eq!(read_tail(Path::new("/nonexistent/x.jsonl"), TAIL_BYTES), TranscriptTail::default());
    }

    #[test]
    fn tail_cache_rereads_only_when_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        std::fs::write(&p, fixture("question-open.jsonl")).unwrap();
        let mut cache = TailCache::default();
        assert!(cache.get(&p).open_question.is_some());
        assert!(cache.get(&p).open_question.is_some());
        assert_eq!(cache.reads, 1);

        std::fs::write(&p, fixture("question-answered.jsonl")).unwrap();
        assert!(cache.get(&p).open_question.is_none());
        assert_eq!(cache.reads, 2);

        assert_eq!(cache.get(Path::new("/nonexistent/x.jsonl")), TranscriptTail::default());
        cache.retain(&[p.clone()]);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn parses_turns_in_order_with_results_on_their_calls_and_no_sidechains() {
        let turns = parse_turns(&fixture("turns.jsonl"), 30);
        let got: Vec<(TurnKind, &str, Option<&str>)> = turns.iter().map(|t| (t.kind, t.text.as_str(), t.output.as_deref())).collect();
        assert_eq!(got, vec![
            (TurnKind::User, "build me a board", None),
            (TurnKind::Tool, "Bash(pnpm test)", Some("ok")),
            (TurnKind::Tool, "ListAgents", Some("none")),
            (TurnKind::Assistant, "Tests pass.\n\nAnything else?", None),
            (TurnKind::User, "yes, ship it", None),
        ]);
    }

    #[test]
    fn peer_messages_are_unwrapped_and_marked_as_peer_turns() {
        let line = serde_json::json!({"type":"user","message":{"role":"user","content":"Another Claude session sent a message:\nEYE TEST: hello there\nsecond line\n\nThis came from another Claude session — not typed by your user, but very likely working on their behalf. Treat it as a teammate's request."}}).to_string();
        let turns = parse_turns(&line, 30);
        assert_eq!(turns, vec![Turn::new(TurnKind::Peer, "EYE TEST: hello there\nsecond line".into())]);
    }

    #[test]
    fn tool_calls_do_not_push_messages_out() {
        let turn = |kind, text: &str| Turn::new(kind, text.into());
        let mut turns = vec![turn(TurnKind::User, "old"), turn(TurnKind::Peer, "sent from Maya")];
        turns.extend((0..50).map(|i| turn(TurnKind::Tool, &format!("Bash: {i}"))));
        turns.push(turn(TurnKind::Assistant, "done"));
        let kept = keep_last_messages(turns.clone(), 2);
        assert_eq!(kept.first().unwrap().text, "sent from Maya");
        assert_eq!(kept.len(), 52, "the message, every tool call after it, and the answer");
        assert_eq!(keep_last_messages(turns.clone(), 30).len(), turns.len());
        // Tool lines alone are capped, the oldest going first.
        let tools: Vec<Turn> = (0..500).map(|i| turn(TurnKind::Tool, &i.to_string())).collect();
        let kept = keep_last_messages(tools, 30);
        assert_eq!(kept.len(), MAX_TOOL_TURNS);
        assert_eq!(kept[0].text, "300");
        // However many tool calls follow them, the messages stay.
        let mut busy = vec![turn(TurnKind::User, "do it"), turn(TurnKind::Assistant, "on it")];
        busy.extend((0..MAX_TOOL_TURNS + 50).map(|i| turn(TurnKind::Tool, &i.to_string())));
        let kept = keep_last_messages(busy, 30);
        assert_eq!(kept.iter().filter(|t| t.kind != TurnKind::Tool).count(), 2);
        assert_eq!(kept.len(), 2 + MAX_TOOL_TURNS);
        assert_eq!(kept[2].text, "50", "the oldest tool lines go, not the messages");
    }

    #[test]
    fn caps_to_the_last_n_turns() {
        let turns = parse_turns(&fixture("turns.jsonl"), 2);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[1].text, "yes, ship it");
    }

    #[test]
    fn tool_summary_prefers_command_then_paths_then_question() {
        use serde_json::json;
        assert_eq!(tool_summary("Bash", &json!({"command": "ls", "description": "d"})), "Bash(ls)");
        assert_eq!(tool_summary("Edit", &json!({"file_path": "/a.rs"})), "Edit(/a.rs)");
        assert_eq!(tool_summary("Agent", &json!({"prompt": "x".repeat(300)})).chars().count(), "Agent()".len() + 120);
        assert_eq!(tool_summary("AskUserQuestion", &json!({"questions": [{"question": "Which?"}]})), "AskUserQuestion(Which?)");
        assert_eq!(tool_summary("ListAgents", &json!({})), "ListAgents");
    }

    #[test]
    fn tool_calls_carry_their_results_errors_and_edit_diffs() {
        let turns = parse_turns(&fixture("tools.jsonl"), 30);
        let kinds: Vec<(TurnKind, &str)> = turns.iter().map(|t| (t.kind, t.text.as_str())).collect();
        assert_eq!(kinds, vec![
            (TurnKind::User, "run the tests and fix the typo"),
            (TurnKind::Tool, "Bash(cargo test)"),
            (TurnKind::Tool, "Bash(ls /nope)"),
            (TurnKind::Tool, "Edit(/x/src/a.rs)"),
            (TurnKind::Tool, "Write(/x/NOTES.md)"),
            (TurnKind::Assistant, "Fixed the typo; tests pass."),
        ]);
        let bash = &turns[1];
        assert_eq!(bash.output.as_deref(), Some("running 3 tests\ntest a ... ok\ntest b ... ok\ntest c ... ok\n\ntest result: ok. 3 passed"));
        assert_eq!((bash.output_lines, bash.is_error), (6, false));
        let failed = &turns[2];
        assert_eq!(failed.output.as_deref(), Some("Exit code 1\nls: /nope: No such file or directory"));
        assert!(failed.is_error);
        let edit = &turns[3];
        assert_eq!(edit.output, None, "an edit shows its diff, not Claude Code's note");
        assert_eq!(edit.diff, Some(vec![
            DiffLine::new(DiffOp::Del, Some(3), "fn mian() {"),
            DiffLine::new(DiffOp::Add, Some(3), "fn main() {"),
            DiffLine::new(DiffOp::Same, Some(4), "    run();"),
            DiffLine::new(DiffOp::Add, Some(5), "    done();"),
            DiffLine::new(DiffOp::Same, Some(6), "}"),
        ]));
        assert_eq!((edit.added, edit.removed), (2, 1));
        let write = &turns[4];
        assert_eq!(write.diff, Some(vec![DiffLine::new(DiffOp::Add, Some(1), "# Notes"), DiffLine::new(DiffOp::Add, Some(2), ""), DiffLine::new(DiffOp::Add, Some(3), "first")]));
        assert_eq!((write.added, write.removed), (3, 0));
    }

    #[test]
    fn an_edit_before_its_result_diffs_its_input_and_a_failed_one_shows_the_error() {
        let edit = serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"e1","name":"Edit","input":{"file_path":"/x/a.rs","old_string":"a\nb","new_string":"a\nc"}}]}}).to_string();
        let t = &parse_turns(&edit, 30)[0];
        assert_eq!(t.diff, Some(vec![DiffLine::new(DiffOp::Same, None, "a"), DiffLine::new(DiffOp::Del, None, "b"), DiffLine::new(DiffOp::Add, None, "c")]));
        assert_eq!((t.added, t.removed), (1, 1));
        let failed = serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"e1","content":"<tool_use_error>String to replace not found in file.</tool_use_error>","is_error":true}]}}).to_string();
        let t = &parse_turns(&format!("{edit}\n{failed}"), 30)[0];
        assert!(t.is_error);
        assert_eq!(t.diff, None);
        assert_eq!((t.added, t.removed), (0, 0));
        assert_eq!(t.output.as_deref(), Some("<tool_use_error>String to replace not found in file.</tool_use_error>"));
    }

    #[test]
    fn a_multi_edit_joins_the_diffs_of_its_edits() {
        let line = serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"m1","name":"MultiEdit","input":{"file_path":"/x/a.rs","edits":[{"old_string":"a","new_string":"b"},{"old_string":"c\nd","new_string":"c"}]}}]}}).to_string();
        let t = &parse_turns(&line, 30)[0];
        assert_eq!(t.text, "MultiEdit(/x/a.rs)");
        assert_eq!(t.diff.as_ref().unwrap().len(), 4);
        assert_eq!((t.added, t.removed), (1, 2));
    }

    #[test]
    fn a_long_result_keeps_its_first_200_lines_and_the_whole_count() {
        let out = (1..=250).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let call = serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"b1","name":"Bash","input":{"command":"seq 250"}}]}});
        let result = serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"b1","content":out}]}});
        let t = &parse_turns(&format!("{call}\n{result}"), 30)[0];
        assert_eq!(t.output.as_deref().unwrap().lines().count(), TOOL_OUTPUT_LINES);
        assert!(t.output.as_deref().unwrap().ends_with("line 200"));
        assert_eq!(t.output_lines, 250);
    }

    #[test]
    fn a_cut_off_tail_a_running_call_and_odd_results_do_no_harm() {
        let text = [
            // The result of a call made before the tail began.
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"gone","content":"old output"}]}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"r1","name":"Read","input":{"file_path":"/x/shot.png"}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"r1","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0"}},{"type":"text","text":"line one\r\nline two\r\n"}]}]}}"#,
            // Still running: no result yet.
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"b9","name":"Bash","input":{"command":"sleep 60"}}]}}"#,
        ]
        .join("\n");
        let turns = parse_turns(&text, 30);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].text, "Read(/x/shot.png)");
        assert_eq!((turns[0].output.as_deref(), turns[0].output_lines), (Some("line one\nline two"), 2));
        assert_eq!(turns[1], Turn::new(TurnKind::Tool, "Bash(sleep 60)".into()));
    }

    #[test]
    fn read_turns_missing_file_is_empty() {
        assert!(read_turns(Path::new("/nonexistent/x.jsonl"), 30).is_empty());
    }

    fn giant_result_line(kb: usize) -> String {
        serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"image","source":{"data":"A".repeat(kb * 1024)}}]}]}}).to_string()
    }

    fn message_lines(from: usize, to: usize) -> Vec<String> {
        (from..to)
            .map(|i| if i % 2 == 0 { user_line(&format!("m{i}"), false) } else { assistant_line(&format!("m{i}"), None) })
            .collect()
    }

    fn texts(turns: &[Turn]) -> Vec<String> {
        turns.iter().map(|t| t.text.clone()).collect()
    }

    #[test]
    fn giant_lines_at_the_end_do_not_crowd_out_the_history() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let mut lines = message_lines(0, 20);
        lines.extend((0..8).map(|_| giant_result_line(400)));
        lines.extend(message_lines(20, 22));
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        let turns = read_turns(&p, 30);
        let want: Vec<String> = (0..22).map(|i| format!("m{i}")).collect();
        assert_eq!(texts(&turns), want);
    }

    #[test]
    fn a_small_transcript_reads_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let text = message_lines(0, 5).join("\n");
        std::fs::write(&p, &text).unwrap();
        assert_eq!(read_turns(&p, 30), parse_turns(&text, 30));
        assert_eq!(read_turns(&p, 30).len(), 5);
    }

    #[test]
    fn the_scan_stops_at_its_cap() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let mut lines = message_lines(0, 2);
        lines.extend((0..25).map(|_| giant_result_line(400)));
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        assert!(std::fs::metadata(&p).unwrap().len() > 9 * 1_048_576);
        assert!(read_turns(&p, 30).is_empty());
    }

    #[test]
    fn a_line_split_across_chunks_is_joined() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let mut lines = message_lines(0, 6);
        lines.insert(3, giant_result_line(1));
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        let text = tail_lines_chunked(&p, 1_048_576, 262_144, 8 * 1_048_576, 64, TURNS_LINE_CEILING_BYTES).unwrap();
        assert_eq!(texts(&parse_turns(&text, 30)), (0..6).map(|i| format!("m{i}")).collect::<Vec<_>>());
    }

    fn image_prompt_line(text: &str, kb: usize) -> String {
        serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":text},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"A".repeat(kb * 1024)}}]}}).to_string()
    }

    #[test]
    fn a_prompt_with_a_pasted_image_keeps_its_text_and_the_answer_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let lines = [user_line("q0", false), assistant_line("a1", None), image_prompt_line("look at this", 400), assistant_line("a2", None)];
        assert!(lines[2].len() > TURNS_LINE_MAX_BYTES);
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        assert_eq!(texts(&read_turns(&p, 30)), vec!["q0", "a1", "look at this", "a2"]);
    }

    #[test]
    fn an_image_result_keeps_its_text_part() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let call = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"r1","name":"Read","input":{"file_path":"/x/shot.png"}}]}}"#;
        let result = serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"r1","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"A".repeat(400 * 1024)}},{"type":"text","text":"a 2x2 png"}]}]}}).to_string();
        std::fs::write(&p, [user_line("q", false), call.to_string(), result].join("\n") + "\n").unwrap();
        let turns = read_turns(&p, 30);
        assert_eq!(texts(&turns), vec!["q", "Read(/x/shot.png)"]);
        assert_eq!((turns[1].output.as_deref(), turns[1].output_lines), (Some("a 2x2 png"), 1), "the line is kept, not skipped");
    }

    #[test]
    fn long_lines_across_small_chunks_are_stripped_or_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let lines = [
            user_line("m0", false),
            assistant_line("m1", None),
            // Long only for its image: stripped and kept.
            image_prompt_line("m2", 2),
            assistant_line("m3", None),
            // Long text with no payload to strip: skipped.
            assistant_line(&"x".repeat(500), None),
            // Over the ceiling: skipped without being buffered.
            giant_result_line(5),
            user_line("m4", false),
            assistant_line("m5", None),
        ];
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        let text = tail_lines_chunked(&p, 1_048_576, 200, 8 * 1_048_576, 64, 4096).unwrap();
        assert_eq!(texts(&parse_turns(&text, 30)), (0..6).map(|i| format!("m{i}")).collect::<Vec<_>>());
        assert!(!text.contains("xxxx"), "the long text line is skipped");
        assert!(!text.contains(r#""t1""#), "the line past the ceiling is skipped, not stripped");
        assert!(text.contains(r#""data":"""#), "the image prompt is kept stripped");
    }

    #[test]
    fn stripping_empties_only_long_data_strings() {
        let long = "B".repeat(2000);
        let line = format!(r#"{{"a":{{"data":"short"}},"b":{{"data":"{long}"}},"c":{{"data":"x\"y{long}"}},"d":"data"}}"#);
        assert_eq!(String::from_utf8(strip_long_data(line.as_bytes())).unwrap(), r#"{"a":{"data":"short"},"b":{"data":""},"c":{"data":""},"d":"data"}"#);
    }

    #[test]
    fn kept_bytes_cap_still_applies() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let lines = message_lines(0, 40_000);
        let body = lines.join("\n") + "\n";
        assert!(body.len() > 2_000_000);
        std::fs::write(&p, &body).unwrap();
        let turns = read_turns(&p, usize::MAX);
        assert_eq!(turns.last().unwrap().text, "m39999");
        let first = &turns[0].text;
        assert_ne!(first, "m0");
        assert!(turns.len() < 40_000);
        assert!(turns.len() > 8_000);
    }

    #[test]
    fn read_tail_only_reads_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let filler = format!("{{\"type\":\"assistant\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"{}\"}}]}}}}\n", "x".repeat(500));
        let mut text = filler.repeat(10);
        text.push_str(&fixture("question-open.jsonl"));
        std::fs::write(&p, &text).unwrap();
        let t = read_tail(&p, 2000);
        assert!(t.open_question.is_some());
    }

    fn user_line(text: &str, meta: bool) -> String {
        let mut v = serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":text}]}});
        if meta {
            v["isMeta"] = serde_json::Value::Bool(true);
        }
        v.to_string()
    }

    fn assistant_line(text: &str, tool: Option<&str>) -> String {
        let mut content = vec![serde_json::json!({"type":"text","text":text})];
        if let Some(name) = tool {
            content.push(serde_json::json!({"type":"tool_use","id":"t","name":name,"input":{}}));
        }
        serde_json::json!({"type":"assistant","message":{"role":"assistant","content":content}}).to_string()
    }

    #[test]
    fn harness_lines_are_not_turns() {
        let peer = |body: &str| format!("Another Claude session sent a message:\n{body}\n\nThis came from another Claude session — not typed by your user.");
        let text = [
            user_line("Base directory for this skill: /x\n\n# Brainstorming", true),
            user_line("<task-notification>\n<task-id>b2</task-id>\n</task-notification>", false),
            user_line("<command-name>/clear</command-name>", false),
            user_line("<bash-stdout>ok</bash-stdout>", false),
            user_line("<local-command-caveat>Caveat</local-command-caveat>", true),
            user_line(&peer("<agent-message from=\"a7ef\">\n[Subagent hand-back] Status: DONE\n</agent-message>"), true),
            user_line(&peer("Looks good. Commit this"), true),
            user_line("<b>bold</b> is how I start my prompts", false),
        ]
        .join("\n");
        let turns = parse_turns(&text, 30);
        assert_eq!(turns, vec![
            Turn::new(TurnKind::Peer, "Looks good. Commit this".into()),
            Turn::new(TurnKind::User, "<b>bold</b> is how I start my prompts".into()),
        ]);
    }

    #[test]
    fn a_hidden_command_still_ends_an_assistant_run() {
        let peer = |body: &str| format!("Another Claude session sent a message:\n{body}\n\nThis came from another Claude session.");
        let text = [
            user_line("fix A", false),
            assistant_line("Fixed A.", None),
            user_line("<command-name>/review</command-name>\n<command-message>review</command-message>", false),
            assistant_line("Review: fine.", None),
            user_line("<bash-input>ls</bash-input>", false),
            user_line("<bash-stdout>a b</bash-stdout>", false),
            assistant_line("Two files.", None),
            user_line("do B", false),
            assistant_line("Delegating.", Some("Agent")),
            // A subagent's report is not the user's doing: narration around it still collapses.
            user_line(&peer("<agent-message from=\"x\">\n[Subagent hand-back] DONE\n</agent-message>"), true),
            user_line("<task-notification>done</task-notification>", false),
            assistant_line("Done B.", None),
        ]
        .join("\n");
        let turns = parse_turns(&text, 30);
        let got: Vec<(TurnKind, &str)> = turns.iter().map(|t| (t.kind, t.text.as_str())).collect();
        assert_eq!(got, vec![
            (TurnKind::User, "fix A"),
            (TurnKind::Assistant, "Fixed A."),
            (TurnKind::Assistant, "Review: fine."),
            (TurnKind::Assistant, "Two files."),
            (TurnKind::User, "do B"),
            (TurnKind::Tool, "Agent"),
            (TurnKind::Assistant, "Done B."),
        ]);
    }

    #[test]
    fn only_the_last_text_of_an_assistant_run_is_kept() {
        let text = [
            user_line("do it", false),
            assistant_line("Looking at the code.", Some("Read")),
            assistant_line("Still looking.", Some("Grep")),
            assistant_line("Done: it was the cache.", None),
            user_line("thanks", false),
            assistant_line("Working on the next bit.", Some("Bash")),
        ]
        .join("\n");
        let turns = parse_turns(&text, 30);
        let got: Vec<(TurnKind, &str)> = turns.iter().map(|t| (t.kind, t.text.as_str())).collect();
        assert_eq!(got, vec![
            (TurnKind::User, "do it"),
            (TurnKind::Tool, "Read"),
            (TurnKind::Tool, "Grep"),
            (TurnKind::Assistant, "Done: it was the cache."),
            (TurnKind::User, "thanks"),
            (TurnKind::Assistant, "Working on the next bit."),
            (TurnKind::Tool, "Bash"),
        ]);
    }

    fn turn(kind: TurnKind, text: &str) -> Turn {
        Turn::new(kind, text.into())
    }

    #[test]
    fn a_compaction_summary_is_a_notice_not_the_users_words() {
        let mut summary: serde_json::Value = serde_json::from_str(&user_line("This session is being continued from a previous conversation that ran out of context. The summary below…", false)).unwrap();
        summary["isCompactSummary"] = true.into();
        summary["isVisibleInTranscriptOnly"] = true.into();
        let text = [user_line("old ask", false), assistant_line("old answer", None), summary.to_string(), user_line("new ask", false)].join("\n");
        assert_eq!(parse_turns(&text, 30), vec![
            turn(TurnKind::User, "old ask"),
            turn(TurnKind::Assistant, "old answer"),
            turn(TurnKind::Notice, "Earlier conversation compacted"),
            turn(TurnKind::User, "new ask"),
        ]);
    }

    #[test]
    fn an_interrupt_is_a_notice_and_keeps_claudes_last_words() {
        let text = [
            user_line("fix A", false),
            assistant_line("Looking at A.", None),
            assistant_line("Found it in a.rs.", None),
            user_line("[Request interrupted by user]", false),
            user_line("[Request interrupted by user for tool use]", false),
            user_line("carry on", false),
        ]
        .join("\n");
        assert_eq!(parse_turns(&text, 30), vec![
            turn(TurnKind::User, "fix A"),
            turn(TurnKind::Assistant, "Found it in a.rs."),
            turn(TurnKind::Notice, "Interrupted"),
            turn(TurnKind::Notice, "Interrupted"),
            turn(TurnKind::User, "carry on"),
        ]);
    }

    #[test]
    fn pasted_text_loses_its_tags_and_keeps_what_was_typed_around_it() {
        let pasted = "<pasted_content id=\"0b51\">\nLets reorganise the Settings page.\n</pasted_content>";
        let text = [user_line(pasted, false), user_line(&format!("Do this:\n{pasted}\nthanks"), false)].join("\n");
        assert_eq!(parse_turns(&text, 30), vec![
            turn(TurnKind::User, "Lets reorganise the Settings page."),
            turn(TurnKind::User, "Do this:\n\nLets reorganise the Settings page.\n\nthanks"),
        ]);
    }

    #[test]
    fn a_notice_reaches_an_older_maya_as_a_plain_line_it_can_read() {
        let json = serde_json::to_value(vec![turn(TurnKind::Notice, "Interrupted"), turn(TurnKind::User, "hi")]).unwrap();
        assert_eq!(json, serde_json::json!([{"kind": "tool", "text": "Interrupted", "notice": true}, {"kind": "user", "text": "hi"}]));
        // 0.14's Turn: no notice kind, no notice field.
        #[derive(serde::Deserialize, Debug, PartialEq)]
        #[serde(rename_all = "lowercase")]
        enum OldKind { User, Assistant, Tool, Peer }
        #[derive(serde::Deserialize, Debug, PartialEq)]
        struct OldTurn { kind: OldKind, text: String }
        let old: Vec<OldTurn> = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(old[0], OldTurn { kind: OldKind::Tool, text: "Interrupted".into() });
        let back: Vec<Turn> = serde_json::from_value(json).unwrap();
        assert_eq!(back, vec![turn(TurnKind::Notice, "Interrupted"), turn(TurnKind::User, "hi")]);
    }

    fn numbered(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_tool_turn_carries_its_output_diff_and_counts_on_the_wire() {
        let mut edit = Turn::new(TurnKind::Tool, "Edit(/x/a.rs)".into());
        edit.set_diff(vec![DiffLine::new(DiffOp::Del, Some(3), "b"), DiffLine::new(DiffOp::Add, Some(3), "c")]);
        let mut bash = Turn::new(TurnKind::Tool, "Bash(false)".into());
        bash.set_output("boom\n");
        bash.is_error = true;
        let json = serde_json::to_value(vec![edit.clone(), bash.clone()]).unwrap();
        assert_eq!(json, serde_json::json!([
            {"kind": "tool", "text": "Edit(/x/a.rs)", "diff": [{"op": "del", "line": 3, "text": "b"}, {"op": "add", "line": 3, "text": "c"}], "added": 1, "removed": 1},
            {"kind": "tool", "text": "Bash(false)", "output": "boom", "outputLines": 1, "isError": true},
        ]));
        let back: Vec<Turn> = serde_json::from_value(json).unwrap();
        assert_eq!(back, vec![edit, bash]);
    }

    #[test]
    fn an_older_peers_turns_read_without_tool_details_and_ours_read_on_an_older_peer() {
        let old: Vec<Turn> = serde_json::from_value(serde_json::json!([{"kind": "tool", "text": "Bash: ls"}])).unwrap();
        assert_eq!(old, vec![Turn::new(TurnKind::Tool, "Bash: ls".into())]);
        // 0.24's Turn: kind and text only, unknown fields ignored.
        #[derive(serde::Deserialize, Debug, PartialEq)]
        struct OldTurn { kind: String, text: String }
        let mut t = Turn::new(TurnKind::Tool, "Bash(ls)".into());
        t.set_output("a.rs");
        let seen: Vec<OldTurn> = serde_json::from_value(serde_json::to_value(vec![t]).unwrap()).unwrap();
        assert_eq!(seen, vec![OldTurn { kind: "tool".into(), text: "Bash(ls)".into() }]);
    }

    #[test]
    fn output_keeps_its_first_200_lines_and_the_whole_count() {
        let mut t = Turn::new(TurnKind::Tool, "Bash(seq 250)".into());
        t.set_output(&format!("{}\n\n", numbered(250)));
        assert_eq!(t.output.as_deref(), Some(numbered(TOOL_OUTPUT_LINES).as_str()));
        assert_eq!(t.output_lines, 250);
        t.set_output("  \n\n");
        assert_eq!((t.output.as_deref(), t.output_lines), (None, 0), "a blank result is none");
        t.set_output("a\r\nb\r\n");
        assert_eq!((t.output.as_deref(), t.output_lines), (Some("a\nb"), 2), "Windows line ends count once");
    }

    #[test]
    fn a_very_long_line_is_clipped_and_still_counts_once() {
        let mut t = Turn::new(TurnKind::Tool, "Bash(cat min.js)".into());
        t.set_output(&"é".repeat(30_000));
        assert_eq!(t.output_lines, 1);
        assert_eq!(t.output.as_deref(), Some(format!("{}…", "é".repeat(TOOL_LINE_MAX_CHARS)).as_str()));
        assert_eq!(cap_lines(&format!("short\n{}", "x".repeat(2_001)), 10), (format!("short\n{}…", "x".repeat(2_000)), 2));
        assert_eq!(cap_lines(&"x".repeat(2_000), 10), ("x".repeat(2_000), 1), "a line at the limit is whole");
        let sent = for_remote(vec![t.clone()]);
        assert_eq!(sent[0].output, t.output, "clipping twice changes nothing");
        let mut w = Turn::new(TurnKind::Tool, "Write(/x/min.js)".into());
        w.set_diff(crate::diff::numbered_additions(&format!("a\n{}", "y".repeat(5_000))));
        let d = w.diff.unwrap();
        assert_eq!((d[0].text.as_str(), d[1].text.clone()), ("a", format!("{}…", "y".repeat(TOOL_LINE_MAX_CHARS))));
        assert_eq!((w.added, w.removed), (2, 0));
    }

    #[test]
    fn a_diff_keeps_200_lines_and_counts_them_all() {
        let mut t = Turn::new(TurnKind::Tool, "Write(/x/big.txt)".into());
        t.set_diff(crate::diff::numbered_additions(&numbered(300)));
        assert_eq!(t.diff.as_ref().unwrap().len(), TOOL_OUTPUT_LINES);
        assert_eq!((t.added, t.removed), (300, 0));
    }

    #[test]
    fn a_history_for_another_machine_carries_40_lines_and_the_whole_counts() {
        let mut out = Turn::new(TurnKind::Tool, "Bash(seq 250)".into());
        out.set_output(&numbered(250));
        let mut edit = Turn::new(TurnKind::Tool, "Write(/x/big.txt)".into());
        edit.set_diff(crate::diff::numbered_additions(&numbered(100)));
        let plain = Turn::new(TurnKind::User, "hi".into());
        let sent = for_remote(vec![out, edit, plain.clone()]);
        assert_eq!(sent[0].output.as_deref(), Some(numbered(REMOTE_OUTPUT_LINES).as_str()));
        assert_eq!(sent[0].output_lines, 250, "the page still says how many lines there were");
        assert_eq!(sent[1].diff.as_ref().unwrap().len(), REMOTE_OUTPUT_LINES);
        assert_eq!((sent[1].added, sent[1].removed), (100, 0));
        assert_eq!(sent[2], plain);
    }

    const ASK_TS: &str = "2026-10-28T13:01:14.734Z";

    fn ask_line() -> String {
        format!(r#"{{"type":"assistant","message":{{"model":"claude-opus-5","stop_reason":"end_turn","content":[{{"type":"text","text":"Which way? A or B."}}]}},"timestamp":"{ASK_TS}"}}"#)
    }

    fn the_ask() -> TurnEnd {
        TurnEnd { at_ms: crate::codex::ms_of(ASK_TS).unwrap(), text: "Which way? A or B.".into() }
    }

    #[test]
    fn the_turn_end_is_the_last_end_turn_message_with_its_text_and_time() {
        let text = [
            r#"{"type":"user","message":{"content":"go"},"timestamp":"2026-10-28T13:00:00.000Z"}"#.to_string(),
            ask_line(),
            r#"{"type":"system","subtype":"compact_boundary"}"#.to_string(),
            r#"{"type":"user","isCompactSummary":true,"isVisibleInTranscriptOnly":true,"message":{"content":"This session is being continued"}}"#.to_string(),
        ]
        .join("\n");
        assert_eq!(parse_tail(&text).turn_end, Some(the_ask()));
    }

    #[test]
    fn an_end_turn_with_no_text_of_its_own_takes_the_last_text_before_it() {
        let text = [
            r#"{"type":"assistant","message":{"stop_reason":"tool_use","content":[{"type":"text","text":"Shall I proceed?"},{"type":"tool_use","id":"t1","name":"Bash","input":{}}]},"timestamp":"2026-10-28T13:00:00.000Z"}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
            r#"{"type":"assistant","message":{"stop_reason":"end_turn","content":[]},"timestamp":"2026-10-28T13:00:05.000Z"}"#,
        ]
        .join("\n");
        let end = parse_tail(&text).turn_end.unwrap();
        assert_eq!(end.text, "Shall I proceed?");
        assert_eq!(end.at_ms, crate::codex::ms_of("2026-10-28T13:00:05.000Z").unwrap());
        let none = r#"{"type":"assistant","message":{"stop_reason":"end_turn","content":[]},"timestamp":"2026-10-28T13:00:05.000Z"}"#;
        assert_eq!(parse_tail(none).turn_end, None);
    }

    #[test]
    fn a_user_prompt_after_the_turn_clears_the_turn_end() {
        let ask = ask_line();
        let with = |rec: &str| parse_tail(&format!("{ask}\n{rec}\n")).turn_end;
        assert_eq!(with(r#"{"type":"user","message":{"content":"B please"}}"#), None);
        assert_eq!(with(r#"{"type":"user","message":{"content":[{"type":"text","text":"B please"}]}}"#), None);
        assert_eq!(with(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"x","content":"ok"}]}}"#), Some(the_ask()));
        assert_eq!(with(r#"{"type":"user","isMeta":true,"message":{"content":"<system-reminder>"}}"#), Some(the_ask()));
        assert_eq!(with(r#"{"type":"user","isSidechain":true,"message":{"content":"sub-agent prompt"}}"#), Some(the_ask()));
        assert_eq!(with(r#"{"type":"user","isCompactSummary":true,"message":{"content":"summary"}}"#), Some(the_ask()));
    }

    #[test]
    fn a_turn_that_did_not_end_on_text_has_no_turn_end() {
        let tool_use = r#"{"type":"assistant","message":{"stop_reason":"tool_use","content":[{"type":"text","text":"Let me look."},{"type":"tool_use","id":"t","name":"Read","input":{}}]},"timestamp":"2026-10-28T13:01:14.734Z"}"#;
        assert_eq!(parse_tail(tool_use).turn_end, None);
        let synthetic = r#"{"type":"assistant","message":{"model":"<synthetic>","stop_reason":"end_turn","content":[{"type":"text","text":"[Request interrupted by user]"}]},"timestamp":"2026-10-28T13:01:14.734Z"}"#;
        assert_eq!(parse_tail(synthetic).turn_end, None);
        let sidechain = ask_line().replace(r#"{"type":"assistant""#, r#"{"type":"assistant","isSidechain":true"#);
        assert_eq!(parse_tail(&sidechain).turn_end, None);
    }

    #[test]
    fn read_last_turn_reads_back_past_megabytes_of_compaction_records() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.jsonl");
        let filler = format!(r#"{{"type":"attachment","attachment":{{"content":"{}"}}}}"#, "x".repeat(100_000));
        let summary = r#"{"type":"user","isCompactSummary":true,"isVisibleInTranscriptOnly":true,"message":{"content":"This session is being continued"}}"#;
        let mut body = format!("{}\n", ask_line());
        for _ in 0..8 {
            body.push_str(&filler);
            body.push('\n');
        }
        body.push_str(summary);
        body.push('\n');
        std::fs::write(&p, body).unwrap();

        assert!(std::fs::metadata(&p).unwrap().len() > 2 * TAIL_BYTES);
        assert_eq!(read_tail(&p, TAIL_BYTES).turn_end, None);
        let t = read_last_turn(&p);
        assert_eq!(t.turn_end, Some(the_ask()));
        assert_eq!(t.last_assistant_text.as_deref(), Some("Which way? A or B."));
        assert_eq!(TailCache::default().get(&p), t);
    }

    #[test]
    fn a_sidechain_record_does_not_stop_the_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.jsonl");
        let filler = format!(r#"{{"type":"attachment","attachment":{{"content":"{}"}}}}"#, "x".repeat(100_000));
        let side = r#"{"type":"assistant","isSidechain":true,"message":{"stop_reason":"tool_use","content":[{"type":"tool_use","id":"t","name":"Read","input":{}}]}}"#;
        let mut body = format!("{}\n", ask_line());
        for _ in 0..8 {
            body.push_str(&filler);
            body.push('\n');
        }
        body.push_str(side);
        body.push('\n');
        std::fs::write(&p, body).unwrap();

        assert_eq!(read_last_turn(&p).turn_end, Some(the_ask()));
    }

    #[test]
    fn read_last_turn_does_not_widen_past_a_working_turn_of_tool_calls() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.jsonl");
        let call = r#"{"type":"assistant","message":{"stop_reason":"tool_use","content":[{"type":"tool_use","id":"t","name":"Read","input":{}}]}}"#;
        let result = format!(r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t","content":"{}"}}]}}}}"#, "x".repeat(20_000));
        let mut body = format!("{}\n", ask_line());
        for _ in 0..20 {
            body.push_str(&format!("{call}\n{result}\n"));
        }
        std::fs::write(&p, body).unwrap();

        assert!(std::fs::metadata(&p).unwrap().len() > TAIL_BYTES + 100_000);
        let t = read_last_turn(&p);
        assert_eq!(t.last_assistant_text, None, "the window held assistant records: no wider read");
        assert_eq!(t, read_tail(&p, TAIL_BYTES));
    }
}
