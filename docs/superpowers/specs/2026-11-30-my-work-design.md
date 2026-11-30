# My Work

A project. Approved on 2026-11-30.

## Why

What waits on the user is spread over four tabs and the board: pull
requests to review on Pull Requests, their own PRs that came back on the
same tab, deployments on Deployments, and sessions that ask something or
finished on Sessions. Things an agent finds the user must do ("rotate the
Coral token", "answer the infosec question") have no place at all: they
scroll away in a transcript. My Work puts all of it on one page, as a
to-do list the user works down, and gives agents a way to drop an item on
it.

## Goals

- A new **My Work** tab, first in the tab row. Sessions stays the
  default tab.
- The page has three sections, top to bottom:
  1. **To do**, in four groups, each hidden when empty:
     - **Action items**: a new kind of item, below.
     - **Review requested**: PRs that ask for the user's review and that
       the user has not reviewed yet (`reasons` has `review` and
       `myReview` is null).
     - **Your PRs, reviewed**: PRs assigned to the user that someone
       approved or asked changes on (`reasons` has `assigned` and
       `prReview` is `approved` or `changesRequested`).
     - **Deployments**: the runs the Deployments tab lists as waiting for
       the user (not the dismissed ones).
  2. **Awaiting decision**: the board's Awaiting cards.
  3. **Completed**: the board's Completed cards.
- The user can add an action item from the page: a title, and optionally
  a detail, a link and a folder.
- Each action item and each "Your PRs, reviewed" row has one session
  button, picked for the user:
  - **Bring up** when its session is open on the board: opens the
    session window (and focuses its terminal when it runs in one);
  - **Resume** when its session is closed but resumable;
  - **Start session** otherwise: the New session dialog, its folder and
    prompt filled in.
- Action items are shared across the user's own Mayas (the main, its
  assistants, the phone). One list, kept on the main.
- Agents add, list, edit, complete, reopen and delete action items
  through an MCP server, `maya-hook mcp`, on every machine.
- Maya adds, completes and lists action items by voice and in Chat.
- An agent adding an item raises a notification.
- The phone has the My Work tab with the same buttons.

## Non-goals

- Sharing with other people's Mayas. The item format must not rule it
  out later, but nothing here builds it.
- A count on the tab.
- Ticking off a PR or deployment row by hand: those follow the forge.
- Install buttons for Kiro, OpenCode, Grok and Antigravity. Settings
  shows their config snippet; buttons come later.
- GitLab deployments (the Deployments tab does not cover them either).
- Reordering, priorities, due dates or tags on action items.

## Anti-goals

- An agent's own task list leaking onto the user's list. The MCP tool's
  description says an item is for something the user must do or decide.
- A runaway agent wiping the list: a deleted item is kept 7 days and can
  be reopened.
- Losing an item because the main is unreachable or Maya is not running.
- Board updates growing: `Down::Work` is its own message, sent when its
  content changes, not part of `Down::Mirror`.

## The action item

`core/src/work/action.rs` (new module `core/src/work/`):

```rust
pub struct ActionItem {
    pub id: String,                 // net::protocol::new_id()
    pub title: String,              // required, 1..=200 chars after trim
    pub detail: Option<String>,     // at most 4096 bytes
    pub link: Option<String>,       // http or https URL only
    pub source: Option<Source>,
    pub created_by: CreatedBy,
    pub created_at: u64,            // epoch ms
    pub updated_at: u64,
    pub closed: Option<Closed>,
}
pub struct Source {
    pub machine: String,            // the Maya's name
    pub dir: String,
    pub harness: Harness,
    pub session: Option<String>,    // the agent's session id
    pub label: Option<String>,      // the card's label when added
}
pub enum CreatedBy { You, Maya, Agent { harness: Harness, label: Option<String> } }
pub struct Closed { pub how: CloseHow /* Done | Deleted */, pub by: CreatedBy, pub at: u64 }
```

Serialized camelCase, like the rest of the protocol. An item the user
types has no `source` unless they pick a folder (then `source.dir` and
`machine` only).

## Storage

