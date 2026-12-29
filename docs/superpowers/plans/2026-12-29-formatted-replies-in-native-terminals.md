# Formatted Claude Replies in Native Terminals Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Native Claude Code session's live terminal in Maya (desktop, remote, phone) covers each finished reply with its rendered Markdown, using mdterm's `@mdterm/swap`.

**Architecture:** Swap attaches to the viewer's xterm (`src/live.ts`). A new `session_replies` command returns the session's recent text blocks in swap's `Reply` form, read from the transcript by the Maya that runs the session and routed like `session_history` (gated on a new `CAP_REPLIES`). Pictures in covers load through Maya's existing image fetch, which swap accepts as a promise.

**Tech Stack:** Rust (maya-core, src-tauri, mobile), TypeScript, xterm.js 6, vitest, pnpm 11. mdterm's `packages/swap` (TypeScript source).

**Spec:** `docs/superpowers/specs/2026-12-29-formatted-replies-in-native-terminals-design.md`

## Global Constraints

- Covers only when `card.harness === "claude-code"` and the setting is on; never for `openTermViewer`'s cardless `{term}` terminal.
- Reply id: `"<transcript entry uuid>:<text block index>"`; one `Reply` per non-empty `text` block of an `assistant` entry; `Reply` in TypeScript is `{ id, text, cwd, agent: "claude" }`.
- `read_replies` max: 60 replies, oldest first.
- `CommandKind::Replies { session: String, after: Option<String> }`; capability `CAP_REPLIES = "replies"`. A request goes only to a Maya that announced it; without it the viewer gets an empty list and the terminal is as today.
- With `after`, only replies after that id; when the id is not in the window, all of them.
- Raw shortcut: Cmd+Shift+R on macOS, Ctrl+Shift+R elsewhere. Phone extra key `"raw"`, label `Raw`, shown only when the terminal formats.
- Setting: `Config.format_terminal_replies` (`formatTerminalReplies`), `#[serde(default = "default_true")]`, label "Format Claude's replies in the terminal"; phone copies it in `apply_settings`. Applies to the next terminal that opens.
- Pictures: local through `session_image` (rules of `core/src/image.rs` unchanged); `remote_image` accepts a link named in the last 30 history turns **or** in `read_replies`' window; a link named nowhere stays refused. Web pictures only on a click (swap already does this).
- mdterm PR: no version bump. Maya pins `@mdterm/swap` by commit; Maya never ships pinned to an unmerged mdterm commit.
- Maya PR: `feat`, minor bump from main's version (0.79.0 → 0.80.0 unless main moved), `RELEASE_NOTES.md` section, its own last commit `chore(release): <version>`.
- Never push `main`; push branches as `git push origin <branch>`. PR titles plain `type: description`. Never request Copilot reviews. Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Say "this machine", not "this Mac", in code comments, docs and notes.
- Unix-only tests gated `#[cfg(unix)]`; compare paths by component (Windows CI).

## Review Focus

1. A remote viewer re-attaches (seq gap, lost link) and redraws its snapshot with `term.reset()`: the covers must come back without a new swap or a re-fetch of every reply. Test in Task 9.
2. The viewer moves to another session while a reply fetch is in flight: the old session's replies must never reach the new terminal. Test in Task 10.
3. The reply fetch fails (older Maya, timeout, session gone): the terminal stays as it is, no error shows, and the next refresh tries again. Test in Task 10.
4. A transcript whose last line is half written, or holds a line over 256 KB: `read_replies` skips it and returns the rest. Test in Task 3.
5. The setting off, or a Codex session: swap is never attached, and no cover styles change the terminal. Test in Task 9.

---

### Task 1: Swap takes pictures that load later, and owns cover selection (mdterm)

**Files:**
- Modify: `~/dev/mdterm/packages/swap/src/index.ts` (`SwapOptions.imageUrl` type, export `coverSelection`)
- Modify: `~/dev/mdterm/packages/swap/src/render.ts` (images)
- Create: `~/dev/mdterm/packages/swap/src/selection.ts` (moved from `~/dev/mdterm/src/selection.ts`)
- Modify: `~/dev/mdterm/src/tab.ts`, delete `~/dev/mdterm/src/selection.ts`, move `~/dev/mdterm/src/selection.test.ts` to `packages/swap/test/selection.test.ts`
- Test: `~/dev/mdterm/packages/swap/test/render.test.ts`

