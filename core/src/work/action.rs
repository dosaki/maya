//! The action item: one thing the user has to do, how it changes (every
//! change is an operation with its own id) and when it is forgotten.

use crate::model::Harness;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Closed items are forgotten this long after they closed.
pub const ITEM_TTL_MS: u64 = 7 * 86_400_000;
/// An item done within this long still shows, and a recent mark is kept this long.
pub const DONE_SHOWN_MS: u64 = 86_400_000;
const TITLE_MAX: usize = 200;
const DETAIL_MAX: usize = 4096;
const LINK_MAX: usize = 2048;
const APPLIED_MAX: usize = 500;

/// Where an item came from: the agent session that added it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// The name of the Maya it was added on.
    pub machine: String,
    pub dir: String,
    pub harness: Harness,
    /// The agent's session id.
    #[serde(default)]
    pub session: Option<String>,
    /// The card's label when it was added.
    #[serde(default)]
    pub label: Option<String>,
}

/// Who did something: the user, Maya, or an agent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CreatedBy {
    You,
    Maya,
    #[serde(rename_all = "camelCase")]
    Agent {
        harness: Harness,
        #[serde(default)]
        label: Option<String>,
    },
}

/// How an item was closed.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CloseHow {
    Done,
    Deleted,
}

/// When, how and by whom an item was closed.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Closed {
    pub how: CloseHow,
    pub by: CreatedBy,
    pub at: u64,
}

/// One thing to do.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", from = "StoredItem")]
pub struct ActionItem {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub source: Option<Source>,
    pub created_by: CreatedBy,
    /// Who wrote the title as it stands: its author, or whoever last
    /// changed it. Only a title of the user's or Maya's is her own words.
    pub title_by: CreatedBy,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(default)]
    pub closed: Option<Closed>,
    /// When it is due, in unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<u64>,
}

impl ActionItem {
    /// The title is the user's or Maya's words, not an agent's.
    pub fn title_trusted(&self) -> bool {
        matches!(self.title_by, CreatedBy::You | CreatedBy::Maya)
    }
}

/// An item as written: a file or a main from before `titleBy` reads with
/// the title its author's.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredItem {
    id: String,
    title: String,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    link: Option<String>,
    #[serde(default)]
    source: Option<Source>,
    created_by: CreatedBy,
    #[serde(default)]
    title_by: Option<CreatedBy>,
    created_at: u64,
    updated_at: u64,
    #[serde(default)]
    closed: Option<Closed>,
    #[serde(default)]
    due: Option<u64>,
}

impl From<StoredItem> for ActionItem {
    fn from(s: StoredItem) -> Self {
        let title_by = s.title_by.unwrap_or_else(|| s.created_by.clone());
        ActionItem { id: s.id, title: s.title, detail: s.detail, link: s.link, source: s.source, created_by: s.created_by, title_by, created_at: s.created_at, updated_at: s.updated_at, closed: s.closed, due: s.due }
    }
}

/// Where an MCP call came from, for the local Maya to turn into a Source.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Origin {
    pub pid: u32,
    pub cwd: String,
}

/// What an operation does. In an edit, `None` leaves a field as it is and
/// `Some(None)` clears it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum OpKind {
    #[serde(rename_all = "camelCase")]
    Add {
        title: String,
        #[serde(default)]
        detail: Option<String>,
        #[serde(default)]
        link: Option<String>,
        #[serde(default)]
        source: Option<Source>,
        /// Who wrote the title, when not `by` (a hand-over of an item an
        /// agent retitled). Only ever makes the title less trusted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title_by: Option<CreatedBy>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        due: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    Edit {
        item: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "double_option")]
        detail: Option<Option<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "double_option")]
        link: Option<Option<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "double_option")]
        due: Option<Option<u64>>,
    },
    #[serde(rename_all = "camelCase")]
    Close { item: String, how: CloseHow },
    #[serde(rename_all = "camelCase")]
    Reopen { item: String },
}

/// Tells a field that is absent (leave it) from one that is null (clear it).
fn double_option<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

/// One change to the list, with an id so applying it twice changes nothing.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Op {
    pub id: String,
    pub at: u64,
    pub by: CreatedBy,
    pub kind: OpKind,
    #[serde(default)]
    pub origin: Option<Origin>,
}

