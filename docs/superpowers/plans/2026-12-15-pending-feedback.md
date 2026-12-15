# Feedback While a Click Waits on Maya — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every button that waits on the backend shows a spinner after 150 ms and cannot be clicked twice; Dismiss, My Work complete / reopen / delete and the viewer's Rename show their result at once and undo it on failure.

**Architecture:** One module, `src/pending.ts`, holds the names of the actions in flight and marks the buttons that carry a matching `data-pending` attribute (`aria-busy`, `is-pending`, `disabled`). Each painter calls `pending.apply(root)` after it repaints, because `morph` strips attributes the fresh render lacks. The spinner is pure CSS on `.is-pending`, so no node is replaced.

**Tech Stack:** TypeScript, vanilla DOM, vitest + jsdom, Tauri `invoke`, Playwright WebKit for the layout check.

**Spec:** `docs/superpowers/specs/2026-12-15-pending-feedback-design.md`

## Global Constraints

- `SHOW_AFTER_MS = 150`, `MIN_SHOWN_MS = 400`; rename override lasts at most `10_000` ms.
- Never replace a node to show or clear the spinner: attributes, classes and the `disabled` property only (CLAUDE.md hover pitfall).
- Errors keep their current place: toasts, the viewer's status line, the rows' error lines. `pending.run` rethrows.
- No backend change.
- A click still goes through the click guard (`allowClick`) where it does today; an optimistic move must not bypass it.
- The marks must also appear on a pane the board's painter skips (covered or hidden): `pending` itself calls `apply(document)` whenever a name is shown or cleared.
- Version 0.71.0 via `sh scripts/set-version.sh 0.71.0`, committed with `RELEASE_NOTES.md` as `chore(release): 0.71.0`; check `Cargo.lock` changed.
- Placeholders in Markdown are written `\<word>`.

## Review Focus

1. A button that is already disabled for its own reason (Stop inside the open delay, Approve without the mirror switch) must stay disabled after its spinner clears — Task 1 test `keeps a button disabled that was disabled before`.
2. A repaint during the 150 ms before the spinner shows, then the spinner showing on the fresh node, must work: the name, not the node, is what is tracked — Task 1 test `marks a node that a morph put in place after the click`.
3. An action that finishes in under 150 ms must never flash a spinner, and one that shows must not vanish before 400 ms — Task 1 timing tests.
4. A `work` event arriving while My Work's command runs must not undo the optimistic tick — Task 5 test `keeps the overlay over a work event mid-command`.
5. A second click while the first runs must not send twice, including on the viewer's Send, where the composer lock already exists — Task 3 test `a second Send while one runs does not send`.

---

### Task 1: `src/pending.ts` and the spinner CSS

**Files:**
- Create: `src/pending.ts`
- Test: `src/pending.test.ts`
- Modify: `src/styles.css` (next to `@keyframes maya-spin`, line ~704)
- Test: `src/pending-css.test.ts`

**Interfaces:**
- Produces:
  ```ts
  export const SHOW_AFTER_MS = 150;
  export const MIN_SHOWN_MS = 400;
  export interface Pending {
    /** Runs `work` under `name`. Resolves undefined, without calling `work`, while `name` already runs. Rethrows. With `name` undefined it just runs `work`. */
    run<T>(name: string | undefined, work: () => Promise<T>): Promise<T | undefined>;
    running(name: string): boolean;
    /** Marks or unmarks every `[data-pending]` under `root` from the shown names. */
    apply(root: ParentNode | null | undefined): void;
  }
  export function makePending(root?: () => ParentNode): Pending; // root defaults to () => document
  export const pending: Pending;
  /** The `data-pending` name of the control `el` is in, or undefined. */
  export function pendingName(el: Element | null | undefined): string | undefined;
  ```

