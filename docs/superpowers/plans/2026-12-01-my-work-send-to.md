# My Work: send a to-do to a running session — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** ▷ on an action item, Review on a review row, and a new ▷ Address the review on a changes-requested Your PR row open a form whose new **Send to** field offers the running session that fits (rules, with a brain tiebreak), sending the prompt into it with `send_reply`, or starting a new session as today.

**Architecture:** The rules and labels are pure page code (`src/session-fit.ts`) over the board the page already has. The form (`src/newsession.ts`) gains an optional `sendTo` on its preset. The brain check and the review prompt are two small desktop commands; sending reuses `send_reply`, which already routes to other machines.

**Tech Stack:** TypeScript (vitest + jsdom), Rust (cargo test), Tauri 2.

**Spec:** `docs/superpowers/specs/2026-12-01-my-work-send-to-design.md`

## Global Constraints

- Nothing is sent until the user presses Send.
- Repaint My Work with `morph`; set agent-written text (titles, snippets, names) as text only.
- Copy: field label `Send to`; options `New session`, `New review session`; status `Maya is checking…`; hints `Answer its question first`, `Gets this when it finishes its current step`; button `Send`; toast `Sent to <name>`; row button `Address the review`; prompt `Address the review on <PR url>.`
- On the phone, ▷ and Address the review offer sessions (rules only); its Review keeps today's flow, since the phone has no `review_prompt` (the review prompt is the main's setting). Ruling against the spec's "phone works with no brain check": cost if wrong, Review on the phone always starts a new review on the main.
- Snippet passed to the brain: first 200 characters. Brain call: `launch::oneshot_text` in Maya's data folder with `launch::CLASSIFIER_TIMEOUT`.
- Version 0.66.0 via `sh scripts/set-version.sh 0.66.0`, in a `chore(release): 0.66.0` commit with the `RELEASE_NOTES.md` section.
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. No new clippy warnings in touched code.

## Review Focus

1. A session that ends, or starts awaiting, between opening the form and pressing Send: the form stays open with `send_reply`'s error, and Send to still lists the others (Task 3 test `a failed send keeps the form open with the error`).
2. The brain's answer lands after the user changed Send to: the user's choice stands (Task 3 test).
3. A session on another machine is preselected: Send routes through `send_reply` with its id, and the label names the machine (Task 2 label test; `send_reply` already routes).
4. Maya's own brain session is never offered (Task 2 test).
5. A worktree session (`…/maya/.claude/worktrees/fix`, `…/maya/.worktrees/fix`) counts as the `maya` project (Task 2 `projectOf` test).

---

### Task 1: The brain check and the review prompt (Rust)

**Files:**
- Create: `core/src/session_pick.rs` (register `pub mod session_pick;` in `core/src/lib.rs`)
- Modify: `src-tauri/src/work_app.rs` (command `pick_session`), `src-tauri/src/lib.rs` (command `review_prompt`, both registered in `generate_handler!`)
- Test: unit tests in `core/src/session_pick.rs`; a test of the review prompt rendering in `src-tauri/src/lib.rs` tests or `core/src/reviews.rs` if the logic lands there

**Interfaces:**
- Produces (core): `#[derive(Deserialize, Clone)] #[serde(rename_all = "camelCase")] pub struct Candidate { pub id: String, pub name: String, pub folder: String, pub branch: Option<String>, pub pr: Option<String>, pub state: String, pub snippet: String }`; `pub fn pick_prompt(task: &str, candidates: &[Candidate]) -> String`; `pub fn parse_pick(reply: &str, candidates: &[Candidate]) -> Option<(String, String)>` (the id and the reason).
- Produces (commands): `pick_session(task: String, candidates: Vec<Candidate>) -> Option<Picked>` with `Picked { session: String, why: String }` (camelCase); `review_prompt(forge: Option<GitProvider>, repo: String, number: u64) -> Result<String, String>`.