/// What Maya noticed was finished by itself, kept for a day.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RecentKind {
    Review,
    MyPr,
    Deployment,
}

/// A line the lists showed that has since been finished.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RecentDone {
    pub kind: RecentKind,
    pub key: String,
    pub title: String,
    pub line: String,
    pub why: String,
    pub at: u64,
}

/// The file the main Maya keeps.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkFile {
    pub version: u32,
    #[serde(default)]
    pub items: Vec<ActionItem>,
    /// The ids of the last operations applied.
    #[serde(default)]
    pub applied: Vec<String>,
    #[serde(default)]
    pub recent: Vec<RecentDone>,
    /// The items are an assistant's copy of its main's list. False for a
    /// Maya's own list, which it hands to its first main when it joins one.
    #[serde(default)]
    pub mirrored: bool,
}

impl Default for WorkFile {
    fn default() -> Self {
        WorkFile { version: 1, items: vec![], applied: vec![], recent: vec![], mirrored: false }
    }
}

fn check_link(link: &str) -> bool {
    let lower = link.to_ascii_lowercase();
    ["http://", "https://"].iter().any(|s| lower.starts_with(s) && lower.len() > s.len())
}

/// Checks the limits on a title, a detail and a link.
pub fn validate(title: &str, detail: Option<&str>, link: Option<&str>) -> Result<(), String> {
    let n = title.trim().chars().count();
    if n == 0 || n > TITLE_MAX {
        return Err(format!("the title needs 1 to {TITLE_MAX} characters"));
    }
    if detail.is_some_and(|d| d.len() > DETAIL_MAX) {
        return Err(format!("the detail is over {DETAIL_MAX} bytes"));
    }
    if link.is_some_and(|l| !check_link(l)) {
        return Err("the link must be an http or https address".into());
    }
    if link.is_some_and(|l| l.len() > LINK_MAX) {
        return Err(format!("the link is over {LINK_MAX} bytes"));
    }
    Ok(())
}

const NO_SUCH_ITEM: &str = "no such action item";

fn find<'a>(file: &'a mut WorkFile, id: &str) -> Result<&'a mut ActionItem, String> {
    file.items.iter_mut().find(|i| i.id == id).ok_or_else(|| NO_SUCH_ITEM.to_string())
}

/// The less trusted of two authors of a title: an agent's words over the
/// user's or Maya's.
fn less_trusted(a: &CreatedBy, b: Option<&CreatedBy>) -> CreatedBy {
    match b {
        Some(b @ CreatedBy::Agent { .. }) if !matches!(a, CreatedBy::Agent { .. }) => b.clone(),
        _ => a.clone(),
    }
}

/// Applies an operation and returns the item it touched. An operation
/// already applied changes nothing and returns the item as it is. An Add is
/// known by its item (it takes the op's id), never by `applied` alone: an
/// earlier op of another kind that took the same id does not stand in for it.
pub fn apply(file: &mut WorkFile, op: &Op, now: u64) -> Result<ActionItem, String> {
    let item_of = match &op.kind {
        OpKind::Add { .. } => None,
        OpKind::Edit { item, .. } | OpKind::Close { item, .. } | OpKind::Reopen { item } => Some(item),
    };
    if let Some(id) = item_of.filter(|_| file.applied.contains(&op.id)) {
        return find(file, id).map(|i| i.clone());
    }
    let item = match &op.kind {
        OpKind::Add { title, detail, link, source, title_by, due } => {
            // Its id may have rolled out of `applied`; the item is still there.
            if let Some(existing) = file.items.iter().find(|i| i.id == op.id) {
                return Ok(existing.clone());
            }
            validate(title, detail.as_deref(), link.as_deref())?;
            // The item takes the operation's id, so a repeat finds it again.
            let item = ActionItem {
                id: op.id.clone(),
                title: title.trim().to_string(),
                detail: detail.clone(),
                link: link.clone(),
                source: source.clone(),
                created_by: op.by.clone(),
                title_by: less_trusted(&op.by, title_by.as_ref()),
                created_at: now,
                updated_at: now,
                closed: None,
                due: *due,
            };
            file.items.push(item.clone());
            item
        }
        OpKind::Edit { item, title, detail, link, due } => {
            let current = find(file, item)?;
            let new_title = title.as_deref().unwrap_or(&current.title);
            let new_detail = detail.as_ref().map_or(current.detail.as_deref(), |d| d.as_deref());
            let new_link = link.as_ref().map_or(current.link.as_deref(), |l| l.as_deref());
            validate(new_title, new_detail, new_link)?;
            let (new_title, new_detail, new_link) = (new_title.trim().to_string(), new_detail.map(String::from), new_link.map(String::from));
            // A changed title is its editor's words; an agent that only
            // touches the title, even unchanged, makes it an agent's too.
            if new_title != current.title || (title.is_some() && matches!(op.by, CreatedBy::Agent { .. })) {
                current.title_by = op.by.clone();
            }
            current.title = new_title;
            current.detail = new_detail;
            current.link = new_link;
            if let Some(d) = due {
                current.due = *d;
            }
            current.updated_at = now;
            current.clone()
        }
        OpKind::Close { item, how } => {
            let current = find(file, item)?;
            current.closed = Some(Closed { how: *how, by: op.by.clone(), at: now });
            current.updated_at = now;
            current.clone()
        }
        OpKind::Reopen { item } => {
            let current = find(file, item)?;
            current.closed = None;
            current.updated_at = now;
            current.clone()
        }
    };
    file.applied.push(op.id.clone());
    Ok(item)
}

