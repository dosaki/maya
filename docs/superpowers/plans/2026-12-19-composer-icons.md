# Composer icons and Enter on the phone Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Attach and Stop become icon buttons in a fixed column beside a session's message box, and Enter adds a line in every message box on the phone.

**Architecture:** `src/keys.ts` gains a page-wide switch the phone turns on (as `setComposerOptions` does in `src/modal.ts`), read by `composerKey` and by a hint helper the placeholders use. `renderModal` puts Attach and a Stop slot in a `.modal__side` column; `patchModal` swaps the slot, not the button.

**Tech Stack:** TypeScript, vitest + jsdom, CSS in `src/styles.css`.

**Spec:** docs/superpowers/specs/2026-12-19-composer-icons-design.md

## Global Constraints

- Icon buttons keep a tooltip and an accessible name (`iconButton` sets both).
- Stop's slot keeps its size when there is nothing to stop.
- Send is unchanged. The Chat tab's Stop keeps its words.
- Desktop Enter follows the key settings as today.
- Repaints must not replace the message box (focus, caret and draft survive).

## Review Focus

- A one-line field on the phone (folder path, name): Enter still acts.
- Enter while an IME composes: left alone, as today.
- A session with nothing to stop on the phone: the column still holds the slot, so the box does not resize when a turn starts.
- A question menu open: Stop goes to the menu's foot, as an icon.
- `patchModal` with Stop appearing and going: the slot is swapped and the textarea is the same node.

---

### Task 1: Enter adds a line on the phone

**Files:** Modify `src/keys.ts`, `src/modal.ts`, `src/newsession.ts`, `src/mobile/main.ts`. Test `src/keys.test.ts`, `src/modal.test.ts`.

**Interfaces — Produces:** `setEnterAddsLine(on: boolean): void`; `keyHint(verb: string, button: string): string` ("tap Send to send" when on, else "↵ to send").

- [ ] Test `on the phone, Enter in a text box is left to the box`: with `setEnterAddsLine(true)`, a plain Enter and a Send combo in a textarea call no send and are not prevented; in an `<input>` Enter still sends. `keyHint("send", "Send")` is `"tap Send to send"`, and `"↵ to send"` when off.
- [ ] Run `npx vitest run src/keys.test.ts`: fails (no export).
- [ ] Implement in `src/keys.ts`; use `keyHint` for the session box placeholder (`src/modal.ts`) and the two prompts in `src/newsession.ts` (verb "start" with button "Start", "send" with "Send"); `src/mobile/main.ts` calls `setEnterAddsLine(true)`.
- [ ] Test in `src/modal.test.ts`: with `setEnterAddsLine(true)` the session placeholder contains `(tap Send to send`.
- [ ] Run `npx vitest run src/keys.test.ts src/modal.test.ts src/newsession.test.ts`: pass. Commit.

### Task 2: Attach and Stop as icons in a fixed column

**Files:** Create `src/assets/icons/attach.svg`. Modify `src/icons.ts`, `src/modal.ts`, `src/styles.css`. Test `src/modal.test.ts`, `src/icons.test.ts`.

- [ ] Tests: the composer has `.modal__side` after the textarea and before Send, holding Attach (when on) then `.modal__stop-slot`; the slot exists, empty, with nothing to stop; Attach and Stop show only an `svg` (`textContent` ""), `aria-label` "Attach files" and "Stop"; `patchModal` from idle to working puts Stop in the slot and keeps the same textarea node. `icons.test.ts` covers `attach`.
- [ ] Run: fail.
- [ ] Implement: paperclip SVG (16×16 viewBox, stroke `currentColor`); `stopButton(..., "icon", ...)`; `swap(".modal__composer .modal__stop-slot")` in `patchModal`. CSS: `.modal__side` a column with `gap: 6px`, `align-self: flex-start`; `.modal__stop-slot` and its button 32×32.
- [ ] Run `npm test`: pass. Commit.

### Task 3: Release 0.79.0

- [ ] `sh scripts/set-version.sh 0.79.0`, a `# 0.79.0` section with `## New` bullets for both changes, one `chore(release): 0.79.0` commit.