- The main keeps `<claude_dir>/maya/actions.json`:
  `{ "version": 1, "items": [...], "applied": [<op ids, last 500>] }`.
  It is the only copy that is changed directly.
- Every other desktop Maya writes the list it gets in `Down::Work` to the
  same path, so `maya-hook mcp` can answer a list call on any machine. A
  standalone Maya is its own main.
- Written atomically (temp file in the same folder, then rename).
- Closed items are purged 7 days after `closed.at`, on start and once an
  hour.
- When `actions.json` cannot be read on start it is renamed
  `actions.json.bad`, the list starts empty, the log says so once and the
  page shows a notice naming the file.

## Operations

Every change is an operation with its own id:

```rust
pub struct Op { pub id: String, pub at: u64, pub by: CreatedBy, pub kind: OpKind, pub origin: Option<Origin> }
pub enum OpKind {
    Add { title, detail, link, source: Option<Source> },
    Edit { item: String, title: Option<String>, detail: Option<Option<String>>, link: Option<Option<String>> },
    Close { item: String, how: CloseHow },
    Reopen { item: String },
}
/// Where an MCP call came from, for the local Maya to turn into a Source.
pub struct Origin { pub pid: u32, pub cwd: String }
```

- `work::apply(list, op, now) -> Result<ActionItem, String>` is pure: it
  checks the limits, ignores an op id already in `applied` (returning
  the item as it is), errors on an unknown or purged item, and sets
  `updated_at`. The last edit wins.
- On the main, an op is applied at once, `actions.json` is saved and
  `Down::Work` is sent.
- On an assistant, an op goes up as `Up::Request { request:
  Request::Action(op) }` and the main answers with the item or an error.
  When the main is unreachable, the op stays in the inbox folder (below)
  and is sent on reconnect, oldest first.
- Reopen is the page's Undo and the way to recover a deleted item.

## The inbox

`<claude_dir>/maya/actions/inbox/`, on every desktop machine.

- A writer (the MCP server) writes `<op id>.json` (temp name, then
  rename) holding the `Op`.
- The local Maya's watcher picks up new files every tick it already runs
  (the usage-file scan), claims one by renaming it to `.claimed`, turns
  `origin` into a `source` (below), applies it or sends it up, and
  writes `<op id>.result`: `{"ok":true,"item":{…}}`, or
  `{"ok":false,"error":"…"}`. Then it deletes the `.claimed` file.
- A file that is not a valid `Op`, or breaks a limit, is moved to
  `inbox/rejected/` with a `.result` naming why; the log says so once
  per file.
- `.result` files older than 1 hour are deleted on the hourly purge.
- On an assistant with no main, a claimed op goes back to `.json` and
  waits.

## Which session an item came from

`origin.pid` is the MCP server's parent process: the agent. The local
Maya matches it to a card with the process scan the board already uses
(`registry`, `foreign`). If a card matches: `source` = this machine, the
card's dir, harness, session id and label; `created_by` =
`Agent { harness, label }`. If none matches: `source` = this machine and
`origin.cwd` only, `created_by` = `Agent { harness: Other, label: None }`.

## The MCP server

`maya-hook mcp`: a new mode of `hook/`'s binary. MCP over stdio,
JSON-RPC 2.0, protocol version `2025-06-18`, no network. It answers
`initialize`, `tools/list` and `tools/call`.

| Tool | Arguments | Returns |
|---|---|---|
| `add_action_item` | `title`, `detail?`, `link?` | the item |
| `list_action_items` | `include_closed?` (bool) | open items; with the flag, closed ones of the last 7 days too |
| `update_action_item` | `id`, `title?`, `detail?`, `link?` | the item |
| `complete_action_item` | `id` | the item |
| `reopen_action_item` | `id` | the item |
| `delete_action_item` | `id` | the item |

- Each description says: an action item is something **the user** has
  to do or decide, which the agent cannot do itself; not the agent's own
  task list.
- Writes are checked (non-empty title, limits, http(s) link) before
  anything is written; a bad call is a tool error.
- A write drops the op in the inbox and waits up to 2 s for its
  `.result`. With a result, it returns the item or the error. Without
  one, it returns "Queued: Maya will apply it when she next runs."