- [ ] **Step 1: Failing tests** in `session_pick.rs`:
  - `the_prompt_holds_the_task_and_each_candidate_as_data`: the prompt contains the task between `==========` lines, each candidate's id, name, folder, state, and a snippet cut to 200 chars (a 300-char snippet appears only to its 200th char); it asks for "exactly one id as listed, or NONE" then one short sentence why.
  - `parse_pick_takes_only_a_listed_id`: `"s2\nIt is on the PR"` → `Some(("s2", "It is on the PR"))`; `` "`s2`." `` → `Some(("s2", ""))`; `"NONE"` → `None`; `"s9"` (not listed) → `None`; `""` → `None`; `"I think s2"` → `None`.
  - In the app crate or `reviews.rs`: `review_prompt_for_a_running_session_drops_the_checked_out_sentence`: with an empty template the rendered prompt equals `DEFAULT_REVIEW_PROMPT` without `" The pull request is checked out in this folder."` and with `{number}`, `{repo}`, `{url}` filled (this is `render_prompt(t, pr, false)`; assert through whatever function `review_prompt` calls).
- [ ] **Step 2:** `cargo test -p maya-core session_pick` — FAIL (module missing).
- [ ] **Step 3: Implement** `session_pick.rs` modelled on `core/src/work_items/pick.rs` (`pick_prompt`, `parse_pick`): one candidate per line as `<id> | <name> | <folder> | branch <b> | PR <url> | <state> | last: <snippet>` (absent parts left out), first reply line trimmed of quotes, backticks and a trailing period, matched exactly against an id. `pick_session` mirrors `work_items_app::pick_repo`: read `brain()`, `brain_model()` and `claude_dir().join("maya")` under the store lock, then with no lock held `launch::find_binary(brain)` → `launch::oneshot_text(brain, &binary, model, &pick_prompt(..), &maya_dir, launch::CLASSIFIER_TIMEOUT)` → `parse_pick`; an empty candidate list returns `None` without a call; log a line when there is no answer. `review_prompt` uses `review_pr_for` and `reviews::render_prompt(&config.review_prompt, &pr, false)`.
- [ ] **Step 4:** `cargo test -p maya-core session_pick` and `cargo test -p maya` — PASS; `cargo clippy -p maya-core -p maya 2>&1 | grep -c session_pick` is 0.
- [ ] **Step 5: Commit** `feat: let Maya's brain pick a running session for a task`.

### Task 2: Which session fits (`src/session-fit.ts`)

**Files:**
- Create: `src/session-fit.ts`, `src/session-fit.test.ts`

**Interfaces:**
- Consumes: `relatedSession(pr, cards, clonesDir)` from `src/reviews.ts`; `Card`, `ActionSource`, `ReviewPr` from `src/types.ts`.
- Produces:
  - `type FitTask = { kind: "action"; source: ActionSource | null; link: string | null } | { kind: "review"; pr: ReviewPr; clonesDir: string | null } | { kind: "myPr"; pr: ReviewPr }`
  - `interface Fit { sessions: Card[]; picked: Card | null; tied: Card[]; matched: boolean }` — `sessions`: every offered card (not `brain`), the rule's matches first in rule order, then the rest most recently active first; `picked`: the first preselectable match (null when none); `tied`: the preselectable matches of the winning rule (length > 1 means a tie); `matched`: some rule matched.
  - `fitSessions(task: FitTask, board: Card[]): Fit`
  - `needsCheck(fit: Fit): boolean` — `fit.tied.length > 1 || (!fit.matched && fit.sessions.some((c) => sendable(c).preselect))`
  - `sendable(card: Card): { enabled: boolean; preselect: boolean; hint: string }`
  - `sessionLabel(card: Card): string`
  - `projectOf(path: string): string`
  - `candidateOf(card: Card): Candidate` (the Task 1 shape, snippet cut to 200)

