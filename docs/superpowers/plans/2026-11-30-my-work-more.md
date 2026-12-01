# My Work: Working, who rows come from, Start from an item — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** My Work gains a Working column, names who each PR and deployment row comes from, and gets a button that opens the new-session form filled in from an action item.

**Architecture:** All page work is in the shared TypeScript page (`src/`), which the desktop and the phone both use; the only Rust change is the text of the done rows the main writes (`src-tauri/src/work_app.rs`). The start button reuses the + form (`src/newsession.ts`) with a preset; nothing new crosses the network.

**Tech Stack:** TypeScript (vitest + jsdom), Rust (cargo test), Tauri 2.

**Spec:** `docs/superpowers/specs/2026-11-30-my-work-more-design.md`

## Global Constraints

- Repaint with `morph` (already how `src/mywork.ts` paints); listeners stay delegated from the pane.
- Agent-written text (titles, details, links) is only ever set as text (`textContent`, `.value`), never as HTML.
- The "from" separator is exactly ` · from ` (middle dot, spaces either side).
- The button's title and `aria-label` are exactly `Start a session for this`.
- Column titles: `To do`, `Working`, `Awaiting decision`, `Completed` on the desktop; strip chips `To do`, `Working`, `Awaiting`, `Completed` on the phone.
- Version 0.65.0, set with `sh scripts/set-version.sh 0.65.0` in its own `chore(release): 0.65.0` commit with the `RELEASE_NOTES.md` section (see CLAUDE.md).
- Commit messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- `cargo clippy` already fails on `main`; the bar is no new warnings in touched code.

## Review Focus

1. A preset folder that the user then changes by switching machine: the new machine's folders are searched for the same path again, and an absent match leaves the form's usual default (Task 3 test `a machine switch looks for the item's folder again`).
2. A Windows path (`C:\Users\me\dev\maya`) in `source.dir`: segments split on `\` too (Task 3 test in `folderFor`).
3. Closing a form opened from an item right after typing in it: the + draft is unchanged (Task 3 test).
4. A done action item never offers Start (Task 4 test).
5. An action item whose `source` is absent or null: Start still works with this computer and Maya choosing (Task 4 `startPreset` test).

---

### Task 1: Who each row comes from

**Files:**
- Modify: `src/mywork-model.ts` (`prRow`, `runRow`)
- Modify: `src-tauri/src/work_app.rs` (`pr_done`, `run_done`)
- Test: `src/mywork-model.test.ts`, the `#[cfg(test)]` module of `src-tauri/src/work_app.rs`

**Interfaces:**
- Produces: row `line` texts as in the spec's table; no signature changes.