- [ ] **Step 1: Write the failing tests** in `src/pending.test.ts` (fake timers, `makePending(() => document.body)`, a `<button data-pending="x">` in the body):
  - `does not mark before 150 ms`: run a never-resolving work; at 149 ms the button has no `aria-busy`.
  - `marks after 150 ms`: at 150 ms `aria-busy="true"`, class `is-pending`, `disabled === true`.
  - `never marks a quick action`: work resolves at 100 ms; advance to 1000 ms; never marked (spy on `setAttribute` or check after each tick).
  - `holds the mark for 400 ms once shown`: resolve at 200 ms; still marked at 549 ms; unmarked at 550 ms.
  - `ignores a second run while one runs`: second `run("x", w2)` resolves `undefined` and `w2` is not called; after the first ends, `run("x", w3)` calls `w3`.
  - `rethrows and clears on failure`: work rejects at 300 ms → `run` rejects with the same error; after 550 ms unmarked and `running("x") === false`.
  - `keeps a button disabled that was disabled before`: button starts `disabled`; after the cycle it is still `disabled`.
  - `marks a node that a morph put in place after the click`: start run; at 50 ms `morph(old, fresh)` with a fresh button lacking the marks; at 150 ms the button on screen is marked. Then `morph` again while shown and call `apply(body)` → marked again.
  - `runs work without a name`: `run(undefined, w)` calls `w` and marks nothing.
  - `pendingName` returns the closest `[data-pending]` ancestor's value.
- [ ] **Step 2: Run** `pnpm vitest run src/pending.test.ts` — Expected: FAIL (module not found).
- [ ] **Step 3: Implement `src/pending.ts`.** State: `running: Set<string>`, `shown: Map<string, number>` (shown-since time). `run` adds to `running`, starts a 150 ms timer that moves the name to `shown` and calls `apply(root())`; on settle, if never shown clear the timer and drop it; if shown, wait until `shownSince + 400` then drop and `apply(root())`. `apply`: for each `[data-pending]` element, when its name is shown and it lacks `is-pending`: store `data-pending-was-disabled` (`"1"`/`"0"`), set `disabled`, `aria-busy="true"`, add `is-pending`; when not shown and it has `is-pending` (or `aria-busy`): remove both, restore `disabled` from the stored value (default false), remove the stored attribute. After a morph the marks are gone but `data-pending-was-disabled` may be too — in that case the fresh render's own `disabled` is the truth, so store it again before setting.
- [ ] **Step 4: Run** the test — Expected: PASS.
- [ ] **Step 5: Write `src/pending-css.test.ts`** (read `styles.css` as the other `*-css.test.ts` files do) asserting the stylesheet has: a `.is-pending` rule with `cursor: progress`; `.is-pending > *` with `visibility: hidden`; `.is-pending::after` using `maya-spin`; and inside `@media (prefers-reduced-motion: reduce)` a `.is-pending::after` with `animation: none`.
- [ ] **Step 6: Add the CSS.** `.is-pending { position: relative; color: transparent !important; cursor: progress; }`, `.is-pending > * { visibility: hidden; }`, `.is-pending::after { content: ""; position: absolute; inset: 0; margin: auto; width: 1em; height: 1em; border: 2px solid var(--pending-ring, var(--text)); border-right-color: transparent; border-radius: 50%; animation: maya-spin 0.8s linear infinite; }`, and the reduced-motion rule with `animation: none; opacity: .6` plus `.is-pending { opacity: .7 }`. The ring cannot use `currentColor` (it is transparent), hence `--pending-ring`; a primary or gold button sets it to its own text colour.
- [ ] **Step 7: Run** `pnpm vitest run src/pending.test.ts src/pending-css.test.ts` — PASS.
- [ ] **Step 8: Commit** `feat: pending helper and spinner for buttons that wait on Maya`.

---

### Task 2: Session cards and the board

**Files:**
- Modify: `src/card.ts` (Close, the PR pill, Terminal), `src/types.ts:66` (`compactButton`), `src/answer.ts:99` (`stopButton`), `src/options.ts:42` (answer option buttons), `src/main.ts` (`act`, `focus`, `compact`, `closeSession`, `openPr`, `stop`, the answer handler, and the `makePanes` map at line ~65)
- Test: `src/card.test.ts`, `src/board.test.ts` (or the file that tests `act`), `src/options.test.ts`

**Interfaces:**
- Consumes: `pending`, `pendingName` from Task 1.
- Produces: the card names `card-terminal:<sid>`, `card-pr:<sid>`, `card-compact:<sid>`, `card-close:<sid>`, `card-stop:<sid>`, `card-pick:<sid>:<q>:<i>`. `compactButton(className, name?)` and `stopButton(card, nowMs, className, look, name?)` gain an optional last `name` that sets `data-pending`; the viewer (Task 3) passes its own.