- [ ] **Step 1: Failing tests** in `src/session-fit.test.ts`:
  - `projectOf`: `"/d/maya"` → `"maya"`; `"/d/maya/.worktrees/fix"` → `"maya"`; `"/d/maya/.claude/worktrees/fix"` → `"maya"`; `"C:\\d\\maya"` → `"maya"`.
  - `sendable`: awaiting → `{ enabled: false, preselect: false, hint: "Answer its question first" }`; working claude-code → `{ enabled: true, preselect: true, hint: "Gets this when it finishes its current step" }`; working codex → `{ enabled: true, preselect: false, hint: "" }`; idle and completed → `{ enabled: true, preselect: true, hint: "" }`.
  - `sessionLabel`: local idle with PR 110 → `"maya-fix · idle · PR #110"`; on `laptop`, working, no PR → `"docs · working · laptop"`; awaiting → contains `"awaiting a decision"`.
  - Brain sessions (`brain: true`) never appear in `fitSessions(...).sessions`.
  - Action rules, in order: the source session (same id; `source.machine` matches `card.machine` or either is empty) wins over a session on the linked PR; the linked-PR session wins over a same-project idle one; same project prefers idle over working (claude-code); an awaiting source session is listed but not picked, and the next rule decides; two idle sessions in the project → `tied` has both, `picked` is the more recently active, `needsCheck` true.
  - Review rules: `relatedSession`'s match wins; else an idle session with `projectOf(cwd) === <repo's last segment>`; nothing → `matched` false, `picked` null, `needsCheck` true when another preselectable session runs, false on an empty board.
  - myPr rules: `card.pr.url === pr.url` wins; else an idle same-repo session.
  - `candidateOf` cuts a 300-char snippet to 200 and carries id, name, cwd, branch, PR url and state.
- [ ] **Step 2:** `pnpm vitest run src/session-fit.test.ts` — FAIL (module missing).
- [ ] **Step 3: Implement** the module. Within a rule, sort by `stateSince` descending, except the project/repo rules which put idle (and completed) before working. State words for labels: idle `idle`, working `working`, awaiting `awaiting a decision`, completed `completed`.
- [ ] **Step 4:** the test passes; `pnpm exec tsc --noEmit` clean.
- [ ] **Step 5: Commit** `feat: find the running session that fits a My Work task`.

### Task 3: Send to in the new-session form

**Files:**
- Modify: `src/newsession.ts`
- Test: `src/newsession-flow.test.ts`, `src/newsession.test.ts`

**Interfaces:**
- Consumes: `sendable`, `sessionLabel` (Task 2).
- Produces: `NewSessionPreset` gains `sendTo?: SendTo` with `interface SendTo { sessions: Card[]; picked: string | null; check?: Promise<{ session: string; why: string } | null>; newLabel: string; onNew?: () => void }`. `picked` is a session id, or null for new; `check` is the brain check in flight, whose answer (when it names a listed, preselectable session) replaces `picked`.

- [ ] **Step 1: Failing tests** (flow tests, with `invoke` mocked as in the file's existing preset tests and two cards `s1` idle `maya-fix` PR 110, `s2` awaiting):
  - `it("Send to lists the sessions, the fitting one chosen, and hides the new-session fields")`: options read `["maya-fix · idle · PR #110", "<s2 label>", "New session"]` in that order, value `s1`, `s2`'s option disabled with title `Answer its question first`; `select[name=machine]`, `select[name=dir]` and `input[name=name]` absent; the button reads `Send`.
  - `it("Send types the prompt into the chosen session")`: click Send → `invoke("send_reply", { sessionId: "s1", text: "<prompt>", attachments: [] })`; after it resolves the toast reads `Sent to maya-fix` and the form closes.
  - `it("a failed send keeps the form open with the error")`: `send_reply` rejects `"Session is no longer running."` → status shows it, form open, Send to still lists the sessions.
  - `it("New session gives back today's form")`: choosing `New session` shows the machine/folder fields and `Start`, with the preset prompt kept.
  - `it("New review session calls onNew and closes")`: with `newLabel: "New review session"` and `onNew` a spy, choosing it then pressing Start calls the spy once and closes; `start_session` is not called.
  - `it("Maya is checking holds Send until the check lands, then picks its answer")`: `check` a pending promise → status `Maya is checking…`, Send disabled; resolve with `{ session: "s1", why: "It is on PR #110" }` → value `s1`, hint shows the reason, Send enabled.
  - `it("a late check does not override the user's choice")`: change Send to to `New session` before the check resolves `s1` → value stays new.
  - Without `sendTo`, every existing test still passes unchanged.
- [ ] **Step 2:** `pnpm vitest run src/newsession-flow.test.ts src/newsession.test.ts` — FAIL.
- [ ] **Step 3: Implement.** Model: `sendTo` on `current` and a model field `sendTarget: string | null` (the chosen id; null = new) plus `checking: boolean`, `checkWhy: string`. Render Send to first when `sendTo` is set; when `sendTarget` is a session, render only Send to, the prompt and Send (the status line stays). `capture()` reads the select. Send: `invoke("send_reply", …)` then `showToast("Sent to <name>")` and close; errors to `status`. New with `onNew`: call it and close instead of `start_session`. The check: on resolve, apply only if `current` is the same form and the user has not changed Send to since opening (track a `sendTouched` flag set by the select's change handler).
- [ ] **Step 4:** tests pass; full `pnpm test` and `tsc` clean.
- [ ] **Step 5: Commit** `feat: send a prompt to a running session from the new-session form`.

### Task 4: My Work's buttons route through Send to

**Files:**
- Modify: `src/mywork.ts` (deps, `buttons`, click cases), `src/mywork-model.ts` (prompt builders), `src/main.ts`, `src/mobile/main.ts`
- Test: `src/mywork.test.ts`, `src/mywork-model.test.ts`, `src/mobile/mywork-phone.test.ts`

**Interfaces:**
- Consumes: Tasks 1–3.
- Produces: `MyWorkDeps` gains `clonesDir?: () => string | null`, `pickSession?(task: string, candidates: Candidate[]): Promise<{ session: string; why: string } | null>`, `reviewPrompt?(pr: ReviewPr): Promise<string>`; `startFor(preset)` unchanged in shape (the preset now may carry `sendTo`). `mywork-model.ts`: `addressPrompt(pr: ReviewPr): string` → `` `Address the review on ${pr.url}.` ``; `taskText(...)` for the brain: an action item's prompt, or `"<review|address the review on> <repo> #<n>: <title> (<url>)"`.

- [ ] **Step 1: Failing tests:**
  - ▷ on an action item whose source session is on the board → `deps.startFor` gets a preset whose `sendTo.picked` is that id and `sendTo.newLabel` is `New session`; with no running session, `sendTo` lists none and `picked` is null.
  - A tie → `deps.pickSession` is called once with the tied candidates (via `candidateOf`) and the preset's `check` resolves to its answer; with no `pickSession` (phone), no call and `picked` is the most recent.
  - Review with a fitting session → `deps.reviewPrompt` called, `startFor` gets that prompt, `sendTo.newLabel` `New review session`, and `onNew` calls `deps.review(pr)`; Review with no running session → `deps.review(pr)` at once, `startFor` not called.
  - A changes-requested Your PR row has a button labelled `Address the review` before `Open on GitHub`; an approved one has none; clicking it gives `startFor` the prompt `Address the review on https://github.com/acme/web/pull/3.` and `sendTo.picked` the session whose `pr.url` matches.
  - Update `buttons_are_icons_with_labels` for the new myPr button; the phone fixture gains nothing it must provide (all new deps are optional).