- [ ] **Step 1: Write the failing tests** in `src/mywork-model.test.ts` (reuse the file's existing fixtures for `ReviewPr` / `DeploymentRun`):
  - `it("a review row says who the PR is from")`: line is `["acme/web #12 · from alice"]` for author `alice`.
  - `it("a reviewed PR of yours says who reviewed it")`: with `prReviewers: ["bob", "carol"]`, line `["acme/web #3 · from bob, carol"]`; with `[]`, line `["acme/web #3"]`.
  - `it("a deployment row says who started the run")`: actor `dave`, line `["acme/web · main · from dave"]`; actor `""`, line `["acme/web · main"]`.
  In `work_app.rs` tests: `pr_done_names_who_it_is_from` (review → `"acme/web #12 · from alice"`, myPr with reviewers → `"acme/web #3 · from bob, carol"`, none → `"acme/web #3"`) and `run_done_names_who_started_it` (`"acme/web · main · from dave"`, empty actor → `"acme/web · main"`). Update the existing test fixture at `work_app.rs` that builds `line: "acme/web #3 · omar"` only if it asserts the built text.
- [ ] **Step 2: Run them to see them fail:** `pnpm vitest run src/mywork-model.test.ts` and `cargo test -p maya --lib work_app` — FAIL on the line texts.
- [ ] **Step 3: Implement.** In `prRow`, `runRow`, `pr_done`, `run_done`, put ` · from <names>` after the existing text when the names are non-empty (`actor.trim()` for a run).
- [ ] **Step 4: Run the tests again** (same commands) — PASS; then `pnpm test` and `cargo test -p maya` — no other failures.
- [ ] **Step 5: Commit** `feat: say who each PR and deployment on My Work comes from`.

### Task 2: The Working column

**Files:**
- Modify: `src/mywork.ts` (`MyWorkColumn`, `paint`), `src/styles.css:924` (`.mywork` grid), `src/mobile/strip.ts` (`WorkColumn`, `WORK_COLUMNS`), `src/mobile/mywork-tab.ts` (`workCounts`)
- Test: `src/mywork.test.ts`, `src/mobile/strip.test.ts`, `src/mobile/mywork-phone.test.ts`

**Interfaces:**
- Produces: `MyWorkColumn = "todo" | "working" | "awaiting" | "completed"`; `WorkColumn` the same; `workCounts(...)` returns a `working` count.

- [ ] **Step 1: Write the failing tests:**
  - `src/mywork.test.ts` `it("shows To do, Working, Awaiting decision and Completed")`: the desktop render's column titles in order are `["To do", "Working", "Awaiting decision", "Completed"]`; a `working` card appears in the Working column and not in Awaiting.
  - `src/mywork.test.ts` `it("the phone shows the Working column when picked")`: `{ layout: "phone", column: "working" }` renders only the Working column.
  - `src/mobile/strip.test.ts`: `renderWorkStrip` chip names are `["To do", "Working", "Awaiting", "Completed"]`.
  - `src/mobile/mywork-phone.test.ts` (or the test file that covers `workCounts`): `working` counts the board's `working` cards.
- [ ] **Step 2: Run them to see them fail:** `pnpm vitest run src/mywork.test.ts src/mobile` — FAIL.
- [ ] **Step 3: Implement.** Add `working: () => cardColumn(page, "working", "Working")` and put `"working"` second in the desktop order; add the type member, the strip entry `{ column: "working", title: "Working" }` second, and the count. CSS: `.mywork` becomes `grid-template-columns: repeat(4, minmax(0, 1fr))` (equal widths, as the spec says). Check the phone strip has a `strip__tab--working` colour rule already (the Sessions strip uses it); add one alongside the other `strip__tab--*` rules if not.
- [ ] **Step 4: Run the tests again** — PASS; `pnpm test` — no other failures; `pnpm exec tsc --noEmit` clean.
- [ ] **Step 5: Commit** `feat: show working sessions on My Work`.

### Task 3: The new-session form takes a preset

**Files:**
- Modify: `src/newsession.ts`
- Test: `src/newsession.test.ts` (pure helpers), `src/newsession-flow.test.ts` (the opener, which already mocks `invoke`)

**Interfaces:**
- Produces (all exported from `src/newsession.ts`):
  - `interface NewSessionPreset { prompt: string; machine: string | null; path: string | null }`
  - `folderFor(path: string, dirs: string[]): string | null` — splits on `/` and `\`, drops empty segments, walks from the last segment back, returns the first segment equal to a member of `dirs`, else null.
  - `presetMachine(name: string | null, choices: MachineChoice[]): string | null` — the `value` of the choice whose `value` equals `name`, when `name` is non-empty; else null.
  - `openNewSession(preset?: NewSessionPreset): Promise<void>` — unchanged without a preset.

- [ ] **Step 1: Write the failing tests:**
  - `folderFor`: `("/Users/me/dev/maya", ["maya","web"]) → "maya"`; `("/Users/me/dev/maya/.worktrees/fix", ["maya","fix-other"]) → "maya"`; `("C:\\Users\\me\\dev\\maya", ["maya"]) → "maya"`; `("/Users/me/dev", ["maya"]) → null`; `("", ["maya"]) → null`.
  - `presetMachine`: `("Laptop", [{name:"This Mac",value:""},{name:"Laptop",value:"Laptop"}]) → "Laptop"`; `("Gone", same) → null`; `(null, same) → null`; `("", same) → null`.
  - Flow (`newsession-flow.test.ts`), with `list_machines` answering a connected `Laptop` and `list_project_dirs` answering per machine:
    - `it("a preset fills the prompt and picks the item's machine and folder")`: `openNewSession({ prompt: "Rotate the token\n\nhttps://x", machine: "Laptop", path: "/Users/me/dev/maya" })` → the prompt textarea holds that text, the machine select is `Laptop`, the folder select is `maya`.
    - `it("a preset with an unknown machine stays on this computer and lets Maya choose")`: machine `Gone`, path with no offered folder → machine `""`, folder `""`.
    - `it("a machine switch looks for the item's folder again")`: preset path `/x/maya`; switch the machine select to one whose folders include `maya` → folder `maya`; to one without → that machine's usual default.
    - `it("a form opened from an item leaves the + draft alone")`: type `my draft` in a plain + form and close it; open with a preset, edit the textarea, close; open plain + → textarea is `my draft`. Same after a successful start from a preset (mock `start_session` to resolve).
- [ ] **Step 2: Run them to see them fail:** `pnpm vitest run src/newsession.test.ts src/newsession-flow.test.ts` — FAIL.
- [ ] **Step 3: Implement.** Keep the preset on `current` (`preset: NewSessionPreset | null`). With a preset: the model starts with `prompt: preset.prompt` and `name: ""`; once the machine list arrives, `presetMachine` picks the machine (via `chooseMachine`) when it differs from the current one; on the phone path (no local machine) use it in place of `machines[0].value` when it matches. In `loadDirs`, after `me.model.dirs = dirs`, when `me.preset?.path` set `me.model.dir = folderFor(path, dirs)` when that is non-null (so on an assistant the form's first-folder rule still applies when nothing matches). In `closeNewSession` and after a successful `start`, touch `draft`/`draftName` only when `current.preset` is null.
- [ ] **Step 4: Run the tests again** — PASS; `pnpm test` — no other failures.
- [ ] **Step 5: Commit** `feat: open the new-session form filled in from a preset`.

### Task 4: The Start button on action items

**Files:**
- Create: `src/assets/icons/play.svg` (an outlined right-pointing triangle, `stroke="currentColor"`, `fill="none"`, same `viewBox` and stroke width as `src/assets/icons/reply.svg`)
- Modify: `src/icons.ts` (register `play` with the My Work icons), `src/mywork-model.ts` (`startPreset`), `src/mywork.ts` (`MyWorkDeps.startFor`, `buttons`, click case), `src/main.ts` and `src/mobile/main.ts` (`myWorkDeps.startFor`)
- Test: `src/mywork-model.test.ts`, `src/mywork.test.ts`, `src/mobile/mywork-phone.test.ts` (deps fixture gains `startFor: vi.fn()`)

**Interfaces:**
- Consumes: `NewSessionPreset`, `openNewSession(preset)` from Task 3.
- Produces: `startPreset(item: ActionItem): NewSessionPreset` in `src/mywork-model.ts`; `MyWorkDeps.startFor(preset: NewSessionPreset): void`.

- [ ] **Step 1: Write the failing tests:**
  - `startPreset`: title `"  Rotate the token "`, detail `"It expires Friday"`, link `"https://x/1"`, source `{ machine: "Laptop", dir: "/d/maya", ... }` → `{ prompt: "Rotate the token\n\nIt expires Friday\n\nhttps://x/1", machine: "Laptop", path: "/d/maya" }`; no detail or link and `source: null` → `{ prompt: "Rotate the token", machine: null, path: null }`; a blank detail is left out.
  - `src/mywork.test.ts` `it("an open action item offers Start, which hands its preset to startFor")`: the row has a button with `aria-label` `Start a session for this` before `Open session` (when the row has a session); clicking it calls `deps.startFor` once with `startPreset(item)`.
  - `it("done items and other rows have no Start")`: a done action item, a review row, a Your PR row and a deployment row have no such button.
- [ ] **Step 2: Run them to see them fail:** `pnpm vitest run src/mywork-model.test.ts src/mywork.test.ts src/mobile` — FAIL.
- [ ] **Step 3: Implement.** In `buttons`, for `r.kind === "action" && !r.done`, add `action(iconButton("play", "Start a session for this", "todo__btn"), "todo-start")` first. The click case `"todo-start"` finds the item in `page.view.snapshot.actions` by `r.actionId` and calls `deps.startFor(startPreset(item))`. Desktop and phone deps: `startFor: (p) => { closeResume(); void openNewSession(p); }` (each file's own `closeResume` as its `newSession` uses).
- [ ] **Step 4: Run the tests again** — PASS; `pnpm test` and `pnpm exec tsc --noEmit` clean.
- [ ] **Step 5: Commit** `feat: start a session from an action item on My Work`.

### Task 5: Docs and release 0.65.0

**Files:**
- Modify: `docs/DEVELOPING.md` (the `## My Work` section: the Working column, the "from" lines, Start opening the + form with a preset and leaving the draft alone), `README.md:37` (the My Work line: working sessions beside the list; who each PR and deployment comes from; start a session for an item)
- Modify: `RELEASE_NOTES.md` (new `# 0.65.0` section at the top, `## New` only), version files via `sh scripts/set-version.sh 0.65.0`

- [ ] **Step 1:** Edit the docs and add the release notes. Bullets, in plain words for people who use Maya: My Work shows the sessions that are working, in their own column (and on the phone); the review, Your PR and deployment rows say who they come from; a to do item has a button that opens the new-session form with the item already written as the prompt, its machine and folder chosen when Maya knows them, and Maya choosing the folder otherwise.
- [ ] **Step 2:** `sh scripts/set-version.sh 0.65.0`, then check `git diff --stat` lists `Cargo.lock` (memory: set-version can leave it; run `cargo metadata --format-version 1 >/dev/null` if not).
- [ ] **Step 3: Verify:** `pnpm test`, `pnpm exec tsc --noEmit`, `cargo test --workspace` (the fake-agent process tests are known to flake once; rerun before debugging).
- [ ] **Step 4: Commit** docs as `docs: describe My Work's Working column and Start`, then the bump and notes as `chore(release): 0.65.0`.
