# Formatted Claude replies in Native terminals

Date: 2026-12-29. Approved in conversation the same day ("Sounds right. Do
the phone too.").

## Intent

A Native session's terminal in Maya shows Claude Code's own screen: each
reply is raw Markdown, so tables are rows of pipes and pictures don't
show. [mdterm](https://github.com/dosaki/mdterm) solved this for its own
terminal: each finished reply is covered, in place, by its rendered
Markdown, read from Claude's transcript, and Claude's own input box,
menus and shortcuts stay as they are. Its rendering part,
`@mdterm/swap` (`packages/swap/` in mdterm), was built with no tie to the
mdterm app so that Maya could use it.

The user wants to read a reply properly while in a session in Maya,
without switching apps, on the desktop and on the phone.

## Goals

1. When the viewer shows a Native Claude Code session's live terminal
   (`isLive`, `src/modal.ts`), each finished Claude reply in it is
   covered by its rendered Markdown: headings, tables, highlighted code,
   lists, links and pictures, with the cover's Copy and Expand. This
   works on:
   - the desktop, for a session on this machine (`attachLocal`);
   - the desktop main, for a session on another Maya (`attachRemote`);
   - the phone (`attachRemote`, through the main).
2. Typing, the extra keys, copy and paste work as now.
3. One shortcut per viewer shows Claude's own text again, and the same
   shortcut goes back: Cmd+Shift+R on macOS, Ctrl+Shift+R elsewhere
   (mdterm's key). The phone gets a "Raw" button among its extra keys.
4. A setting, "Format Claude's replies in the terminal", on by default,
   turns it off everywhere this Maya shows a terminal. The phone has the
   same setting.
5. Pictures load the way they do in the viewer today: local pictures at
   once, through Maya's own image route (`session_image`, `core/src/image.rs`
   rules: absolute paths or inside the session's folder, PNG/JPEG/GIF/WebP,
   at most 10 MB); web pictures only on a click. A picture from another
   Maya is served only when the session's transcript names it: today that
   means its last 30 history turns (`image::mentioned`); this widens it to
   those turns or the replies `read_replies` returns (see Routing). *(My
   call: covers hold up to 60 replies, more than 30 turns reach, and a
   picture named by the session's own reply is what the rule was written
   to allow.)*

## Non-goals

- Sessions that run in Terminal.app, iTerm or another terminal app: Maya
  shows no terminal for them.
- Codex and the other agents. Only `card.harness === "claude-code"` gets
  covers.
- The cardless terminal (`openTermViewer`, `{term}`): it has no session,
  so no transcript.
- Drawing pictures inside the terminal with image protocols
  (`@xterm/addon-image`): not needed for covers.
- Changing the chat look or the "Latest reply" panel.

## Anti-goals

- The terminal must never be worse than today: a missing transcript, an
  older Maya at the other end, or a reply the matcher can't place leaves
  the terminal exactly as it is now.
- No covers on the wrong rows: if swap can't place a reply with
  confidence, it shows Claude's own text.
- No second copy of the formatting code to keep in step by hand.

## Constraints

- Maya and mdterm already share the stack: `@xterm/xterm` 6, `marked`
  18, `dompurify` 3, `highlight.js` 11. Swap's entry is TypeScript source
  (`src/index.ts`) with a `./styles.css` export, so Vite compiles it as
  part of Maya.
- Swap's interface (`attach(term, opts)` → `addReply`, `setRaw`, `clear`,
  `dispose`) matches a reply by its text, so it needs each text block on
  its own, with a stable id: the transcript entry's `uuid`, `:` and the
  block's index (mdterm's `transcript::parse_line`). Maya's `Turn` joins
  a line's blocks and keeps no uuid, so it can't be used as it is.
- Swap's `imageUrl(src, reply)` is synchronous. Maya's images are fetched
  with `invoke("session_image")` and come back as data URLs, from another
  Maya when the session is remote.
- A remote viewer never resizes the host terminal. It sets xterm's size
  to the host's and shrinks the font to fit (8–12.5 px). Its snapshot
  holds the last 1000 lines (`REMOTE_LINES`).
- The viewer has no push of transcript changes. It re-fetches on the
  board's `"sessions"` event when `historyRefetchDue` says so, and every
  3 s while the session works.
- The phone's `set_config` copies only the fields in `apply_settings`
  (`mobile/src/commands.rs`). A new phone setting must be added there.