- [ ] **Step 2:** `pnpm vitest run src/mywork.test.ts src/mywork-model.test.ts src/mobile` — FAIL.
- [ ] **Step 3: Implement.** A helper in `mywork.ts`, `sendToFor(task: FitTask, text: string, page): SendTo`, builds `{ sessions: fit.sessions, picked: fit.picked?.sessionId ?? null, check, newLabel, onNew }` where `check` is `needsCheck(fit) && deps.pickSession ? deps.pickSession(text, (fit.tied.length > 1 ? fit.tied : fit.sessions.filter((c) => sendable(c).preselect)).map(candidateOf)) : undefined`. Review: when `!fit.matched && !needsCheck(fit)`, call `deps.review(pr)` as today; when `deps.reviewPrompt` is absent (phone), also as today. The new myPr button: `iconButton("play", "Address the review", "todo__btn")`, action `todo-address`. Desktop deps: `clonesDir: () => clonesDir`, `pickSession: (task, candidates) => invoke("pick_session", { task, candidates })`, `reviewPrompt: (pr) => invoke("review_prompt", { forge: pr.forge, repo: pr.repo, number: pr.number })`. Phone: none of the three.
- [ ] **Step 4:** tests pass; `pnpm test`, `tsc` clean.
- [ ] **Step 5: Commit** `feat: offer the running session that fits from My Work's buttons`.

### Task 5: Hold the To do list still under the pointer

User request (2026-12-01, approved design): when an item is ticked, it stays where it is while the pointer is over the To do column, and for 1 second after the pointer leaves, so the user does not click another row's buttons by accident.

**Files:**
- Modify: `src/mywork.ts` (page state, `paint`/`renderTodo` ordering, pointer listeners in `wire`)
- Test: `src/mywork.test.ts`