/// Forgets closed items after a week, recent marks after a day, and all but
/// the last 500 operation ids.
pub fn purge(file: &mut WorkFile, now: u64) {
    file.items.retain(|i| i.closed.as_ref().is_none_or(|c| now.saturating_sub(c.at) <= ITEM_TTL_MS));
    file.recent.retain(|r| now.saturating_sub(r.at) <= DONE_SHOWN_MS);
    if file.applied.len() > APPLIED_MAX {
        let extra = file.applied.len() - APPLIED_MAX;
        file.applied.drain(..extra);
    }
}

/// The open items, and the ones done within the last day.
pub fn open_and_recently_done(file: &WorkFile, now: u64) -> Vec<ActionItem> {
    file.items
        .iter()
        .filter(|i| match &i.closed {
            None => true,
            Some(c) => c.how == CloseHow::Done && now.saturating_sub(c.at) <= DONE_SHOWN_MS,
        })
        .cloned()
        .collect()
}

/// What an assistant's page and commands say when its main sent no `CAP_WORK`.
pub const WORK_TOO_OLD: &str = "Your main Maya is too old for My Work.";
/// What an assistant (a computer or the phone) shows while it is away
/// from its main and has only the last list the main sent.
pub const LAST_LIST: &str = "Not connected to the main Maya; this is the last list it sent.";
/// What Approve or Reject says on an assistant its main does not let mirror.
pub const ON_THE_MAIN: &str = "Answer it on the main.";

/// How a notification names who added an item: the card's label, else the
/// agent's name.
pub fn agent_label(by: &CreatedBy) -> String {
    match by {
        CreatedBy::Agent { label: Some(l), .. } if !l.trim().is_empty() => l.trim().to_string(),
        CreatedBy::Agent { harness: Harness::Other, .. } => "An agent".into(),
        CreatedBy::Agent { harness, .. } => crate::launch::label(*harness).into(),
        CreatedBy::You => "You".into(),
        CreatedBy::Maya => "Maya".into(),
    }
}

/// The agents' new items of one refresh, as one announcement: the item
/// when one came, else how many, so a burst raises one banner.
#[derive(Debug, PartialEq)]
pub enum Added<'a> {
    One(&'a ActionItem),
    Several(usize),
}

impl Added<'_> {
    /// The banner's title.
    pub fn headline(&self) -> String {
        match self {
            Added::One(item) => format!("{} added an action item", agent_label(&item.created_by)),
            Added::Several(n) => format!("{n} action items added by your agents"),
        }
    }

    /// The spoken line.
    pub fn spoken(&self) -> String {
        match self {
            Added::One(item) => format!("{} added: {}", agent_label(&item.created_by), item.title),
            Added::Several(_) => self.headline(),
        }
    }
}

/// How to announce `fresh` (from `unseen_agent_items`); none when empty.
pub fn added(fresh: &[ActionItem]) -> Option<Added<'_>> {
    match fresh {
        [] => None,
        [one] => Some(Added::One(one)),
        many => Some(Added::Several(many.len())),
    }
}

