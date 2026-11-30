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
- The page is a board of three columns, like Sessions:
  1. **To do** (half as wide again as the others): one to-do list. Every
     item looks the same, with its type named on it:
     - **Action item**: a new kind of item, below.
     - **Review**: a PR that asks for the user's review and that the user
       has not reviewed yet (`reasons` has `review` and `myReview` is
       null).
     - **Your PR · approved** / **Your PR · changes requested**: a PR
       assigned to the user that someone approved or asked changes on
       (`reasons` has `assigned` and `prReview` is `approved` or
       `changesRequested`).
     - **Deployment**: a run the Deployments tab lists as waiting for the
       user (not a dismissed one).
  2. **Awaiting decision**: the board's Awaiting cards, drawn by the
     board's own card code.
  3. **Completed**: the board's Completed cards, the same way.
- Above the to-do list, a **Sessions** row with the Idle column's two
  buttons: **+** (New session) and **Resume** (resume a past session).
- The user can add an action item from the top of the list: a title, and
  optionally a detail, a link and a folder.
- An item linked to a session has an **Open session** button that opens
  that session's window. An item with no session has none.
- A done item stays in the list for a day, at the bottom, ticked, struck
  through and faded; then it leaves the list. This holds for every type.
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
- Grouping or filtering the to-do list by type.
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
- Reopen is what clicking a done item's tick sends, and the way to
  recover a deleted item.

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
(the filters, building one item list from the four sources, ordering,
the 24-hour done window, `openSession`) for tests. The tab button goes
first in `index.html`, with a `mywork` pane, added to `Tab` and `PANES`
in `src/tabs.ts`. Repaints use `morph` from `src/morph.ts`.