**Interfaces:**
- Produces: `imageUrl(src: string, reply: Reply): string | null | Promise<string | null>`; `export function coverSelection(root: HTMLElement): string` from `@mdterm/swap`.

Branch `refactor/swap-for-maya` from mdterm `main`.

- [ ] **Step 1: Write the failing tests** in `render.test.ts`:

```ts
it("a picture that loads later shows when its URL arrives", async () => {
  let give!: (u: string | null) => void;
  const el = renderMarkdown("![a](/x/a.png)", reply, () => new Promise((r) => (give = r)));
  const img = el.querySelector("img")!;
  expect(img.getAttribute("src")).toBeNull();
  give("data:image/png;base64,AA");
  await Promise.resolve();
  expect(el.querySelector("img")!.getAttribute("src")).toBe("data:image/png;base64,AA");
});

it("a picture that resolves to null keeps the alt text", async () => {
  const el = renderMarkdown("![alt](/x/a.png)", reply, () => Promise.resolve(null));
  await Promise.resolve(); await Promise.resolve();
  expect(el.querySelector("img")).toBeNull();
  expect(el.querySelector(".swap-alt")!.textContent).toBe("alt");
});

it("a rejected picture keeps the alt text", async () => { /* same with Promise.reject(new Error("x")) */ });
```