- `list_action_items` reads `actions.json`. With none, the list is empty.
- `by` is `Agent { harness: Other, label: None }` and `origin` is
  `{ pid: getppid(), cwd }`; Maya fills in the rest.

### Bundling on macOS

The Mac bundle ships only the jq hook script today. `maya-hook` is added
to the macOS `externalBin` (`src-tauri/tauri.conf.json`), built by
`scripts/build-ear.sh` as on Linux and Windows, and copied to
`~/.claude/maya/maya-hook` by the MCP install. The Claude hook itself on
macOS stays the jq script. If bundling turns out heavier than it looks,
the fallback is an `--mcp` mode of the app binary itself.

### Installing it

Settings → Sessions gets a **Maya tools (MCP)** row per agent, with
Install / Remove and whether it is installed:

- **Claude Code:** writes `mcpServers.maya =
  {"type":"stdio","command":"<~/.claude/maya/maya-hook>","args":["mcp"]}`
  at the top level of `~/.claude.json` (user scope, what
  `claude mcp add -s user` writes). Remove deletes only that key.
- **Codex:** writes `[mcp_servers.maya]` with `command` and
  `args = ["mcp"]` in `~/.codex/config.toml`, keeping the rest of the
  file as it is (`toml_edit`). Remove deletes only that table.
- **Kiro, OpenCode, Grok, Antigravity:** the snippet for their own
  config file and the file's path, with a Copy button.

`core/src/mcp_install.rs` holds the writers; both refuse to touch a file
they cannot parse and say so.

## The My Work page

`src/mywork.ts` renders, `src/mywork-model.ts` holds the pure parts
(filters, the session action, ordering) for tests. The tab button goes
first in `index.html`, with a `mywork` pane, added to `Tab` and `PANES`
in `src/tabs.ts`. Repaints use `morph` from `src/morph.ts`.

### To do

