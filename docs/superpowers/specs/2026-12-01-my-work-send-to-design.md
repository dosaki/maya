# My Work: send a to-do to a session that is already running

Follows [Working, who rows come from, and Start](2026-11-30-my-work-more-design.md) (0.65.0) and the session tabs (0.65.1).

## What and why

Sessions often pick up their own follow-ups: an agent sees the review on its PR and deals with it. When one does not, the user acts from My Work. Today that always means a new session: ▷ on an action item opens the new-session form, and Review clones the PR and starts a fresh review. Yet a fitting session is often already running: the session that added the item, the one that opened the PR, an idle one in the same project. Starting another one duplicates its context and leaves the first one stale.

My Work should look at the running sessions first and offer the one that fits, and start a new session only when none does. Nothing happens on its own: Maya never sends anything until the user presses Send.

## 1. Which buttons do this

- **▷ on an action item** (`todo-start`): opens the form with "Send to" set to the fitting session; "New session" otherwise, as today.
- **Review on a PR asking for the user's review** (`todo-review`, and the Pull Requests tab's Review is unchanged): when a session fits, or the brain check below must run, the form opens with the configured review prompt, rendered for a session that has not checked the PR out (`reviews::render_prompt(template, pr, false)`). Its list also offers **New review session**, which does what Review does today (a fresh clone and a review session, `review_pr`) and closes the form. When no session fits and no check is needed, Review starts the new review session at once, as today.
- **Your PR with changes requested** gets ▷, **Address the review**, with the prompt `Address the review on <PR url>.`. A Your PR row that was approved gets no button.

## 2. Which session fits

Rules, first match wins. Each rule runs over the running sessions (the board's cards, on every machine), leaving out Maya's brain sessions:

- **An action item:**
  1. the session that added it (`source.session`, on `source.machine` when both are known), if it is still on the board;
  2. a session whose PR is the one the item's link points to (`card.pr.url` equal to the link);
  3. a session in the item's project on the same machine: a folder segment of the card's `cwd` equals the project folder `folderFor`-style (the last segment of `source.dir` that is a segment of the card's `cwd`), idle sessions before working ones.
- **A PR asking for the user's review:** the session `relatedSession` (Pull Requests tab) already links to it (named `review <repo> #<n>`, on that PR, or inside its clone folder); else an idle session in a folder of that repository (a `cwd` segment equal to the repository's name).
- **Your PR with changes requested:** a session whose PR is this one (`card.pr.url`, which Maya looks up from the session folder's branch); else an idle session in a folder of that repository.

Within one rule, the most recently active session (`stateSince`) comes first.

**Ambiguity**, and Maya's brain:

- **A tie:** the winning rule matched more than one session. The brain picks one of them, with a one-line reason.
- **No rule matched, but sessions are running:** the brain is asked once whether any of them fits the task, and may answer none.

The check is a one-shot call to Maya's brain, as the folder pick already makes (`launch::oneshot_text`, run in Maya's data folder with `CLASSIFIER_TIMEOUT`). It gets the task (title, detail, link, or the PR's repository, number and title) and each candidate as data: its id, name, folder, branch, PR, state and the first 200 characters of its last message. The reply must be exactly one candidate id or `NONE`; anything else counts as no answer. With no answer (no brain configured, a timeout, an error), a tie takes the most recently active session and "no match" keeps New session. The phone has no brain: it skips the check, with the same fallbacks.

While the check runs, the form shows **Maya is checking…** beside Send to, and Send waits. Its answer replaces the preselection only if the user has not changed Send to in the meantime; the reason shows as a hint under the field.

## 3. The form

- **Send to** is a new first field. It lists, in order: the fitting session; every other running session, most recently active first, on every machine; then **New session** (or **New review session** for Review). Each session reads `<name> · <state> · <machine when not this one> · PR #<n> when it has one`.
- A session **awaiting a decision** is listed but disabled, with the hint "Answer its question first". A busy Claude Code session can be preselected, with the hint "Gets this when it finishes its current step". A busy session of any other agent is listed but never preselected (Maya has not checked that those queue a message rather than mix it in).
- With a session chosen, the Machine, Directory, Agent (and its options), Name, New worktree and Terminal fields are hidden: the session already has them. Start reads **Send**, and the prompt stays editable.
- **Send** calls `send_reply` with the prompt, which already types into a local session, uses the inbox where it must, and routes a session on another machine through that machine. Success shows "Sent to \<name>" and closes the form. An error keeps the form open with the error as its status (for example "Session is no longer running.", or the awaiting refusal), so the user can choose another session.
- With **New session** chosen, the form is exactly today's, preset and draft rules included. **New review session** starts `review_pr` and closes.
- A form opened from a row never reads or writes the + draft (as now).
- Agent-written text (item titles, session snippets, names) is set as text only, in the form and in the brain prompt's data block.

## 4. Where it runs

- The rules are pure page code (`src/session-fit.ts`), used by the desktop and the phone alike, over the board the page already has.
- The brain check is a new desktop command, `pick_session(task, candidates) -> { session: string | null, why: string }`, in the app; the phone does not call it.
- Sending reuses `send_reply`. Nothing new crosses the network.
- The review prompt for an existing session comes from a new command, `review_prompt(forge, repo, number) -> string`, so the user's own template applies.

## Not included

- Maya never sends on her own when a review arrives; the user clicks.
- No link is stored between an item and the session it was sent to; the session shows under Working.

## Testing

- `session-fit`: each rule for each row kind, with order, ties, the state filter (brain sessions out), machine matching, and no match.
- `sendable`: awaiting disabled; busy Claude Code preselectable; busy other agents listed but not preselected.
- The brain prompt names candidates as data and the reply parser takes only a listed id or `NONE` (Rust unit tests); a timeout or error is no answer.
- The form: Send to lists and labels sessions, hides the new-session fields for a session, sends with `send_reply`, keeps the form on an error, shows Maya is checking and holds Send, keeps the user's choice when the check lands late, and New review session calls `review_pr`.
- Rows: Review opens the form only when a session fits or a check is needed, else starts the review at once; Your PR with changes requested has ▷ Address the review; approved has none.
- Phone: the form works with no brain check.

## Release

A `feat`: 0.66.0, with release notes.