/// The agents' open items in `actions` not seen before, to announce; every
/// item is seen after.
pub fn unseen_agent_items(seen: &mut HashSet<String>, actions: &[ActionItem]) -> Vec<ActionItem> {
    actions.iter().filter(|i| seen.insert(i.id.clone()) && matches!(i.created_by, CreatedBy::Agent { .. }) && i.closed.is_none()).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400_000;

    fn by_agent(id: &str, harness: Harness, label: Option<&str>) -> ActionItem {
        ActionItem { id: id.into(), title: id.into(), detail: None, link: None, source: None, created_by: CreatedBy::Agent { harness, label: label.map(String::from) }, title_by: CreatedBy::Agent { harness, label: label.map(String::from) }, created_at: 1, updated_at: 1, closed: None, due: None }
    }

    #[test]
    fn an_agent_is_named_by_its_label_else_its_kind() {
        let label = |by: CreatedBy| agent_label(&by);
        assert_eq!(label(CreatedBy::Agent { harness: Harness::Codex, label: Some(" Codex in hexgrid ".into()) }), "Codex in hexgrid");
        assert_eq!(label(CreatedBy::Agent { harness: Harness::Codex, label: Some("  ".into()) }), "Codex");
        assert_eq!(label(CreatedBy::Agent { harness: Harness::ClaudeCode, label: None }), "Claude Code");
        assert_eq!(label(CreatedBy::Agent { harness: Harness::Other, label: None }), "An agent");
        assert_eq!(label(CreatedBy::You), "You");
        assert_eq!(label(CreatedBy::Maya), "Maya");
    }

    #[test]
    fn only_an_agents_open_item_not_seen_before_is_news() {
        let mut seen = HashSet::from(["old".to_string()]);
        let mut closed = by_agent("closed", Harness::Codex, None);
        closed.closed = Some(Closed { how: CloseHow::Done, by: CreatedBy::You, at: 2 });
        let mut mine = by_agent("mine", Harness::Codex, None);
        mine.created_by = CreatedBy::You;
        let items = [by_agent("old", Harness::Codex, None), by_agent("new", Harness::Codex, None), closed, mine];
        let fresh: Vec<String> = unseen_agent_items(&mut seen, &items).into_iter().map(|i| i.id).collect();
        assert_eq!(fresh, ["new"]);
        assert_eq!(seen.len(), 4, "every item is seen after");
        assert!(unseen_agent_items(&mut seen, &items).is_empty(), "once");
    }

    #[test]
    fn several_new_items_are_one_announcement() {
        assert_eq!(added(&[]), None);
        let one = [by_agent("a", Harness::Codex, Some("coral"))];
        let a = added(&one).unwrap();
        assert_eq!((a.headline(), a.spoken()), ("coral added an action item".to_string(), "coral added: a".to_string()));
        let three = [by_agent("a", Harness::Codex, None), by_agent("b", Harness::Codex, None), by_agent("c", Harness::Other, None)];
        let a = added(&three).unwrap();
        assert_eq!(a, Added::Several(3));
        assert_eq!((a.headline(), a.spoken()), ("3 action items added by your agents".to_string(), "3 action items added by your agents".to_string()));
    }

    fn op(id: &str, at: u64, kind: OpKind) -> Op {
        Op { id: id.into(), at, by: CreatedBy::You, kind, origin: None }
    }
    fn add(id: &str, title: &str) -> Op {
        op(id, 1_000, OpKind::Add { title: title.into(), detail: None, link: None, source: None, title_by: None, due: None })
    }
    fn file() -> WorkFile {
        WorkFile::default()
    }
    fn edit(id: &str, item: &str, title: Option<&str>, detail: Option<Option<&str>>, link: Option<Option<&str>>) -> Op {
        op(
            id,
            2_000,
            OpKind::Edit {
                item: item.into(),
                title: title.map(Into::into),
                detail: detail.map(|d| d.map(Into::into)),
                link: link.map(|l| l.map(Into::into)),
                due: None,
            },
        )
    }

    #[test]
    fn a_redelivered_add_after_applied_rolls_over_finds_its_item() {
        let mut f = file();
        let first = apply(&mut f, &add("op1", "Once"), 5_000).unwrap();
        f.applied.clear();
        let again = apply(&mut f, &add("op1", "Once"), 9_000).unwrap();
        assert_eq!(f.items.len(), 1);
        assert_eq!(again, first);
    }

    #[test]
    fn add_makes_an_item() {
        let mut f = file();
        let item = apply(&mut f, &add("op1", "Rotate the token"), 5_000).unwrap();
        assert_eq!(item.title, "Rotate the token");
        assert_eq!((item.created_at, item.updated_at), (5_000, 5_000));
        assert_eq!(item.closed, None);
        assert_eq!(f.items, vec![item]);
        assert_eq!(f.applied, vec!["op1".to_string()]);
    }

    #[test]
    fn a_repeated_op_is_applied_once() {
        let mut f = file();
        let o = add("op1", "Once");
        let first = apply(&mut f, &o, 5_000).unwrap();
        let second = apply(&mut f, &o, 9_000).unwrap();
        assert_eq!(f.items.len(), 1);
        assert_eq!(first, second);
        assert_eq!(f.applied.len(), 1);
    }

    #[test]
    fn limits() {
        assert!(validate("", None, None).is_err());
        assert!(validate("   ", None, None).is_err());
        assert!(validate(&"a".repeat(201), None, None).is_err());
        assert!(validate(&"a".repeat(200), None, None).is_ok());
        assert!(validate("t", Some(&"a".repeat(4097)), None).is_err());
        assert!(validate("t", Some(&"a".repeat(4096)), None).is_ok());
        assert!(validate("t", None, Some("javascript:alert(1)")).is_err());
        assert!(validate("t", None, Some("ftp://x")).is_err());
        assert!(validate("t", None, Some("https://coral.example.com")).is_ok());
        assert!(validate("t", None, Some("HTTP://coral.example.com")).is_ok());
        let long = format!("https://x.io/{}", "a".repeat(2048));
        assert!(validate("t", None, Some(&long[..2048])).is_ok());
        assert!(validate("t", None, Some(&long[..2049])).unwrap_err().contains("2048"));
        let mut f = file();
        assert!(apply(&mut f, &add("op1", "  "), 1).is_err());
        assert!(f.items.is_empty() && f.applied.is_empty());
    }

    #[test]
    fn edit_close_reopen() {
        let mut f = file();
        let o = op("a", 1_000, OpKind::Add { title: "T".into(), detail: Some("d".into()), link: Some("https://x.io".into()), source: None, title_by: None, due: None });
        let id = apply(&mut f, &o, 1_000).unwrap().id;

        let e = apply(&mut f, &edit("e1", &id, Some("New"), Some(None), None), 2_000).unwrap();
        assert_eq!((e.title.as_str(), e.detail.clone(), e.link.as_deref(), e.updated_at), ("New", None, Some("https://x.io"), 2_000));

        let c = apply(&mut f, &op("c1", 3_000, OpKind::Close { item: id.clone(), how: CloseHow::Done }), 3_000).unwrap();
        let closed = c.closed.unwrap();
        assert_eq!((closed.how, closed.at), (CloseHow::Done, 3_000));

        let r = apply(&mut f, &op("r1", 4_000, OpKind::Reopen { item: id.clone() }), 4_000).unwrap();
        assert_eq!(r.closed, None);

        apply(&mut f, &op("c2", 5_000, OpKind::Close { item: id.clone(), how: CloseHow::Deleted }), 5_000).unwrap();
        assert_eq!(f.items[0].closed.as_ref().unwrap().how, CloseHow::Deleted);
        let r = apply(&mut f, &op("r2", 6_000, OpKind::Reopen { item: id }), 6_000).unwrap();
        assert_eq!(r.closed, None);
    }

    #[test]
    fn unknown_item_is_an_error() {
        let mut f = file();
        let want = Err("no such action item".to_string());
        assert_eq!(apply(&mut f, &edit("e", "nope", Some("x"), None, None), 1), want);
        assert_eq!(apply(&mut f, &op("c", 1, OpKind::Close { item: "nope".into(), how: CloseHow::Done }), 1), want);
        assert_eq!(apply(&mut f, &op("r", 1, OpKind::Reopen { item: "nope".into() }), 1), want);
        assert!(f.applied.is_empty());
    }

    #[test]
    fn whoever_changes_the_title_is_its_author() {
        let mut f = file();
        let id = apply(&mut f, &add("a", "Call Sam"), 1_000).unwrap().id;
        assert!(f.items[0].title_trusted());
        let agent = CreatedBy::Agent { harness: Harness::Codex, label: None };
        // An agent's edit of the detail leaves the title the user's.
        apply(&mut f, &Op { by: agent.clone(), ..edit("e1", &id, None, Some(Some("why")), None) }, 2_000).unwrap();
        assert!(f.items[0].title_trusted());
        // Its edit of the title makes it an agent's, even unchanged.
        apply(&mut f, &Op { by: agent.clone(), ..edit("e2", &id, Some("Call Sam"), None, None) }, 3_000).unwrap();
        assert_eq!(f.items[0].title_by, agent);
        assert!(!f.items[0].title_trusted());
        // The user's form sends the title as it stands: still the agent's.
        apply(&mut f, &edit("e3", &id, Some("Call Sam"), None, None), 4_000).unwrap();
        assert!(!f.items[0].title_trusted());
        // The user rewriting it makes it theirs again.
        apply(&mut f, &edit("e4", &id, Some("Call Sam today"), None, None), 5_000).unwrap();
        assert!(f.items[0].title_trusted());
    }

    #[test]
    fn an_add_carries_a_less_trusted_title_author_never_a_more_trusted_one() {
        let agent = CreatedBy::Agent { harness: Harness::Codex, label: None };
        let with = |by: CreatedBy, title_by: Option<CreatedBy>| Op { by, ..op("x", 1, OpKind::Add { title: "T".into(), detail: None, link: None, source: None, title_by, due: None }) };
        let mut f = file();
        assert_eq!(apply(&mut f, &with(CreatedBy::You, Some(agent.clone())), 1).unwrap().title_by, agent);
        let mut f = file();
        assert_eq!(apply(&mut f, &with(agent.clone(), Some(CreatedBy::You)), 1).unwrap().title_by, agent, "an agent cannot vouch for itself");
        let mut f = file();
        assert_eq!(apply(&mut f, &with(CreatedBy::Maya, Some(CreatedBy::You)), 1).unwrap().title_by, CreatedBy::Maya);
    }

    #[test]
    fn an_add_is_applied_even_when_another_op_took_its_id_first() {
        let mut f = file();
        let id = apply(&mut f, &add("a", "Other"), 1).unwrap().id;
        // An agent guesses the id the next add will carry and spends it on an edit.
        apply(&mut f, &Op { by: CreatedBy::Agent { harness: Harness::Other, label: None }, ..edit("next", &id, Some("x"), None, None) }, 2).unwrap();
        assert!(f.applied.contains(&"next".to_string()));
        let item = apply(&mut f, &add("next", "Mine"), 3).unwrap();
        assert_eq!((item.id.as_str(), item.title.as_str()), ("next", "Mine"));
        assert_eq!(f.items.len(), 2);
    }

    #[test]
    fn an_item_saved_before_title_by_reads_with_its_authors_title() {
        let old = r#"{"id":"a","title":"T","createdBy":{"kind":"agent","harness":"codex"},"createdAt":1,"updatedAt":1}"#;
        let item: ActionItem = serde_json::from_str(old).unwrap();
        assert_eq!(item.title_by, item.created_by);
        assert!(!item.title_trusted());
        let text = serde_json::to_string(&item).unwrap();
        assert!(text.contains(r#""titleBy":{"kind":"agent""#), "{text}");
        assert_eq!(serde_json::from_str::<ActionItem>(&text).unwrap(), item);
    }

    #[test]
    fn last_edit_wins() {
        let mut f = file();
        let id = apply(&mut f, &add("a", "T"), 1_000).unwrap().id;
        apply(&mut f, &edit("e1", &id, Some("First"), None, None), 2_000).unwrap();
        apply(&mut f, &edit("e2", &id, Some("Second"), None, None), 3_000).unwrap();
        assert_eq!(f.items[0].title, "Second");
    }

    #[test]
    fn an_add_and_an_edit_carry_the_due_time() {
        let mut f = file();
        let added = op("a1", 1_000, OpKind::Add { title: "Call".into(), detail: None, link: None, source: None, title_by: None, due: Some(5_000) });
        let item = apply(&mut f, &added, 1_000).unwrap();
        assert_eq!(item.due, Some(5_000));
        let id = item.id;
        let with = |n: &str, due| op(n, 2_000, OpKind::Edit { item: id.clone(), title: None, detail: None, link: None, due });
        assert_eq!(apply(&mut f, &with("e1", Some(Some(9_000))), 2_000).unwrap().due, Some(9_000));
        assert_eq!(apply(&mut f, &with("e2", None), 3_000).unwrap().due, Some(9_000));
        assert_eq!(apply(&mut f, &with("e3", Some(None)), 4_000).unwrap().due, None);
    }

    #[test]
    fn an_edit_reads_due_absent_null_and_a_number() {
        let kind = |j: &str| serde_json::from_str::<OpKind>(j).unwrap();
        assert!(matches!(kind(r#"{"op":"edit","item":"x"}"#), OpKind::Edit { due: None, .. }));
        assert!(matches!(kind(r#"{"op":"edit","item":"x","due":null}"#), OpKind::Edit { due: Some(None), .. }));
        assert!(matches!(kind(r#"{"op":"edit","item":"x","due":7}"#), OpKind::Edit { due: Some(Some(7)), .. }));
    }

    #[test]
    fn an_item_without_due_reads_and_writes_as_before() {
        let item = closed_item("a", CloseHow::Done, 1);
        let mut json = serde_json::to_value(&item).unwrap();
        assert!(json.get("due").is_none());
        json.as_object_mut().unwrap().remove("closed");
        let old: ActionItem = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(old.due, None);
        json["due"] = 42.into();
        let new: ActionItem = serde_json::from_value(json).unwrap();
        assert_eq!(new.due, Some(42));
        assert_eq!(serde_json::to_value(&new).unwrap()["due"], 42);
    }

    fn closed_item(id: &str, how: CloseHow, at: u64) -> ActionItem {
        ActionItem {
            id: id.into(),
            title: id.into(),
            detail: None,
            link: None,
            source: None,
            created_by: CreatedBy::You,
            title_by: CreatedBy::You,
            created_at: 0,
            updated_at: 0,
            closed: Some(Closed { how, by: CreatedBy::You, at }),
            due: None,
        }
    }

    #[test]
    fn purge_windows() {
        let now = 100 * DAY;
        let mut f = file();
        f.items = vec![
            closed_item("old", CloseHow::Done, now - ITEM_TTL_MS - 1),
            closed_item("fresh", CloseHow::Done, now - 6 * DAY),
        ];
        let rd = |key: &str, at: u64| RecentDone {
            kind: RecentKind::Review,
            key: key.into(),
            title: "t".into(),
            line: "l".into(),
            why: "w".into(),
            at,
        };
        f.recent = vec![rd("gone", now - DONE_SHOWN_MS - 1), rd("kept", now - DONE_SHOWN_MS)];
        f.applied = (0..600).map(|i| format!("op{i}")).collect();
        purge(&mut f, now);
        assert_eq!(f.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["fresh"]);
        assert_eq!(f.recent.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), vec!["kept"]);
        assert_eq!(f.applied.len(), 500);
        assert_eq!(f.applied[0], "op100");
        assert_eq!(f.applied[499], "op599");
    }

    #[test]
    fn recently_done_shows_for_a_day() {
        let now = 100 * DAY;
        let mut f = file();
        let open = apply(&mut f, &add("a", "Open"), 1_000).unwrap();
        f.items.push(closed_item("recent", CloseHow::Done, now - 23 * 3_600_000));
        f.items.push(closed_item("stale", CloseHow::Done, now - 25 * 3_600_000));
        f.items.push(closed_item("deleted", CloseHow::Deleted, now - 1_000));
        let shown: Vec<String> = open_and_recently_done(&f, now).into_iter().map(|i| i.id).collect();
        assert_eq!(shown, vec![open.id, "recent".to_string()]);
    }

    #[test]
    fn an_edit_tells_cleared_from_unchanged_on_the_wire() {
        let o = edit("e", "i", None, Some(None), None);
        let text = serde_json::to_string(&o).unwrap();
        assert!(text.contains(r#""op":"edit""#) && text.contains(r#""detail":null"#));
        assert_eq!(serde_json::from_str::<Op>(&text).unwrap(), o);
    }
}