**Interfaces:**
- Produces: `export const HOLD_MS = 1000;` in `src/mywork.ts`; `Ui.hold: { order: string[]; gone: Map<string, TodoRow> } | null` (or equivalent private state); no change to `MyWorkDeps`.

**Behaviour (the approved design):**
- While the pointer is over the To do column (`pointerenter` on `.column--todo`, delegated from the pane), rows keep the order they had when the pointer came in: a ticked item crosses off in place, a PR row that ticked itself stays in place, edits change a row's text in place.
- `HOLD_MS` after `pointerleave` the hold ends and the page repaints in the normal order (done rows at the bottom). Coming back in before then cancels the timer and keeps the hold.
- A row whose key disappears while held stays in its place, rendered greyed (`todo__row--gone`) with no buttons and an inert tick, until the hold ends.
- A row whose key is new while held is appended after the held rows.
- Touch works the same through pointer events: the hold starts on `pointerdown`/`pointerenter` in the column and ends `HOLD_MS` after the pointer leaves (a finger lift fires `pointerleave`).
- Repaints still use `morph`; the held rows keep their nodes.

- [ ] **Step 1: Failing tests** in `src/mywork.test.ts` (use `vi.useFakeTimers()`; dispatch `new PointerEvent("pointerenter")`/`"pointerleave"` on the `.column--todo` element — jsdom lacks `PointerEvent` in older versions, so fall back to `new Event("pointerenter")` if needed):
  - `it("a ticked item keeps its place while the pointer is over the list")`: items a, b, c open; pointer enters; re-render with b closed as done → row order still a, b, c and b has `todo__row--done`.
  - `it("the list sorts itself HOLD_MS after the pointer leaves")`: continue: pointerleave; advance `HOLD_MS - 1` → still a, b, c; advance 1 → a, c, b.
  - `it("coming back in before the second is up keeps the hold")`: pointerleave, advance 500, pointerenter, advance 1000 → order unchanged.
  - `it("a row that disappears while held stays greyed in place")`: held, re-render without b → a, b, c with b `todo__row--gone` and no buttons in it; after leave + `HOLD_MS` → a, c.
  - `it("a new row while held goes last")`: held, re-render adding d (newest) → a, b, c, d; after the hold ends d moves to its sorted place.
  - `it("with no pointer over the list, nothing is held")`: re-render with b done and no pointer events → b at the bottom at once.
- [ ] **Step 2:** `pnpm vitest run src/mywork.test.ts` — FAIL.
- [ ] **Step 3: Implement.** Keep the hold on the `Page` (not module state). `pointerenter` captures the current `page.rows` keys as the order; each paint while held orders fresh rows by that list, keeps vanished rows (last rendered copy, marked gone), appends new ones. `pointerleave` sets a `HOLD_MS` timer that clears the hold and calls `paint`; clear the timer on re-enter. Do not let the hold affect the Working/Awaiting/Idle/Completed columns.
- [ ] **Step 4:** tests pass; `pnpm test`, `tsc` clean.
- [ ] **Step 5: Commit** `feat: hold My Work's To do list still while the pointer is over it`.

### Task 6: Docs and release 0.66.0

**Files:** `docs/DEVELOPING.md` (My Work "The page" bullet: Send to, the rules, the brain check, `pick_session`, `review_prompt`), `README.md` (the My Work line: Maya offers the session already on it), `RELEASE_NOTES.md` (`# 0.66.0`, `## New`), version files.

- [ ] **Step 1:** Edit the docs (also describe the To do hold); release notes in plain words, including that a crossed-off item stays put while your pointer is over the list and moves down a second after you leave: the buttons offer the session already working on it (the one that added the item, or is on the PR, or is idle in the project), with Maya deciding when it is unclear; you still choose before anything is sent; a new session stays one choice away; Review and Address the review on your PR do the same.
- [ ] **Step 2:** `sh scripts/set-version.sh 0.66.0`; check `Cargo.lock` changed.
- [ ] **Step 3:** `pnpm test`, `pnpm exec tsc --noEmit`, `cargo test --workspace` (rerun a flaky fake-agent test once before debugging).
- [ ] **Step 4:** Commit the docs (`docs: describe sending a My Work task to a running session`), then `chore(release): 0.66.0`.