- [ ] **Step 1: Write failing tests:** `renderCard` sets `data-pending` on Close, PR pill, Terminal, Compact, Stop with the names above; an answer option rendered for a card has `data-pending="card-pick:<sid>:<q>:<i>"`.
- [ ] **Step 2: Run** them — FAIL.
- [ ] **Step 3: Set the names** in the renderers.
- [ ] **Step 4: Route the clicks through `pending`.** In `main.ts`, `act(target)` takes `name = pendingName(target)` and each branch runs its `invoke` inside `pending.run(name, …)`; keep each function's toast. `stopGuard.stop` and `answerGuard.pick` stay as they are, called inside `pending.run`.
- [ ] **Step 5: Re-apply after each pane paint.** In the `makePanes` map, wrap each painter: `sessions: () => { drawBoard(); pending.apply(document.getElementById("board")); }`, and the same for `reviews`, `issues`, `deployments`, `mywork` with their host ids.
- [ ] **Step 6: Write a test** in the `act` test file: with a never-resolving `focus_session`, a click on a card's Terminal, then 150 ms, then a board repaint via `morph` and `pending.apply` → the new Terminal button is marked; a second click sends nothing.
- [ ] **Step 7: Run** `pnpm vitest run` — PASS; `pnpm exec tsc --noEmit` clean.
- [ ] **Step 8: Commit** `feat: spinners on the session cards' buttons`.

---

### Task 3: The session viewer

**Files:**
- Modify: `src/modal.ts` — header Open PR / Compact (around line 650), Open terminal (~716), Stop (~755), Apply (~214), Cycle mode (~234), Send (~810), option picks; `paint()` at line ~1086
- Test: `src/modal.test.ts`

**Interfaces:**
- Consumes: `pending`, `compactButton(…, name)`, `stopButton(…, name)`.
- Produces: names `viewer-send:<sid>`, `viewer-terminal:<sid>`, `viewer-pr:<sid>`, `viewer-compact:<sid>`, `viewer-apply:<sid>`, `viewer-mode:<sid>`, `viewer-stop:<sid>`, `viewer-pick:<sid>:<q>:<i>`.

- [ ] **Step 1: Write failing tests:** `renderModal` sets each name above; after `paint()` with a name shown, the button in the host is marked; `a second Send while one runs does not send` (two `trySend` calls with `send_reply` pending → one `invoke`).
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Set the names**, and wrap the handlers in `paint()`'s handler object (`onTerminal`, `onOpenPr`, `onCompact`, `onSetOption` — one name for the Apply button, the run covering every option it sends —, `onCycleMode`, `onStop`, `onPick`) in `pending.run(name, …)`. `guardedSend` and `guardedCommand` run their `invoke` inside `pending.run(viewer-send:<sid>, …)`; the composer lock stays.
- [ ] **Step 4: Call `pending.apply(host)`** at the end of `paint()`, after `patchModal` / `replaceChildren`.
- [ ] **Step 5: Run** `pnpm vitest run src/modal*.test.ts` — PASS.
- [ ] **Step 6: Commit** `feat: spinners on the session viewer's buttons`.

---

### Task 4: Pull Requests, Deployments, Work items, and optimistic Dismiss

**Files:**
- Modify: `src/reviews.ts:300-322` (Terminal, Open PR, Update branch, Review), `src/deployments.ts:33` (`button`, row buttons), `src/workitems.ts:74` (Start, Open item), `src/main.ts` (`reviewAction`, `deploymentAction`, `workItemAction`)
- Create: `moveRun` in `src/deployments.ts`
- Test: `src/reviews.test.ts`, `src/deployments.test.ts`, `src/workitems.test.ts`

**Interfaces:**
- Produces: names `review-terminal:<url>`, `review-open:<url>`, `review-update:<url>`, `review-start:<url>`; `deploy-approve:<runId>`, `deploy-reject:<runId>`, `deploy-open:<runId>`, `deploy-blocker:<runId>`, `deploy-dismiss:<runId>`, `deploy-undismiss:<runId>`; `item-start:<key>`, `item-open:<key>`.
- Produces: `export function moveRun(s: DeploymentState, repo: string, runId: number, toDismissed: boolean): DeploymentState` — moves the run between `runs` and `dismissed`, keeping the rest; a run not found returns `s` unchanged.

