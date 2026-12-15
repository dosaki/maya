# Feedback while a click waits on Maya — design

Date: 2026-12-15
Status: approved design, not built

## Intent

Some buttons in Maya take a while: the click goes to the backend, which
may type into a terminal, call a forge, or reach another machine. While
it waits, most buttons show nothing, so the user cannot tell whether the
click landed, and may click again.

The user wants feedback at once: a spinner on the button while Maya
works, or, where the result is something on screen, the result shown at
once and undone if it fails.

The user has noticed the slowness on the session cards, in the session
viewer, and on My Work, Pull Requests and Deployments. Those come first.

Success: every button that waits on the backend shows that it is
working within a fraction of a second and cannot be clicked twice; a
quick action shows no flicker; Dismiss, My Work's complete / reopen /
delete and the viewer's Rename show their result at once and put it back
on failure; nothing loses its hover.

## Goals

- One shared helper, `src/pending.ts`, that every waiting button uses.
- A spinner on the clicked button after 150 ms, shown at least 400 ms.
- A second click on a running action does nothing.
- The waiting state survives the board's once-a-second repaint.
- Optimistic results for three actions, with undo on failure.

## Not goals

- No change to the backend or to what any action does.
- No change to where errors are shown: toasts, the viewer's status line
  and the rows' error lines stay as they are.
- No optimistic result for an action whose result is not on screen
  (Terminal, Open PR, Compact, model / effort: they act outside Maya).

## The helper: `src/pending.ts`

### Naming a button

A button that waits on the backend carries `data-pending="<name>"`, a
string naming the action and its target:

| Where | Names |
|---|---|
| Card | `card-terminal:<sid>`, `card-pr:<sid>`, `card-compact:<sid>`, `card-close:<sid>`, `card-stop:<sid>`, `card-pick:<sid>:<q>:<i>` |
| Viewer | `viewer-send:<sid>`, `viewer-terminal:<sid>`, `viewer-pr:<sid>`, `viewer-compact:<sid>`, `viewer-option:<sid>:<setting>`, `viewer-mode:<sid>`, `viewer-stop:<sid>`, `viewer-pick:<sid>:<q>:<i>` |
| Pull Requests | `review-open:<url>`, `review-update:<url>`, `review-start:<url>`, `review-terminal:<url>` |
| Deployments | `deploy-approve:<run>`, `deploy-reject:<run>`, `deploy-open:<run>`, `deploy-blocker:<run>` |
| Work items | `item-start:<key>`, `item-open:<key>` |
| My Work | `work-<button>:<row key>` |

`<sid>` is the session id. The exact list is settled in the plan, from
the code; the rule is one name per action and target, so two buttons
for the same action (a card's and the viewer's are different actions)
never share a name by accident.

### API

```ts
/** Runs `work` under `name`. Ignored (resolves undefined) while `name` already runs. Rethrows a failure. */
run<T>(name: string, work: () => Promise<T>): Promise<T | undefined>;
/** True while `name` runs. */
running(name: string): boolean;
/** Marks every `[data-pending]` under `root` busy or not, from the running names. */
apply(root: ParentNode): void;
```

`run` is the only way in. A caller keeps its own `try / catch` and shows
its error as today.

### Timing

- `run` records the name at once, so a second click is ignored at once,
  but the button shows nothing yet.
- After 150 ms (`SHOW_AFTER_MS`) still running, the name becomes shown,
  and `apply(document)` marks its buttons.
- Once shown, it stays shown for at least 400 ms (`MIN_SHOWN_MS`) after
  it started showing; then it is cleared and `apply(document)` unmarks.
- A name that ends before 150 ms is cleared without ever showing.

### Marking

`apply` sets, on a button whose name is shown:

- `aria-busy="true"` and the class `is-pending`;
- `disabled = true`, remembering in `data-pending-was-disabled` whether
  it was disabled before;

and on a button whose name is not shown but still carries those marks,
it takes them off and restores `disabled` from the remembered value.

It only changes attributes and properties of the node on screen; it
never replaces a node (the WKWebView hover pitfall in CLAUDE.md).

### Surviving repaints

