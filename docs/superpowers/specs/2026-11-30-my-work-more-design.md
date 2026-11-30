# My Work: Working sessions, who rows come from, and starting a session from an item

Follows [the My Work design](2026-11-30-my-work-design.md), shipped in 0.64.0.

## What and why

My Work shows what waits on the user, but three things are missing:

1. Sessions that are working are on the Sessions board only, so My Work does not show everything that is going on.
2. A review row shows the PR's author after a dot with no word to say who that is, a Your PR row shows its reviewers the same way, and a deployment row does not say who started the run at all.
3. An action item says what to do, but starting a session to do it means opening the + form and typing the item again.

## 1. A Working column

- My Work has four columns, in this order: **To do**, **Working**, **Awaiting decision**, **Completed**.
- Working shows the board's cards whose state is `working`, newest state change first, with the board's own card and handlers, exactly as Awaiting decision and Completed do (`cardColumn(page, "working", "Working")`). A session running a background command after its turn is `working` on the board, so it shows here too.
- On the phone, the My Work strip gets a **Working** chip with its count, between To do and Awaiting (`WORK_COLUMNS`). The phone shows one column at a time, as now.
- The desktop layout gives the four columns equal widths, as the Sessions board does.

## 2. Who each row comes from

The grey line under a row names the person with "from":

| Row | Before | After |
|---|---|---|
| Review | `acme/web #12 · alice` | `acme/web #12 · from alice` (the PR's author) |
| Your PR, reviewed | `acme/web #3 · bob, carol` | `acme/web #3 · from bob, carol` (who reviewed it) |
| Your PR, no reviewer names | `acme/web #3` | unchanged |
| Deployment | `acme/web · main` | `acme/web · main · from dave` (the run's `actor`) |

- The page builds the open rows' lines (`prRow`, `runRow` in `src/mywork-model.ts`).
- The main builds the done rows' lines (`pr_done`, `run_done` in `src-tauri/src/work_app.rs`), and writes the same text. A done row already kept before the update keeps its old text until it leaves, within a day.
- A deployment whose `actor` is empty shows no "from" part.
- Names are shown as the forge gives them, bots included (`dependabot[bot]`).
- The phone uses the same model, so it shows the same lines.

## 3. Start a session from an action item

### The button

- Every open (not done) action item gets a symbol button, **Start a session for this** (title and `aria-label`), with a play-triangle icon, placed before Open session and the item's other buttons. Review, Your PR and deployment rows do not get it.
- It opens the usual new-session form (`openNewSession`), filled in from the item. Nothing starts until the user presses Start. An agent may have written the item, so the user reads its text in the form before another agent acts on it.

### What the form is filled with

- **Prompt:** the item's title; then a blank line and its detail, when it has one; then a blank line and its link, when it has one. Each part trimmed.
- **Machine:** the item's `source.machine` when the form offers a machine of that name (a connected assistant). Otherwise the form's usual first machine: this computer on a desktop, the first connected assistant on the phone.
- **Folder:** looked for when the item has a `source.dir`, among the folders the machine above offers. (When that machine is not the item's own, a folder of the same name is most likely a clone of the same repository.) Walking the path's segments from the end, the first one that is a folder the machine offers is chosen: `/Users/me/dev/maya/.worktrees/fix` chooses `maya`. With none, the folder stays empty, which on this computer means Maya chooses from the prompt, and falls back to the projects directory itself when nothing fits (today's behaviour of `start_session` with no folder). On an assistant the form keeps its rule of preselecting the first folder.
- The agent, name, worktree and terminal fields start as they do for +.
- The user can change any field before Start.

### The draft

The + form keeps an unsent prompt and name as a draft. A form opened from an item neither reads nor changes that draft: closing it, or starting from it, leaves the + draft as it was.

### Not included

The started session is not linked back to the item. It appears under Working, and the user ticks the item when it is done. A link would add a field shared by the main, the assistants and the phone, and nothing yet shows it is needed.

## Testing

- `buildTodo`: the "from" lines for review, Your PR (with and without reviewers) and deployment rows, including an empty actor.
- `pr_done` and `run_done`: the same lines.
- Rendering: the start button on open action items only, not on done items or other kinds; its click calls the handler with the item.
- The prefill: the prompt with and without detail and link; the machine when the item's machine is connected, not connected, or this computer; the folder from a project folder, a worktree inside it, and a path with no offered folder.
- The draft is unchanged after a form opened from an item closes or starts.
- My Work shows four columns on the desktop, and the phone strip lists To do, Working, Awaiting, Completed.

## Release

A `feat`, so 0.65.0 with release notes: My Work shows working sessions, says who each PR and deployment comes from, and starts a session from an action item.