- [ ] **Step 2: Run** `cd ~/dev/mdterm/packages/swap && pnpm vitest run test/render.test.ts` — expect the three new tests to FAIL.
- [ ] **Step 3: Implement.** In `render.ts`, when `imageUrl` returns a promise, put an `<img alt>` with no `src` in place now; on resolve set `src` (the overlay's capture-phase `load` listener re-measures, `overlay.ts:84`); on `null` or rejection replace it with the `.swap-alt` span. A string result works as today.
- [ ] **Step 4: Move `coverSelection`** into `packages/swap/src/selection.ts` with its test, export it from `index.ts`, import it in `src/tab.ts` from `@mdterm/swap`.
- [ ] **Step 5: Run** `pnpm -r test && pnpm test && pnpm build` in `~/dev/mdterm` — all PASS.
- [ ] **Step 6: Commit** `refactor: swap takes pictures that load later, and owns cover selection`; push; open the mdterm PR (title the same, no version bump, body says it is for Maya). Record the head commit SHA for Task 2.

---

### Task 2: Maya depends on `@mdterm/swap`

**Files:**
- Modify: `package.json`, `pnpm-lock.yaml`
- Create (fallback only): `src/swap/` and `scripts/sync-swap.sh`

**Interfaces:**
- Produces: `import { attach, coverSelection, type Reply, type SwapHandle } from "@mdterm/swap"` and `import "@mdterm/swap/styles.css"` work in `src/` for both the desktop and the mobile build.

- [ ] **Step 1:** `pnpm add "@mdterm/swap@github:dosaki/mdterm#<Task 1 SHA>&path:packages/swap"`.
- [ ] **Step 2: Check** with a throwaway import in `src/live.ts`: `pnpm build`, `pnpm build:mobile` and `pnpm test` all PASS, and `node_modules/@mdterm/swap/src/index.ts` exists. Remove the throwaway import.
- [ ] **Step 3 (only if Step 1 or 2 fails):** use the copy instead: `scripts/sync-swap.sh <sha>` fetches `packages/swap/src` at that commit into `src/swap/` (with a header file naming the SHA), and imports use `./swap`. Note the fallback in the PR body.
- [ ] **Step 4: Commit** `build: depend on mdterm's swap` (dependency only).

---

### Task 3: Read Claude's replies from a transcript

**Files:**
- Modify: `core/src/transcript.rs`, `core/src/actions.rs`

**Interfaces:**
- Produces:
  - `#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)] #[serde(rename_all = "camelCase")] pub struct Reply { pub id: String, pub text: String, pub cwd: String }` in `transcript.rs`;
  - `pub const MAX_REPLIES: usize = 60;`
  - `pub fn read_replies(path: &Path, max: usize) -> Vec<Reply>` (oldest first, at most `max`, newest kept);
  - `pub fn replies_after(replies: Vec<Reply>, after: Option<&str>) -> Vec<Reply>`;
  - `pub fn session_replies(l: &Local, session_id: &str, after: Option<&str>) -> Result<Vec<Reply>, String>` in `actions.rs` (empty for a foreign/OpenCode/non-Claude session; `Err` only when the session is gone, as `session_history`).

- [ ] **Step 1: Write the failing tests** in `transcript.rs`:
  - `read_replies_gives_one_reply_per_text_block`: an assistant line with content `[text "a", tool_use, text "b"]`, uuid `u1`, cwd `/w` → `[Reply{id:"u1:0",text:"a",cwd:"/w"}, Reply{id:"u1:2",text:"b",cwd:"/w"}]`; user lines and empty text blocks give nothing.
  - `read_replies_keeps_the_newest`: 70 assistant lines → 60 replies, the last one's id `u69:0`, the first `u10:0`.
  - `read_replies_skips_a_half_written_last_line_and_a_huge_line` (Review Focus 4): a line over 256 KB and a last line with no `\n` and broken JSON are skipped; the others come back.
  - `replies_after_gives_the_rest_or_all`: after `"u1:0"` of `[u0:0,u1:0,u2:0]` → `[u2:0]`; after `"gone"` → all three; after `None` → all three.
- [ ] **Step 2: Run** `cargo test -p maya-core transcript::` — FAIL (no `read_replies`).
- [ ] **Step 3: Implement** with the same newest-bytes window and line-size cap as `read_turns`.
- [ ] **Step 4:** `session_replies` in `actions.rs`, beside `session_history`, using `Store::transcript_path_for`; test `session_replies_is_empty_for_a_foreign_session` following `session_history`'s existing tests.
- [ ] **Step 5: Run** `cargo test -p maya-core` — PASS.
- [ ] **Step 6: Commit** `feat: read Claude's replies from a session's transcript`.

---

### Task 4: Another Maya serves pictures its session's replies name

**Files:**
- Modify: `core/src/actions.rs` (`remote_image`)

**Interfaces:**
- Consumes: `read_replies`, `MAX_REPLIES` (Task 3).

- [ ] **Step 1: Write the failing tests:**
  - `remote_image_serves_a_picture_named_only_in_an_older_reply`: a transcript where the reply naming `/x/a.png` is followed by 35 more user/assistant turns (beyond `read_turns(_, 30)`), and `/x/a.png` is a real PNG in a temp dir → `Ok`.
  - `remote_image_still_refuses_a_picture_named_nowhere` → `Err(NOT_MENTIONED)`.
- [ ] **Step 2: Run** `cargo test -p maya-core remote_image` — the first FAILS.
- [ ] **Step 3: Implement:** the mention check passes when `image::mentioned` finds the link in the history turns' assistant/peer texts or in `read_replies(path, MAX_REPLIES)` texts (Claude sessions only).
- [ ] **Step 4: Run** — PASS. **Commit** `feat: another Maya serves pictures named in its session's recent replies`.

---

### Task 5: `Replies` across the network, behind `CAP_REPLIES`

**Files:**
- Modify: `core/src/net/protocol.rs`, `core/src/net/routing.rs`, `core/src/net/merge.rs`, `core/src/net/server.rs`, `src-tauri/src/net_app.rs`

**Interfaces:**
- Produces: `CommandKind::Replies { session: String, after: Option<String> }`; `pub const CAP_REPLIES: &str = "replies";`; `RemoteBoard.replies: bool`; `merge::replies_of(remotes: &[RemoteBoard], machine: &str) -> bool`; `routing::NO_REPLIES: &str`; `routing::check_remote_replies(boards: &[RemoteBoard], machine: &str) -> Result<(), String>` (same shape as `check_remote_images`); `actions::remote_replies` = `session_replies`.

- [ ] **Step 1: Write the failing tests**, each beside its `Image`/`CAP_IMAGES` twin:
  - protocol: `CAP_REPLIES == "replies"`; `Replies` round-trips through `encode`/`decode_up` with `after: None` and `Some`.
  - routing: `target_of(&CommandKind::Replies{session:"s2".into(), after:None}) == Target::Session("s2".into())`; `check_remote_replies` refuses a connected machine without the cap, passes one with it and one not connected.
  - merge: `replies_of_reads_the_machines_board`.
  - server: the main refuses a phone's `Replies` for a session on an assistant that never announced `CAP_REPLIES` (twin of the test at `server.rs:3646`).
  - net_app: `caps_list()` contains `CAP_REPLIES`.
- [ ] **Step 2: Run** `cargo test -p maya-core net:: && cargo test -p maya net_app` — FAIL.
- [ ] **Step 3: Implement:** the variant (doc: "sent only to a Maya with `CAP_REPLIES`"), `target_of`, `RemoteBoard.replies` set from `can(CAP_REPLIES)` where `images` is (`server.rs:479`), the server gate beside the `Image` one (`server.rs:2212-2222`), `CommandKind::Replies` in `server.rs`'s name table (`"replies"`), `net_app` `execute` arm `to_data(actions::session_replies(&l, &session, after.as_deref())?)`, the forwarding check beside `check_remote_images` (`net_app.rs:744`), `CAP_REPLIES` in `caps_list`.
- [ ] **Step 4: Run** — PASS. **Commit** `feat: replies travel between Mayas that announce them`.

---

### Task 6: The `session_replies` command on the desktop and the phone

**Files:**
- Modify: `src-tauri/src/lib.rs` (command + handler list), `mobile/src/hub.rs`, `mobile/src/commands.rs`, `mobile/src/lib.rs` (handler list)

**Interfaces:**
- Produces: Tauri command `session_replies { sessionId: string, after?: string | null } → Reply[]` on both apps. A session on a machine without `CAP_REPLIES`, or a phone whose main lacks it, answers `Ok([])`, never an error.

- [ ] **Step 1: Write the failing tests:** in `mobile/src/hub.rs`, `session_replies_is_empty_without_the_mains_cap` (twin of the `main_images` tests) and `main_replies` set and cleared where `main_images` is (`hub.rs:1218`).
- [ ] **Step 2: Run** `cargo test -p maya-mobile hub::` (use the crate's real name) — FAIL.
- [ ] **Step 3: Implement:** desktop command as `session_history` (`lib.rs:1739`), but `check_remote_replies` failing → `Ok(vec![])`; `Hub::session_replies(&self, session_id, after: Option<String>) -> Result<Vec<Reply>, String>` with `main_replies: AtomicBool`; the mobile command; both registered in their `invoke_handler` lists.
- [ ] **Step 4: Run** `cargo test --workspace` (Unix-gated tests as usual) — PASS. **Commit** `feat: the desktop and the phone ask for a session's replies`.

---

### Task 7: The setting

**Files:**
- Modify: `core/src/config.rs`, `src/settings.ts`, `src/mobile/network.ts`, `mobile/src/commands.rs` (`apply_settings`), `src/modal.ts` (state only)
- Test: `core/src/config.rs` tests, `src/settings.test.ts`, `src/mobile/network.test.ts` (or the files where `viewerTheme`/`releaseNotesArt` are tested), `mobile/src/commands.rs` tests

**Interfaces:**
- Produces: `export function setFormatTerminalReplies(on: boolean): void` and `export function formatsTerminalReplies(): boolean` in `src/modal.ts` (module state, default `true`), called where `setViewerTheme` is (`settings.ts:2683`, `network.ts:431,443`).

- [ ] **Step 1: Write the failing tests:** config `format_terminal_replies_defaults_on` (missing key → `true`, round-trips `false`; twin of the test at `config.rs:1885`); settings shows the toggle "Format Claude's replies in the terminal" beside "Show sessions as" and saves `formatTerminalReplies: false` when switched off; phone network page the same; `apply_settings` copies it.
- [ ] **Step 2: Run** `cargo test -p maya-core config && pnpm vitest run src/settings.test.ts src/mobile` — FAIL.
- [ ] **Step 3: Implement** following `release_notes_art` (Rust) and `viewerTheme` (row placement, load, `setFormatTerminalReplies` on load and on change).
- [ ] **Step 4: Run** — PASS. **Commit** `feat: a setting to format Claude's replies in the terminal`.

---

### Task 8: A picture URL as a promise, from the viewer's image cache

**Files:**
- Modify: `src/images.ts`
- Test: `src/images.test.ts`

**Interfaces:**
- Produces: `export function sessionImageUrl(sessionId: string, link: string): Promise<string | null>` — `null` for a refused or web link (swap handles web links itself) and for a failed load; shares `cache`, `KEPT_IMAGES` and `FAILED_TTL_MS` with `fillImages`, so a picture fetched by one is not fetched again by the other.

- [ ] **Step 1: Write the failing tests:** resolves to the data URL from `session_image`; a second call for the same session and link does not invoke again; a failed fetch resolves `null` and is retried only after `FAILED_TTL_MS`; a picture `fillImages` already loaded resolves without an invoke.
- [ ] **Step 2: Run** `pnpm vitest run src/images.test.ts` — FAIL.
- [ ] **Step 3: Implement** by having `load` keep the in-flight promise in its `Entry` (`{state:"loading", done: Promise<void>}`), and `sessionImageUrl` await it.
- [ ] **Step 4: Run** — PASS. **Commit** `feat: the viewer's image cache gives a picture's URL as a promise`.

---

### Task 9: Covers in the live terminal

**Files:**
- Modify: `src/live.ts`, `src/livekeys.ts`, `src/modal.ts` (`mountLater`, the extra-key row)
- Test: `src/live.test.ts`, `src/livekeys.test.ts` if present

**Interfaces:**
- Consumes: `attach`, `coverSelection` (Task 2), `sessionImageUrl` (Task 8), `formatsTerminalReplies` (Task 7).
- Produces:
  - `export interface LiveOptions { sessionId?: string; format: boolean }`; `mountLive(host, target, opts: LiveOptions)`;
  - `LiveHandle.addReplies(replies: Reply[]): void` (no-op when not formatting) and `LiveHandle.toggleRaw(): void`; `LiveHandle.formats: boolean`;
  - `ExtraKey` gains `"raw"` (label `Raw`); `keyBytes("raw")` is never sent to the program — `press("raw")` calls `toggleRaw()`.
  - `rawKey(ev: KeyboardEvent, mac: boolean): boolean` beside `copyPasteKey`.

- [ ] **Step 1: Write the failing tests** (extend the `FakeTerminal` stub and mock `@mdterm/swap` with a spy `attach` returning `{addReply, setRaw, clear, dispose}` spies):
  - `formats_only_when_asked`: `mountLive(host, {pid:1}, {sessionId:"s", format:true})` calls `attach` once after `open`; with `format:false` never (Review Focus 5); `addReplies` then is a no-op.
  - `addReplies_passes_each_reply_with_agent_claude`.
  - `raw_shortcut_toggles`: Cmd+Shift+R (mac) / Ctrl+Shift+R (other) keydown → `setRaw(true)`, again → `setRaw(false)`; the key is not sent to the program; `rawKey` false for Ctrl+R, Cmd+R, Cmd+Shift+C.
  - `copy_takes_the_cover_selection_first`: with `coverSelection` mocked to `"x"`, the copy key writes `"x"`; with `""`, the terminal's selection.
  - `a_remote_reattach_keeps_swap` (Review Focus 1): after a seq gap makes the remote link re-attach and redraw (`term.reset()` + snapshot), `attach` was still called once and `clear`/`dispose` not at all.
  - `dispose_disposes_swap`.
  - `press_raw_toggles_and_sends_nothing`; `EXTRA_KEYS` includes `["raw","Raw"]` last.
- [ ] **Step 2: Run** `pnpm vitest run src/live.test.ts` — FAIL.
- [ ] **Step 3: Implement:** import `@mdterm/swap/styles.css` in `live.ts`; `attach(term, { imageUrl: (src) => opts.sessionId ? sessionImageUrl(opts.sessionId, src) : null, onLog: debug-only line, appKey: raw shortcut and copy })`; `appKey` and the xterm key handler share `rawKey`/`copyPasteKey`. `mountLater` takes and forwards `LiveOptions` and the new handle methods (queueing `addReplies` until the module loads). The extra-key row hides `raw` unless the handle formats.
- [ ] **Step 4: Run** `pnpm vitest run src/live.test.ts src/modal.test.ts` — PASS. Check both viewer themes (light/dark) render cover text readable; adjust only Maya-side CSS variables for `.swap-layer` if needed.
- [ ] **Step 5: Commit** `feat: Claude's replies show formatted in a Native session's terminal`.

---

### Task 10: The viewer fetches replies

**Files:**
- Modify: `src/modal.ts` (`syncLive`, `refreshModal`)
- Test: `src/modal.test.ts`

**Interfaces:**
- Consumes: `session_replies` (Task 6), `LiveHandle.addReplies` (Task 9), `formatsTerminalReplies` (Task 7).

- [ ] **Step 1: Write the failing tests** (invoke mocked):
  - `fetches_replies_when_the_terminal_mounts`: a Native Claude card, terminal theme → `invoke("session_replies", {sessionId, after: null})`, result passed to `addReplies`.
  - `refetches_after_the_last_reply`: on the next history re-fetch, `after` is the last id received.
  - `no_fetch_for_codex_or_with_the_setting_off`.
  - `old_session_replies_never_reach_a_new_session` (Review Focus 2): the viewer switches session while the first fetch is pending; its late result is dropped and the cursor restarts at `null` for the new session.
  - `a_failed_fetch_changes_nothing_and_retries` (Review Focus 3): the invoke rejects → no error shown, the terminal handle untouched, the next refresh asks again with the same cursor.
- [ ] **Step 2: Run** `pnpm vitest run src/modal.test.ts` — FAIL.
- [ ] **Step 3: Implement:** `syncLive` passes `{ sessionId: card.sessionId, format: card.harness === "claude-code" && formatsTerminalReplies() }`; a per-mount `{ session, after, gen }` record drives fetches on mount and in `refreshModal` wherever history is re-fetched.
- [ ] **Step 4: Run** `pnpm test && pnpm build && pnpm build:mobile` — PASS. **Commit** `feat: the viewer feeds the terminal its session's replies`.

---

### Task 11: Docs, re-pin, release

**Files:**
- Modify: `docs/DEVELOPING.md` (Native sessions line: swap and `session_replies`), `package.json`/`pnpm-lock.yaml` (re-pin), version files, `RELEASE_NOTES.md`

- [ ] **Step 1:** Update `docs/DEVELOPING.md`. Commit `docs: formatted replies in Native terminals`.
- [ ] **Step 2:** Push the branch and open the Maya PR as a draft. Ask the user to merge the mdterm PR (Task 1). After it merges, re-pin `@mdterm/swap` to mdterm `main`'s merge commit; `pnpm install`, `pnpm test`, `pnpm build`, `pnpm build:mobile` PASS. Commit `build: pin swap to mdterm main`.
- [ ] **Step 3:** `sh scripts/set-version.sh 0.80.0` (from main's version; cargo on PATH; check `Cargo.lock` changed), `RELEASE_NOTES.md` top section `# 0.80.0` / `## New` in plain words (formatted replies in Native terminals on desktop and phone, Raw shortcut and phone button, the setting; pictures named in older replies now load from another Maya). Commit `chore(release): 0.80.0`. Push, mark ready.
- [ ] **Step 4:** Live checks from the spec's "Checks the builder owes" (this machine; the laptop at 192.168.55.70 as a remote; the phone; a Codex Native session; an older Maya), with window-only screenshots in the PR.