`morph` copies the fresh render's attributes over the old node, so it
removes `aria-busy` and `is-pending` on every repaint. So each painter
calls `pending.apply(root)` at its end:

- the board (`paintBoard` in `main.ts`),
- the viewer (`paint` in `modal.ts`),
- My Work, Pull Requests, Deployments and Work items (their paint
  functions),
- and, in the second pass, New session, Resume and Settings.

`apply` runs in the same task as the repaint, so the marks never drop
for a frame.

### The spinner

CSS on `.is-pending`:

- the button's own content (text, icon) is hidden with
  `visibility: hidden` on its children and `color: transparent`, so the
  button keeps its size;
- a ring is drawn by `::after`, centred, sized from the button's font
  size, spinning with the existing `maya-spin` keyframes;
- `cursor: progress`;
- under `prefers-reduced-motion: reduce` the ring does not spin and the
  button is dimmed instead.

## Where it is used

### First pass: the areas the user named

- **Session cards:** Terminal, the PR pill, Compact, Close, Stop, and a
  picked answer option. `answerGuard` still disables the option group
  at once; the picked option also gets the spinner. `stopGuard` keeps
  its "once per turn" rule; the spinner is only while the stop is sent.
- **Session viewer:** Send (and slash commands, which share the Send
  button), Open terminal, Open PR, Compact, model / effort Apply, the
  mode cycle, Stop, and option picks.
- **Pull Requests:** Open PR, Update branch, Review, Terminal.
- **Deployments:** Approve, Reject, Open run, Open blocker.
- **Work items:** Start, Open item.
- **My Work:** every button that calls the backend: Add, Save,
  Approve / Reject, Review, Open link, Start.

Rows with their own busy set (`deployUi.busy`, `reviewUi.busy`, My
Work's `page.ui.busy`) keep it: it greys out the row's other buttons.
The clicked button also gets its spinner from `pending`.

### Second pass: the rest

New session (Start, Send), Resume, the Settings buttons that wait on the
backend (Test, Save, Join relay and the like), and the update bar. The
"Starting…" / "Joining…" labels stay; the spinner is added.

### Left out

Buttons that never wait on the backend: tabs, opening Settings, Show
dismissed, closing a dialog, the viewer's theme toggle (already
optimistic).

## Optimistic results

### Deployments Dismiss / Undismiss

On click, the run moves at once from `deployments.runs` to
`deployments.dismissed` (or back) in the page's copy, and the pane
repaints. The command runs under `pending`. On failure, the run moves
back and the row shows the error line it shows today. A `deployments`
event that lands while the command runs is taken as it comes: the
backend applies the change before it answers, so its next list already
has the row moved.

### My Work complete / reopen / delete

An overlay map, row key → `done` | `open` | `deleted`, sits in My
Work's page state. While a key is in it, the row is painted as the
overlay says, whatever the latest `work` event says; a deleted row is
not painted. The overlay entry is set on click and dropped when the
command answers. On failure the toast shows as today and the row goes
back to what the latest `work` event says.

On an assistant desktop, whose change is queued until the main is back,
the row shows the change until the command answers, then looks as
before until the main applies it, as it does today.

### Viewer Rename

On submit, the title shows the new name at once (`model.card.name` and
a `renamedTo` override in the viewer). The override holds until a
board update gives the card that name, or 10 s pass. On failure, the
title goes back and the status line says why, as today.

## Testing

- `pending.test.ts` with fake timers: nothing marked before 150 ms;
  marked after; held to 400 ms; a quick action never marks; a second
  `run` of a running name does not call its work; a failure rethrows
  and clears; `apply` after a `morph` puts the marks back; a button
  that was disabled before stays disabled after.
- Per area: the button carries its `data-pending` name, and is marked
  while its action runs (the area's existing test files).
- Optimistic: the change shows at once, is undone on failure, and a
  `work` / `deployments` event mid-command does not undo it.
- CSS: the spinner's layout in Playwright WebKit with the real
  `src/styles.css` (the button keeps its size; the ring is centred).
- By hand in the app: cards, viewer and My Work on the Mac, including
  that hover survives the spinner.

## Release

A `feat`: the minor version, 0.71.0, with a `RELEASE_NOTES.md` section.