The mockups are in the
[Maya My Work mockups](https://claude.ai/artifact/BwGf2s6hRPnz5fwB8D5XKv)
artifact (desktop, phone, states, Settings).

### The board

Three columns in a grid, `1.5fr 1fr 1fr`, with the Sessions board's
column styles (`.column`, `.column__head`, `.column__title`,
`.column__count`): **To do** with a gold top border, **Awaiting
decision** orange, **Completed** green. Each column scrolls on its own.

### To do

From the top of the column down:

- A **Sessions** row: the Idle column's **+** and **Resume** buttons
  (`.column__add`, the `resume` icon), doing what they do there.
- The list, one panel (`.reviews__list`-like) of rows split by
  hairlines:
  - first an **Add an action item** row: a + mark and a title box (Enter
    adds), and **More** (⋯) for detail, link and a folder picker (the
    New session dialog's folder list);
  - then the open items, newest first;
  - then the items done in the last 24 hours, most recently done first.

Every item row has the same shape:

- **The tick** on the left: a round box.
  - An action item's is solid; clicking it closes the item as done.
  - A PR or deployment row's is dashed and cannot be clicked: its title
    says what ticks it ("Ticks itself when you submit your review", "…
    when the PR is merged or closed", "… when the deployment is
    answered").
- **The title**, and under it a line: the type in its colour, then who
  or where, then its age.
  - Action item (gold): who added it (`<agent> in <session label>`,
    Maya, or you), the link if any.
  - Review (blue): `repo #n · author`.
  - Your PR · approved / changes requested (with a green or red dot):
    `repo #n · reviewers`.
  - Deployment (purple): `repo · branch`, the environment in the title.
- **The buttons** on the right, symbols with a `title` and an
  `aria-label` (Maya's `iconButton`):

| Type | Buttons |
|---|---|
| Action item | Open session (when linked), Edit (pencil) |
| Review | Review (magnifier, gold: the Pull Requests tab's one-click review), open on the forge (its mark) |
| Your PR | Open session (when a card's PR badge has the row's URL), open on the forge |
| Deployment | Approve (check-circle, gold), Reject (x-circle, red), as the Deployments tab's |

- New icons: `edit` (a pencil) and `more` (⋯), added to
  `src/assets/icons/` and `src/icons.ts`.
- Delete for an action item is in the Edit form, not on the row.
- A forge error shows as a line at the top of the list, in the Pull
  Requests tab's words. A Maya that does not check deployments shows no
  deployment rows and no error.

### Done items

- A done item stays at the bottom for 24 hours: a filled tick (gold for
  an action item, grey for one that ticked itself), the title struck
  through, the row faded, and "done \<age\> ago" in its line. A ticked
  PR row says why ("you approved", "merged", "closed"); a deployment row
  says "approved" or "rejected" when Maya answered it, else "answered".
- Clicking a done action item's tick reopens it. A done PR or
  deployment row cannot be clicked.
- Action items: `closed.at` within 24 hours of now.
- PR and deployment rows: the main remembers each row that left its list
  as `{ kind, key, title, line, why, at }` in `recent`, kept 24 hours
  in memory and in `actions.json` (`"recent": [...]`), and sends it in
  `Down::Work`. `key` is the PR URL or the run id. A row that comes back
  (a new review request on the same PR) is taken out of `recent`.

### Open session

`openSession(item, board, remembered)`:

- An action item with `source.session`, or a Your PR row, whose session
  is a card on the board: opens that card's session window, as a click
  on the card does.
- An action item whose session is closed: opens the session window on
  its history (`CommandKind::History`), which shows the conversation and
  a **Resume** button.
- No session: no button.

### Awaiting decision and Completed

The board's own cards: `renderCard` from `src/card.ts`, with the same
click, option, Stop, terminal and close handling as the Sessions board
(the handlers move to a helper both pages call). Only the cards in that
state show, in the board's order.

## Assistants and the phone

- `Down::Work { actions: Vec<ActionItem>, prs: Vec<ReviewPr>,
  deployments: Vec<DeploymentRun>, recent: Vec<RecentDone>,
  errors: Vec<ForgeError>, deployments_checked: bool }` goes from the
  main to every Maya whose
  `hello` (or the phone's mirror request) carries the new
  `CAP_WORK = "work"`. `prs` and `deployments` are the main's lists with
  the To do filters applied. It is sent on connect and whenever its
  content changes (compared by serialized value).
- On a main or standalone Maya, the page uses its own lists. On an
  assistant and the phone, the To do section uses `Down::Work`; Awaiting
  and Completed use the board as today.
- The buttons on an assistant and the phone:
  - action changes: `Request::Action(op)`;
  - + and Resume: what the Idle column's buttons do there today
    (`CommandKind::Start`, `CommandKind::Resume`);
  - Open session: the existing session window (on the phone, its
    session pane), or `CommandKind::History` for a closed one;
  - **Approve / Reject**: new `Request::Deployment { run_id, repo,
    answer }`, answered by the main with what the Deployments tab's
    buttons do, with the same refusal when the environments changed;
  - **Review**: new `Request::Review { pr: ReviewPr }`; the main starts
    the review as its Pull Requests tab does. A desktop assistant starts
    the review itself, from its own pull request list.
- The main answers `Request::Action` and `Request::Deployment` from any
  member of the group, as it does `RemoveMember`: a desktop assistant
  does not mirror, and its agents' items must still reach the list.
  `Request::Review` starts a session on the main, so it stays behind the
  mirror switch.
- The phone gets a My Work tab between Sessions and Chat
  (`mobile/web/index.html`), using the same `src/mywork.ts`. As on its
  Sessions tab, a strip of three column buttons (To do, Awaiting,
  Completed, each with its count and colour) shows one column at a
  time. Rows put their buttons under the text, in 44 px squares.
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
- One list from four sources: newest first, done items after the open
  ones, gone after 24 hours.
- The tick: solid and clickable for action items, dashed and inert for
  the rest; a done item's tick reopens it.
- `openSession` for an open card, a closed session and none.
- Add, Edit, Delete.
- The Awaiting and Completed columns render the board's cards and their
  buttons work.
- A forge error line at the top of the list.
- An assistant and the phone render the To do section from
  `Down::Work`; the old-main message.

By hand (in the release's hand-check memory):

- A real Claude Code and a real Codex session add an item through MCP,
  on the main and on an assistant.
- Open session from an item with an open session, with a closed one,
  and from a reviewed PR; + and Resume above the list.
- A ticked item and a reviewed PR stay at the bottom for a day, then
  leave.
- The phone's buttons: tick, Approve, Review, Start.
- The banner on the Mac when an agent adds an item.
- Maya adds and ticks off an item by voice.

## Docs and release

- DEVELOPING.md: a "My Work" section (the store, the inbox, the MCP
  server, `Down::Work`); README: a bullet for the tab and one for the
  MCP tools.
- A minor bump (0.64.0 on today's main) with release notes.