- [ ] **Step 1: Write failing tests:** each renderer sets its names; `moveRun` moves a run each way and leaves `s` alone for an unknown run.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Set the names; implement `moveRun`.**
- [ ] **Step 4: Route clicks.** In each `*Action`, run the `invoke` (and `startItem`, `startReview`, `updateBranch`) inside `pending.run(pendingName(target), …)`. The `busy` sets stay.
- [ ] **Step 5: Optimistic Dismiss / Undismiss** in `deploymentAction`: before the `invoke`, `deployments = moveRun(deployments, repo, runId, kind === "dismiss")` and `paintDeployments()`; on failure, `deployments = moveRun(deployments, repo, runId, kind !== "dismiss")`, set the row error as today, repaint.
- [ ] **Step 6: Write a test** for Step 5 with a mocked `invoke`: after the click the row is in `dismissed` before `invoke` resolves; a rejected `invoke` puts it back in `runs` with its error. (If `deploymentAction` is not reachable from a test, extract it into `deployments.ts` as `export async function dismissRun(state, action, deps: { invoke; paint; setState; ui })` and test that.)
- [ ] **Step 7: Run** `pnpm vitest run` — PASS.
- [ ] **Step 8: Commit** `feat: spinners on Pull Requests, Deployments and Work items; Dismiss at once`.

---

### Task 5: My Work, and its optimistic tick / reopen / delete

**Files:**
- Modify: `src/mywork.ts` — `buttons()` (~522), the add line (~406-430), `editForm` (~562), `run()` (~634), `paint()` (~196), `onClick` (~708)
- Modify: `src/mywork-model.ts` — add `withOverlay`
- Test: `src/mywork.test.ts`, `src/mywork-model.test.ts`

**Interfaces:**
- Produces: names `work-<button>:<row key>` where `<button>` is the `data-action` without its `todo-` prefix (`work-start:action:abc`, `work-approve:deploy:…`), and `work-add` for the add line.
- Produces:
  ```ts
  export type Overlay = Map<string /* action id */, "done" | "open" | "deleted">;
  /** `view` with each overlaid action's `closed` replaced: done → { how: "done", by: { kind: "you" }, at: now }; open → null; deleted → { how: "deleted", by: { kind: "you" }, at: now }. */
  export function withOverlay(view: WorkView, overlay: Overlay, now: number): WorkView;
  ```
  `page.ui.overlay: Overlay` (new, starts empty).

- [ ] **Step 1: Write failing tests** in `mywork-model.test.ts` for `withOverlay`: done, open and deleted each change only the named action; an empty overlay returns an equal view.
- [ ] **Step 2: Write failing tests** in `mywork.test.ts`:
  - each button has its `data-pending` name;
  - `ticks at once`: click the tick of an open item with `work_close` pending → the row renders done before the command answers;
  - `undoes on failure`: `work_close` rejects → the row is open again and the toast was called;
  - `keeps the overlay over a work event mid-command`: while `work_close` is pending, `renderMyWork` is called with a fresh view in which the item is still open → the row still renders done;
  - `deletes at once`: Delete in the edit form → the row is gone before the command answers.
- [ ] **Step 3: Run** — FAIL.
- [ ] **Step 4: Implement.** `paint()` builds rows from `withOverlay(page.view, page.ui.overlay, page.now)` and calls `pending.apply(root)` after its `morph`. `run()` takes an optional `overlay?: [id, "done" | "open" | "deleted"]`, sets it and repaints before the `invoke`, and deletes it in `finally` (then repaints, as now); its `invoke` runs inside `pending.run(name, …)` with the clicked control's name (`run` gets the name as a parameter). Wire `todo-done` → `"done"`, `todo-reopen` → `"open"`, `todo-delete` → `"deleted"`. The other buttons that call the backend (`todo-link`, `todo-forge`, `todo-review`, approve / reject, add, save) run under `pending` too.
- [ ] **Step 5: Run** `pnpm vitest run src/mywork*.test.ts` — PASS.
- [ ] **Step 6: Commit** `feat: spinners on My Work, and its ticks show at once`.

---

### Task 6: Viewer Rename shows at once

**Files:**
- Modify: `src/modal.ts` — `rename()` (~1181), the model (`renamedTo?: { name: string; until: number }`), the place the viewer takes a fresh card from the board (search `refreshModal` / where `model.card` is replaced), `renderTitle` input (~152)
- Test: `src/modal.test.ts`

**Interfaces:**
- Produces: `RENAME_HOLD_MS = 10_000` in `modal.ts`.