- Every network request a newer Maya sends to an older one must be gated
  on a capability, as images are (`CAP_IMAGES`).
- Tests stub xterm (jsdom has no canvas). Swap has its own tests,
  including a Playwright suite, in mdterm.

## Approaches

### How swap gets into Maya

| Approach | Trade-off | |
|---|---|---|
| A. A git dependency on mdterm's `packages/swap`, pinned to a commit: `"@mdterm/swap": "github:dosaki/mdterm#<sha>&path:packages/swap"`. | One source of truth: an update is a one-line bump. Needs pnpm's `path:` support for git subfolders, which needs checking with Maya's pnpm 11 and on CI. | **My pick** (the user handed over the how). |
| B. A copy of `packages/swap/src` in Maya (`src/swap/`), refreshed by a script from a mdterm commit. | Works with any package manager, offline. Two copies, and a hand-run sync that drifts. | Fallback, if A doesn't install cleanly on CI or the phone build. |
| C. Publish `@mdterm/swap` to npm. | The cleanest dependency. Needs an npm account, a publish step and versioning in mdterm. | Rejected for now: more process than one consumer needs. |

### How replies reach the viewer

| Approach | Trade-off | |
|---|---|---|
| A. A new command, `session_replies`, that returns the session's recent replies in swap's form, fetched when the viewer mounts and on the same triggers that re-fetch its history. Remote sessions route it like `History`, to the Maya running the session. | Reuses the viewer's existing refresh and routing. A reply shows up to 3–5 s after it is written. | **My pick.** |
| B. Add the replies to `session_history`'s answer. | One round trip. Changes a busy answer every viewer uses and the wire `Turn`, for a field only terminals need. | Rejected. |
| C. Watch the transcript and push replies to the viewer (mdterm's way). | Covers appear at once. A new watcher per viewer on every Maya, and a new push message across the network. | Rejected for now. Can follow if the delay bothers. |

### How pictures load in a cover

| Approach | Trade-off | |
|---|---|---|
| A. Let swap's `imageUrl` return a `Promise<string \| null>` too, in mdterm. Maya resolves it with the existing image fetch (`fillImages`' cache and `session_image`). | Pictures work on the phone and remote sessions with the image rules that already exist. A change to swap, and covers must re-measure when a picture arrives (swap already does for Expand). | **My pick.** |
| B. A URI scheme in Maya, as mdterm's `mdimg://`. | Synchronous. Works only for this machine's files: the phone and remote sessions still need the network fetch. | Rejected. |

## The design

### Reading replies (core)

- `core/src/transcript.rs` gets `read_replies(path, max) -> Vec<Reply>`:
  the last `max` assistant text blocks of the transcript, oldest first,
  each `Reply { id: "<uuid>:<block index>", text, cwd }`, parsed as
  mdterm's `parse_line` does (non-empty text blocks of `assistant`
  entries). It reads the same newest-bytes window as `read_turns`. `max`
  is 60: enough for the 1000 lines a remote viewer holds, and a
  desktop's 10000 lines rarely show more finished replies than that.