- An **Add an action item** line on top: a title box; Enter adds.
  **More** opens detail, link and a folder picker (the New session
  dialog's folder list).
- The four groups, in the order of the Goals, each with a heading and
  hidden when empty. Inside a group, oldest first.

| Group | Row | Buttons |
|---|---|---|
| Action items | checkbox, title, detail (first line), who added it and when, source label | the session action, Edit, Delete; the link opens in the browser |
| Review requested | repo, PR ref, title, author, waiting since | **Review** (the Pull Requests tab's one-click review); open on the forge |
| Your PRs, reviewed | review dot, reviewers, repo, PR ref, title | the session action; open on the forge |
| Deployments | repo, environment, run title, waiting since | **Approve**, **Reject**, **Dismiss** (the Deployments tab's) |

- Ticking an item closes it as done and shows **Undo** for 5 s (a
  Reopen). Delete closes it as deleted, with the same Undo.
- Edit opens the same fields as More, filled in.
- A forge error shows inside its group, in the Pull Requests tab's
  words. Deployments on a Maya that does not check them says so in its
  group.

### The session action

`sessionAction(row, board, remembered) -> { kind: "bringUp", card } |
{ kind: "resume", row } | { kind: "start", dir, prompt }`:

- An action item with `source.session`: **Bring up** if a card on the
  board has that session id; else **Resume** if a "was running" row has
  it, or the item has `source.dir`, `harness` and `session` (resume by
  id, as Resume from history does); else **Start session**.
- An action item without `source.session`: **Start session** in
  `source.dir`, or with no folder picked when it has none.
- A "Your PRs, reviewed" row: **Bring up** a card whose PR badge's URL is
  the row's URL; else **Resume** a "was running" row whose PR is that
  URL; else **Start session**.
- Start's prompt: the item's title, detail and link, one per line; for a
  PR row, `Address the review on <url>`. The New session dialog opens with
  it filled in; the user starts it.

### Awaiting decision and Completed

One compact row per card, from the board the page already holds: label,
project, the question's first line (Awaiting) or the last reply's first
line (Completed), how long ago. A click opens the session window.
Completed rows also have the card's Close button.

## Assistants and the phone

- `Down::Work { actions: Vec<ActionItem>, prs: Vec<ReviewPr>,
  deployments: Vec<DeploymentRun>, errors: Vec<ForgeError>,
  deployments_checked: bool }` goes from the main to every Maya whose
  `hello` (or the phone's mirror request) carries the new
  `CAP_WORK = "work"`. `prs` and `deployments` are the main's lists with
  the To do filters applied. It is sent on connect and whenever its
  content changes (compared by serialized value).
- On a main or standalone Maya, the page uses its own lists. On an
  assistant and the phone, the To do section uses `Down::Work`; Awaiting
  and Completed use the board as today.
- The buttons on an assistant and the phone:
  - action changes: `Request::Action(op)`;
  - Start and Resume: the existing `CommandKind::Start` and
    `CommandKind::Resume`;
  - Bring up: the existing session window (on the phone, its session
    pane);
  - **Approve / Reject / Dismiss**: new `Request::Deployment { run_id,
    repo, answer }`, answered by the main with what the Deployments tab's
    buttons do, with the same refusal when the environments changed;
  - **Review**: new `Request::Review { pr: ReviewPr }`; the main starts
    the review as its Pull Requests tab does.
- The phone gets a My Work tab between Sessions and Chat
  (`mobile/web/index.html`), using the same `src/mywork.ts`.
- An older peer sends no `CAP_WORK` and gets no `Down::Work`. An older
  main never sends it, and the page on an assistant says "Your main
  Maya is too old for My Work."

## Maya's brain

- Three new action kinds in her protocol and prompt:
  `{"kind":"todo_add","title":…,"detail"?:…,"link"?:…,"session"?:…}`,
  `{"kind":"todo_done","id":…}`, `{"kind":"todo_list"}`. They run after
  the same 5 s window as her other actions.
- `todo_add` makes an op with `by: Maya`; with `session`, the source is
  that card.
- `todo_list` is answered in her next turn's notes; `notes` also lists
  the open items (id, title) when they changed since her last turn.
- The quick interpreter (her session down, or an assistant) gets
  `todo_add`.

## Notifications

When an op from an agent adds an item, the Maya that applies it raises a
notification "`<agent label>` added: `<title>`" (spoken too when voice is
on), through the same path and rules (quiet, Focus, mute) as "PR
approved". Mirroring Mayas raise it on the `Down::Work` that first holds
the item, when its `created_by` is an agent. A click opens My Work.
Items added by the user or by Maya make no notification.

## Testing

Rust:

- `work::apply`: each op kind, limits, a repeated op id, an unknown and
  a purged item, last edit wins, Reopen of a deleted item.
- The 7-day purge and the `applied` cap.
- Loading a bad `actions.json` keeps it as `.bad`.
- The inbox: claim, result, rejected, a claimed op put back with no
  main, old results deleted.
- The pid → source match, with and without a card.
- `maya-hook mcp` driven over stdio: initialize, tools/list, each tool,
  a bad call, the 2 s queued answer.
- `mcp_install`: install and remove for Claude and Codex, other entries
  left as they were, an unparsable file refused.
- Protocol: `Down::Work`, `Request::Action`, `Request::Deployment`,
  `Request::Review` round trips; an older peer's messages without them.
- Brain: the three action kinds parse and run.

Web (vitest):

- The two PR filters and the deployment filter.
- `sessionAction` for every case above.
- Add, tick with Undo, Edit, Delete.
- Empty groups hidden; forge errors inside their group.
- An assistant and the phone render the To do section from
  `Down::Work`; the old-main message.

By hand (in the release's hand-check memory):

- A real Claude Code and a real Codex session add an item through MCP,
  on the main and on an assistant.
- Bring up, Resume and Start from an item and from a reviewed PR.
- The phone's buttons: tick, Approve, Review, Start.
- The banner on the Mac when an agent adds an item.
- Maya adds and ticks off an item by voice.

## Docs and release

- DEVELOPING.md: a "My Work" section (the store, the inbox, the MCP
  server, `Down::Work`); README: a bullet for the tab and one for the
  MCP tools.
- A minor bump (0.64.0 on today's main) with release notes.