- [ ] **Step 1: Write failing tests:**
  - `shows the new name at once`: submit a rename with `rename_session` pending → the title reads the new name.
  - `keeps the new name over a stale card`: while pending, a board update gives the old name → the title still shows the new one.
  - `drops the hold when the board catches up or after 10 s`: a card with the new name clears `renamedTo`; with fake timers, after 10 000 ms the title follows the card again.
  - `puts the name back on failure`: `rename_session` rejects → the old name shows and the status line has the error.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement.** `rename(name)` sets `me.model.renamedTo = { name, until: Date.now() + RENAME_HOLD_MS }` and repaints before the `invoke`; on failure deletes it and sets the error status. Where the viewer takes a fresh card, clear `renamedTo` when `card.name === renamedTo.name` or `Date.now() >= until`; the title renders `renamedTo?.name ?? card.name`. Schedule one repaint at `until` so the 10 s expiry shows without another update.
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** `feat: a renamed session shows its new name at once`.

---

### Task 7: The rest of the app

**Files:**
- Modify: `src/newsession.ts` (Start ~450, Send ~541, the other Start ~569), `src/resume.ts` (the resume row/button, ~216 and `resume_session` at ~377), `src/workitems.ts` (the start dialog's Start ~338), `src/update.ts` (the bar's `go` button), `src/devices.ts` (relay join ~124, and its other buttons that `invoke`), `src/settings.ts` (`settingsBtn` and the handlers behind the buttons listed below), and each of those dialogs' paint function
- Test: the matching `*.test.ts` / `*-flow.test.ts`

**Interfaces:**
- Produces: names `new-start`, `new-send`, `resume:<session id>`, `item-dialog-start:<key>`, `update-go`, `relay-join`, `settings-<data-action>`.
- `settingsBtn(label, opts, onClick?: () => void | Promise<unknown>)`: when `onClick` returns a promise, it runs under `pending.run("settings-" + opts.action, …)` and the button carries that `data-pending`.

- [ ] **Step 1: Write failing tests**, one per dialog: the button carries its name, and is marked 150 ms into a pending command and after the dialog repaints. For Settings: a `settingsBtn` whose handler returns a never-resolving promise is marked after 150 ms; one whose handler returns void never is.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement.** Set the names; run each command under `pending`; call `pending.apply(host)` at the end of each dialog's paint. New session keeps "Starting…" / "Sending…"; with the spinner the label is hidden, which is fine. For Settings, make the handlers behind these buttons return their promise (they are wired where `renderSettings` gets its handler object — search `onGitTest:`): `coral-test`, `git-test`, `git-clear`, `check-updates`, the install / remove buttons (line ~1336 and the MCP ones ~1401), `remove-model`, `try-voice`, `regenerate-code`, `pair`, `forget-main`, `new-key-confirm`, `full-disk-access`. Leave buttons that only change the page (`keys-add`, `new-key-cancel`, `Copy`) as they are.
- [ ] **Step 4: Run** `pnpm vitest run` — PASS; `pnpm exec tsc --noEmit` clean.
- [ ] **Step 5: Commit** `feat: spinners on New session, Resume, Settings and the update bar`.

---

### Task 8: Layout check, version and release notes

**Files:**
- Create (scratchpad, not committed): a Playwright WebKit page that loads `src/styles.css` with a card button, a `card__btn`, a `settings__btn` and a `todo__btn`, each with `is-pending`
- Modify: version files via `scripts/set-version.sh`, `RELEASE_NOTES.md`

- [ ] **Step 1: Layout check** in Playwright WebKit with the real `src/styles.css`, both themes: each pending button keeps its width and height (compare bounding boxes with and without `is-pending`), and the ring is centred and visible. Screenshot for the PR.
- [ ] **Step 2: Full suites:** `cargo test --workspace`, `pnpm vitest run`, `pnpm exec tsc --noEmit` — all pass.
- [ ] **Step 3: Bump** `sh scripts/set-version.sh 0.71.0` (check `Cargo.lock` changed), and add at the top of `RELEASE_NOTES.md`:
  ```markdown
  # 0.71.0

  ## New

  - A button that waits on Maya now shows a spinner while it works, and a second click does nothing until it is done: on the session cards, in the session window, on My Work, Pull Requests, Deployments and Work items, in New session, Resume and Settings.
  - Ticking, reopening or deleting an item on My Work, dismissing a deployment, and renaming a session show at once; if Maya cannot do it, the change is put back and Maya says why.
  ```
- [ ] **Step 4: Commit** `chore(release): 0.71.0`.
- [ ] **Step 5: Hand check in the real app** (`maya-run-and-verify` memory): on the Mac, a card's Terminal and Close, the viewer's Send and Apply, a My Work tick, a Dismiss; the spinner shows on a slow one, a quick one does not flicker, and hover still works on the button afterwards.