- `actions::session_replies(store, session_id, after: Option<&str>) -> Vec<Reply>`
  uses `Store::transcript_path_for`. With `after`, only the replies that
  come after the reply with that id; when that id is no longer in the
  window, all of them. It returns nothing for a non-Claude session or a
  missing transcript. *(My call: the cursor keeps the 3 s refetch of a
  working remote session small, and is cheap to add before `CAP_REPLIES`
  fixes the request's shape.)*

### Routing

- A Tauri command `session_replies { sessionId }` (`src-tauri/src/lib.rs`),
  routed as `session_history` is: this machine answers from its store;
  a session on another Maya goes as a new `CommandKind::Replies` to that
  Maya, which answers with `remote_replies` (`net_app.rs`).
- `CommandKind::Replies { session, after }` carries the cursor; the viewer
  sends the id of the last reply it holds.
- `remote_image`'s mention check (`core/src/actions.rs`) accepts a link
  named in the last 30 history turns or in `read_replies`' window, on the
  Maya that runs the session (the one that reads the file). Tested both
  ways: a link only in an old reply is served; a link in no reply is
  still refused.
- A new capability `CAP_REPLIES` in `core/src/net/protocol.rs`. A Maya
  announces it; a request goes only to a Maya that announced it. Without
  it the answer is an empty list, and the terminal shows no covers.
- The phone (`mobile/src/commands.rs`) sends `CommandKind::Replies` to the
  main, which answers for its own sessions or passes it on, as `History`.

### The viewer (`src/live.ts`, `src/modal.ts`)

- `mountLive(host, target, opts)` takes the session's id and whether to
  format (`card.harness === "claude-code"` and the setting on). When it
  formats, after `term.open()` it calls swap's `attach(term, …)`:
  - `imageUrl(src, reply)` resolves through the same fetch and cache as
    `fillImages` (`src/images.ts`), keyed by session and path. Factor
    that fetch out of `fillImages` so both use one cache.
  - `onLog` goes to Maya's debug log (`src/debug.ts`) when debug is on.
  - `appKey` handles the raw shortcut and copy while a cover holds the
    selection.
- `LiveHandle` gains `addReplies(replies)` and `toggleRaw()`.
- The modal fetches `session_replies` when the live terminal mounts and
  whenever it re-fetches the session's history (`refreshModal`), and
  hands the result to `addReplies`. Swap ignores ids it already has.
- A remote viewer's snapshot is redrawn on re-attach (a `seq` gap or a
  lost link). Swap re-finds its replies after a whole redraw, so nothing
  extra is needed, but the plan's tests must cover it.
- Copy (Cmd+C, Ctrl+Shift+C) takes text selected in a cover first, as in
  mdterm (`coverSelection`, which moves from mdterm's `src/selection.ts`
  into swap, so Maya keeps no copy).
- Swap's `styles.css` is imported by `src/live.ts`, so only a page that
  opens a live terminal loads it. Cover colours follow Maya's viewer
  theme; check both light and dark.
- The phone's extra keys (`src/livekeys.ts`, shown when
  `composer.terminalKeys`) gain "Raw", shown only when the terminal
  formats.

### The setting

- `Config.format_terminal_replies: bool`, `#[serde(default = "default_true")]`,
  `formatTerminalReplies` in TypeScript, a toggle next to the viewer
  theme in Settings, and the same on the phone (`src/mobile/network.ts`),
  added to `apply_settings`. A change applies to the next terminal that
  opens.

### Swap changes (in mdterm, first)

- `imageUrl` may return a `Promise<string | null>`. A cover shows the
  alt text until the promise settles, then the picture, and re-measures.
  mdterm's own app keeps returning a string.
- Anything else Maya turns out to need (for example a theme hook), as
  small additions with tests in mdterm.
- Moving `coverSelection` into swap (above).
- These change nothing mdterm's users see, so the mdterm PR needs no
  version bump or release (`refactor`/`feat(swap)` with no bump is the
  builder's call of type). *(My call.)*
- While the mdterm PR is open, Maya pins its branch's commit; before the
  Maya PR is ready for review, the user merges the mdterm PR and Maya
  re-pins to mdterm `main`'s commit. Maya never ships pinned to an
  unmerged commit. *(My call: the user merges mdterm PRs; the Maya work
  needn't wait for that.)*

## Order of work

1. mdterm: swap's async `imageUrl` (its own PR).
2. Maya, desktop: the dependency, `read_replies`, `session_replies` for
   this machine, the viewer, the shortcut, the setting.
3. Maya, remote: `CAP_REPLIES`, `CommandKind::Replies` between Mayas and
   from the phone, the phone's "Raw" key and setting.

Steps 2 and 3 can be one Maya pull request or two; the builder decides.
Either way it is a `feat`: a minor version bump and a release-notes
section.

## Checks the builder owes

- On this machine: a Native Claude session with a table, a code block and
  a local picture; Raw on and off; typing with a cover on screen; the
  setting off.
- The desktop main viewing a session on the laptop (192.168.55.70).
- The phone: covers, Raw, a picture, the setting.
- A Codex Native session: no covers.
- An older Maya at the other end: no covers, no errors.
- A remote or phone cover whose picture is named only in an older reply
  (beyond the last 30 turns) loads it.

## Left to the builder

- The exact module split in Maya (a `src/swap-bridge.ts` or inside
  `live.ts`).
- How many replies to send (`max`), within reason.
- Whether pnpm's git `path:` works; if not, approach B for packaging.
- Test structure, as long as the routing, the capability gate, the
  setting and `read_replies` are unit-tested, and swap's async images
  are tested in mdterm.
