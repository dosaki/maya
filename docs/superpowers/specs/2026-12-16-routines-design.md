# Routines: Maya runs agents on a schedule

Status: design, agreed with the user on 2026-12-16. Items marked
**(my call)** were decided by Claude while presenting the design and were
accepted without discussion; the user can overturn any of them.

## Intent

The user wants Maya to take initiative: to do things on her own, at set
times or at a cadence, for coding work and personal-assistant work alike
(reminders, chasing people, organising mail, errands in a browser).

Today that work runs as Claude Code skills on `/loop` in open terminal
sessions (`inbox-watch` reads Slack, Outlook and Ears; `pr-review-watch`,
`dependabot-merger`). They stop when the terminal closes, Maya does not
know about them, and they can only run on Claude.

The design gives Maya one general building block instead of special
features: a **routine** is an agent run that Maya starts in the background,
on a machine the user picks, on a schedule, with Maya's own tools. The user
sets up one routine per channel (personal Gmail, Outlook, Slack, Ears
notes, …). Reminders and the brain's own initiative are schedules too.

### How the design got here

Recorded so the plan does not drift back to a rejected shape.

- A separate "personal assistant" brain on a designated Maya was designed
  and dropped: the user wants one Maya, not two personalities, and the
  assistant must handle work matters too.
- A dedicated Gmail organiser, chaser and errand runner were dropped in
  favour of routines, which cover each of them with the right
  instructions and agent.
- Privacy and cost are chosen per routine through its agent: a Gmail
  routine on OpenCode with a local Ollama model keeps personal mail on the
  machine and costs nothing.

## Goals

- The user picks any agent anywhere Maya asks for one, including a shell
  command of their own (`claude-work`), and says what kind of agent it is.
- The user creates routines: instructions (or a skill), an agent and
  model, a machine, a schedule. Maya runs them in the background on that
  machine and keeps a history.
- Runs reach Maya through her own tools, whatever the agent: My Work
  items, banners, notes to the brain, and questions for the user.
- The user sees every routine, its runs and its questions on every Maya
  and the phone, and can run, pause, stop and answer from any of them.
- My Work items can carry a due time and fire as reminders everywhere.
- The brain knows the routines, can start and create them, and can be
  scheduled herself ("every weekday at 08:00, tell me my day").

## Non-goals

- A second brain, a "personal assistant" role or a Personal tab.
- A browser inside Maya. A routine uses whatever browser tool its agent
  already has (Playwright MCP, a Firefox server). Driving the user's real
  Firefox is a separate follow-up.
- Gmail, Outlook or Slack access in Maya's own code. Routines reach them
  through their agent's tools. The spec includes a how-to for giving a
  local agent Gmail, not code.
- Send rules enforced in code. A routine's allowed recipients are in its
  instructions (see §4).
- Resident sessions per routine, or a "keep the last session" option.
  Each run is fresh; anything a routine must remember lives in its folder.
- Creating or editing routines on the phone.

## Anti-goals

- **Every run wakes the brain.** A 15-minute checker must not cost a brain
  turn each time. Only `tell_maya`, `ask_user` and the repeated-failure
  alert reach her.
- **Two Mayas speak the same thing.** Spoken lines (reminders, `notify`)
  come from the main only.
- **A routine silently stops.** Failures show on the row, and three in a
  row raise one banner.
- **Built-in agents launch differently.** Only custom agents go through the
  login shell; built-in agents launch exactly as today.

## Build order

Five pull requests, each bumping the version and adding release notes:

1a. The shared agent picker with Custom, and launching custom agents
    (§1), for new sessions, the brain and one-off runs.
1b. Sessions of custom Claude agents that use their own config folder
    show on the board (§1, "Custom Claude config folders").
2. Reminders: due times, firing, Snooze, and the brain setting them (§6).
3. Routines: definitions, scheduler, runner, Maya's tools, the Routines
   tab, the network (§2–§5, §7, §8). Built as two pull requests:
   3a. Routines on this machine (built in 0.75.0): everything in §2–§4
       and §8 except the network.
   3b. Between machines and the phone (§7): the routines snapshot, the
       `routines` cap, forwarded requests, away machines, the phone tab
       and the form's machine field.
4. The brain and routines: her actions, "Maya (herself)" schedules, and
   `tell_maya` / `ask_user` reaching her (§5, §6).

Each gets its own implementation plan.

## The decisions

### 1. Choosing an agent, everywhere

Agents are picked today in New session, Resume, Settings → brain and first
run (`src/newsession.ts`, `src/resume.ts`, `src/settings.ts`,
`src/firstrun.ts`, with `src/harness.ts`).

- **One shared picker** replaces them. It lists the built-in agents (Claude
  Code, Codex, OpenCode, Grok, Kiro, Antigravity), then the custom agents
  saved on this machine, then **Custom…**.
- **Custom…** asks for:
  - the **shell command**, for example `claude-work`;
  - the **kind**: one of the built-in agents, so Maya knows how to drive it
    and read its output.
  Saved, it is listed as "claude-work · Claude Code" in every picker.
- **Custom agents are per machine**, in that machine's config **(my call)**:
  aliases live in each machine's shell profile. A routine or session sent
  to a machine can only use that machine's agents, and the picker offers
  only those. This means each machine's custom agents travel with its
  routines snapshot (§7) so that other Mayas can show them.
- **How a custom agent runs.** The command goes through the user's
  interactive shell, so aliases and shell functions resolve:
  `$SHELL -ic '<command> "$@"' maya-agent <args>` on Unix, and Git Bash
  `-ic` on Windows, the shell Maya's Windows launches already use. Built-in
  agents keep today's launch, which already uses the login shell's PATH
  (PR #121). The shell's startup files may print text, so the wrapper
  prints a start marker and Maya reads the agent's output only after it.
  An interactive shell takes seconds to start on some machines (2–4 s on
  the user's Mac), so a custom agent starts that much slower.
- **Kinds.** A custom agent can be Claude Code, Codex, Grok, Kiro or
  Antigravity. Not OpenCode: Maya runs OpenCode as a server, which a shell
  alias does not fit. OpenCode with a local model is already reachable
  through the built-in agent and its model setting.
- **Models.** The model list follows the kind: a custom Claude Code agent
  gets Claude's model list.
- **Custom Claude config folders.** The user's aliases are all of the form
  `claude-max='CLAUDE_CONFIG_DIR=$HOME/.claude-max claude'`. Maya finds
  sessions only through `~/.claude` (`core/src/lib.rs:75`): the session
  registry, her hooks, transcripts and Resume all read it. So a session of
  such an agent gets no card at all.
  - **Finding the folder (PR 1a).** When a custom Claude Code agent is
    saved, Maya runs the command in the interactive shell with a stand-in
    `claude` shell function defined first, which prints
    `CLAUDE_CONFIG_DIR` and exits. That works for any alias of the form
    `VAR=… claude`. The folder is saved with the agent. If none is found,
    the agent uses `~/.claude`.
  - **Until PR 1b** (0.72.0), starting a session with a custom Claude agent
    whose folder is not `~/.claude` showed a note: "Sessions started with
    claude-max won't show on the board yet."
  - **PR 1b** (built in 0.73.0) makes Maya watch every Claude config folder
    her custom agents use: she reads each one's session registry and
    transcripts, installs her hooks in each, lists their sessions in Resume
    and resumes them with the custom command, and remembers them across
    restarts.
  - **PR 1b rulings.** Maya's status line stays in `~/.claude`, so cards
    from other folders show no account limits. The `maya` CLI's
    `hooks install` stays `~/.claude` only. The file watcher is not
    extended: hook events land in `~/.claude/maya`, plus the 5 s tick.
  - Routines do not need any of this: Maya reads their output directly.

### 2. What a routine is, and when it runs

A routine has:

- a **name**;
- **instructions**: free text, which may call a skill (`/inbox-watch`) when
  the agent supports skills;
- an **agent** (from the shared picker, plus "Maya (herself)", §6) and a
  **model**;
- a **machine** (any Maya in the group; not a phone);
- a **folder**: `~/.claude/maya/routines/<id>/work/` by default, where the
  run starts and keeps what it needs between runs (its history and logs
  stay in `<id>/`, out of the agent's way); the user can pick another
  folder, for example a repository, typed as a full path (`~` allowed),
  which must be there when a run starts;
- a **schedule**;
- a **time limit**: 30 minutes by default **(my call)**;
- **on or off**.

**Permissions.** Runs are unattended, so they start in each agent's
no-prompt or auto mode, with the same flags the brain drivers already use
per agent. Anything that needs the user goes through `ask_user` (§4).

**Schedules** are chosen in a form, not typed as cron **(my call)**:

- **Every** N minutes or hours, optionally only between two times and on
  chosen days ("every 15 min, weekdays 08:00–19:00").
- **At** set times on chosen days ("weekdays at 09:00").
- **Once** at a date and time.
- **Only when asked**: Run now, or the brain starts it.

Times are the machine's local time.

**Missed runs.** If the machine slept or Maya was closed when a run was
due, the routine runs once when Maya is back, not once per missed slot
**(my call)**. A missed "once" routine runs late and its run says so.

**Overlaps.** A routine never runs twice at once. A slot that comes while
a run is still going is skipped, and the skip is recorded.

**Where routines live.** On the machine that runs them **(my call)**. That
machine knows its own aliases, folders and skills, and is where routines
are created and edited. Every other Maya and the phone see them and can
Run now, Pause, Resume and Stop. The brain can create a routine on any
connected machine by sending it a request.

### 3. How a run runs

- **The scheduler.** One per machine, in the core, checking every 15
  seconds which of its routines are due. It records each routine's last
  run time in the routine's state, which is how missed runs are found.
  Routines run only while Maya runs on that machine.
- **Starting a run.** Built on `launch::oneshot_text`
  (`core/src/launch.rs:656`), extended to:
  - run custom agents through the login shell (§1);
  - stream the agent's output to a log file instead of only returning the
    final text;
  - pass Maya's tool server (§4);
  - set `MAYA_ROUTINE=<id>` and `MAYA_RUN=<id>` in its environment, so
    Maya's tools know which run calls them.
- **Time limit.** A run that reaches it is stopped and marked "timed out".
- **A run's record:** start, end, outcome (`done`, `failed`, `timed out`,
  `stopped`, `skipped`), the agent's final message as its summary, its cost
  when the agent reports one (Claude does), and its log. The last 50 runs
  per routine are kept on the machine **(my call)**. Outcomes and summaries
  travel to every Maya and the phone; a full log stays on its machine and
  is fetched on demand.
- **Stop** ends the run and everything it started, with the process-tree
  stop that the brain and sessions already use.
- **Failures.** A failed run shows as failed. Three failures in a row raise
  one banner ("Gmail check has failed 3 times: \<reason\>") and tell the
  brain; the routine keeps its schedule **(my call)**.

- **PR 3a** (built in 0.75.0) ships routines on this machine, with no
  network code: the tab lists this machine's routines only. Rulings:
  - Unattended agents use their no-prompt modes: Codex `--approve-for-me`
    (codex-cli has no `--full-auto`; the same mode as the Codex brain),
    OpenCode `--auto`.
  - A run ends its whole process group, also after a normal exit, so an
    unattended run leaves nothing behind. On Windows, Stop and the time
    limit end the run's process tree (`taskkill /T`); after a normal exit
    only the agent itself has ended.
  - Built-in agents start with the login shell's `PATH`
    (`user_path::get`), as Native terminals do; custom agents run through
    the login shell already.
  - `tell_maya` is kept on the run's record until PR 4 gives it to the
    brain; with `urgent` it raises a banner. The three-failures banner is
    likewise silent until then.
  - A run raises at most 5 banners (notify, urgent `tell_maya`, `ask_user`);
    the rest stay on its record. Questions past the banner cap are still
    created and wait in Waiting for you, without a banner. A run asks at
    most 5 questions: later ones are kept on its record as "Asked: …". A
    run's record keeps at most 50 notes. Instructions are at most 20000
    characters.
  - A `routines.json` that does not parse is set aside as `.bad`, not
    overwritten; one that cannot be read (or set aside) is left as it is
    and edits are refused until Maya restarts. Routine ids are never
    reused.
  - **The scheduler lock.** One Maya on a machine runs its routines: the
    one holding `~/.claude/maya/routines/scheduler.lock` (an exclusive
    `File::try_lock`, kept for the process's life). Another Maya shows the
    routines with "Another Maya on this machine runs these routines.",
    starts no runs, takes no notes from the inbox and refuses edits; it
    tries for the lock every 15 s and, on taking it, reads the routines
    afresh.
  - **Departures from the §4 table.** Grok and Kiro runs are one-shot CLI
    runs with no per-run server (not ACP `mcpServers`). Only Claude Code
    (`--mcp-config`) and Codex (`-c`) get Maya's tool server passed in, and
    only when `maya-hook` is installed; Antigravity, OpenCode, Grok and
    Kiro reach Maya only through their own config.
  - The "Giving a local agent Gmail" how-to page moves to PR 3b.
  - Known limit: if Maya is force-quit or crashes, a running routine keeps
    going on its own, without its time limit, and its record says it
    stopped (the next Maya marks a run left running as stopped).

### 4. Maya's tools for runs

Maya gives each run her own tool server (`maya-hook mcp`,
`hook/src/mcp.rs`) explicitly, in each kind's own way:

| Kind | How |
|---|---|
| Claude Code | `--mcp-config` added to the user's own servers (not `--strict-mcp-config`), so the claude.ai connectors still load |
| OpenCode | its config |
| Grok, Kiro | the ACP `mcpServers` list (today `[]`, `core/src/brain/acp.rs:69`) |
| Codex | a `-c` override |
| Antigravity | none: the routine form warns that a routine on it cannot reach Maya |

A custom agent gets what its kind gets.

The tools:

- **My Work** (existing: add, list, update, complete, reopen, delete). Add
  and update gain an optional **`due`** (local date and time). An item a
  routine creates records it as the source ("from Gmail check").
- **`tell_maya {text, urgent?}`**: a note to the brain, which decides to
  speak, act, or stay quiet, so the user hears one Maya rather than a
  routine. With `urgent`, it also raises a banner at once, without waiting
  for the brain.
- **`notify {title, body}`**: a banner on every Maya and the phone, spoken
  by the main under the quiet rules (`quiet_rules`, Focus, mute). No
  brain.
- **`ask_user {question, options?}`**: for a step that needs the user, such
  as spending money, an account change, or anything that cannot be undone.
  It adds an entry to **Waiting for you** (§8), raises a banner, and tells
  the brain, so the user can answer by voice too. A run cannot wait for the
  answer: the answer **starts a new run** of the routine, with the question
  and the answer added to its instructions. The run that asked ends
  normally.

The tools write through the existing inbox file mechanism
(`hook/src/mcp.rs:173-190`); new op kinds carry `tell_maya`, `notify` and
`ask_user` with the run's `MAYA_ROUTINE` / `MAYA_RUN`.

**Send rules.** The user chose that chasers may go out on their own to
allowed people and channels, and are drafted for approval otherwise. In
this design a run sends through its own agent's tools (the Slack
connector, a Gmail server), so Maya cannot enforce that. The allowed list
lives in the routine's instructions and relies on the agent. Enforcing it
in code would mean sending only through a Maya tool: a later option.

**Stopping to ask.** The user wants a run to stop and ask before spending
money, changing an account, or doing anything that cannot be undone. That
is guidance in the routine's instructions, carried out with `ask_user`.
Maya cannot see inside a browser click, so it depends on the agent's
judgement, which is weaker on a small local model. The routine form says
so next to the agent choice.

### 5. The brain and routines

- **What she knows.** Each brain turn carries one line per routine: name,
  machine, schedule, last outcome.
- **What she can do**, through new ```maya actions: start a routine now;
  create, pause or resume one; answer a Waiting-for-you entry. Creating
  goes through her 5-second action window, since it starts recurring work.
- **What reaches her:** `tell_maya`, `ask_user`, and the three-failures
  alert. Not every run's summary **(my call)**. She can read a run's
  summary when asked.
- **She speaks for them.** What a routine tells her, she passes on in her
  own voice and words. Routines are not a separate speaker in Chat.

### 6. Schedules for the brain, and reminders

- **"Maya (herself)".** An extra choice in a routine's agent picker. At the
  scheduled time its instructions arrive in the brain as a message from
  the clock. These routines run on the main, where the brain runs. That
  is how she takes initiative.
- **Reminders** are My Work items with a due time.
  - The brain sets one from "remind me Thursday at 3 to call the bank",
    through `todo_add` with a due time. Maya rejects a time in the past and
    repeats the time back in words ("Thursday 18 Dec at 15:00").
  - My Work shows the due time on the item, and the user can set or change
    it there.
  - When it comes due, every Maya shows a banner from its own synced copy,
    and the phone posts its own notification (as it does for new items,
    `alerts::work_post`). Only the main speaks it, once.
  - The item moves to the top of My Work, marked due, with **Done** and
    **Snooze** (15 min, 1 h, tomorrow at 09:00). Snooze moves the due time.
  - No repeat nagging. It stays marked due until done, snoozed or deleted.
  - No model is involved, so reminders fire with every agent down, and on
    the phone while away from the main.
  - **PR 2** (built in 0.74.0) ships all of the above, with these rulings.
    Reminders fire whatever `notify_on_awaiting` says, since the user asked
    for them by name; mute and Focus still apply. Due times are set in the
    item's edit form or by voice, not in the Add form. The brain can add a
    due time but not change one. The phone keeps what it already fired in
    memory, so after the app restarts it may post an overdue reminder once
    more. Maya's brain is told the current local time on each turn.

**PR 4 (built in 0.77.0).** The brain knows every machine's routines. She
can run, pause, resume, create and read routines and answer their
questions, and a routine's notes reach her. A routine whose agent is
"Maya (herself)" sends her its instructions at its time. Rulings:

- Everything that changes a routine waits in her 5-second window: run,
  pause, resume, answer and create. Reading runs happens at once. §5 names
  only Create, but `start` and `todo_add` already wait, and Run now starts
  paid agent work.
- Routine notes restrict her turn. `tell_maya` text, `ask_user` questions,
  the failure reason and run summaries are an agent's words, and an email
  can put words there. She can speak about them, but that reply runs no
  action until the user speaks. Each note is one line, cut to 1000
  characters.
- A "Maya (herself)" request does not lift that restriction. It goes in as
  Maya's own request (`Via::Maya`), not the user's. While a routine note is
  unread, or once one has been taken, a scheduled request can speak but not
  act until the user next speaks.
- Questions reach her by note, not in every turn. Each `ask_user` note
  carries the question id, and each routine line shows only "N questions
  waiting". `routine_answer` takes `question` when given, else the
  routine's only waiting question.
- "Maya (herself)" is `herself: true` with `agent: other`. Saving with
  `herself: true` forces `agent: other` and clears `custom`, `model` and
  `folder`, so an older Maya refuses it with "Pick an agent." and never
  launches an agent for it. The run is recorded at once: `done` with "Sent
  to Maya."; `skipped` on a Maya that doesn't run her brain ("Maya
  (herself) runs where Maya's brain runs, and it doesn't run here."), with
  no failure counted; `failed` when her brain isn't ready ("Maya's brain
  isn't running right now.").
- Create comes from the main only. `RoutineOp::Create` saves on the owning
  machine, and the main's server refuses it from any member ("New routines
  are made on their own machine, or by Maya on {main}."). The page's own
  `routine_on` may still send one: the main owns it. An older Maya is never
  sent Create: Maya refuses first, with "\<machine\>'s Maya is too old to
  take a new routine.".
- She has no forwarded Edit or Delete: only start, create, pause, resume,
  answer and reading runs.
- The agent is named in words: `"maya"` (herself), a built-in agent's name,
  or a custom agent's command on that machine, matched ignoring case.

Decisions made during the build:

- The main refuses a raw routine command (`CommandKind::Routine`) sent up
  by any member ("That cannot be requested."). Members use
  `Request::Routine`, whose gate refuses Create.
- The main names each machine's routines copy after the paired board, and
  flattens machine names and schedule text in her turn, so a copy can't add
  lines or pose as another machine.
- A question's options reach her cut to 1000 characters in all.
- Answering a leftover question on a "Maya (herself)" routine is refused
  ("Maya (herself) routines don't take answers.").
- A confirmed action (from the phone) is checked again against the routine
  it named. If the name now resolves to another routine, she says "The
  routine has changed; ask me again."

Known limits: a routine's runs read by her come back on her next turn (as
`todo_list` does). Routine notes from the last 2 minutes may be heard again
after a restart or Make main (as banners are).

### 7. Between machines

- **Routines snapshot.** Each machine sends its routines, their recent
  runs, its Waiting-for-you entries and its custom agents to the main as
  one snapshot. The main merges them and sends them to every Maya and
  phone with a new `routines` capability, the way My Work's snapshot
  travels (`Down::Work`, `core/src/net/server.rs:846`).
- **Requests** (Run now, Pause, Resume, Stop, Answer, Create, Edit, fetch
  a log) go to the main, which forwards them to the owning machine.
- **Away machines.** A machine that is not connected shows its routines
  greyed out with "\<machine\> is away"; their buttons are disabled.
- **Due times** are a new optional field on `ActionItem`
  (`core/src/work/action.rs:64`), carried in the existing add and edit
  ops. An older Maya ignores it.

**PR 3b (built in 0.76.0).** Routines travel between machines and to the
phone. Rulings made while planning:

- **Requests skip the mirror gate.** `Request::Routine` is answered before
  the mirror gate, as `Request::Action` is: a desktop assistant does not
  mirror, yet every Maya can Run now, Pause, Stop and answer (narrowed below). Group
  membership is the trust line. To undo, move the match arm below the gate.
- **No forwarded Create or Edit.** Creating and editing stay on the owning
  machine; the brain's forwarded Create is PR 4's. The form's machine field
  is a read-only line, "Runs on \<machine\>".
- **History stays at home.** A machine's copy carries each routine's last
  run and its live run, not its history. History and logs are fetched on
  demand (`RoutineOp::History`, `RoutineOp::Log`).
- **Losing the main clears other machines.** An assistant that loses its
  main shows only its own routines.
- **Alerts on first sight.** On first sight of a machine, its alerts older
  than 2 minutes are marked seen without a banner, so a restart does not
  replay old banners.

Rulings made while building:

- **Who may answer and read logs.** Run now, Pause, Resume, Stop, Dismiss
  and History of another machine's routine work from any member. Answer and
  reading a run's log need the main's per-device control switch (the one
  that lets a device control sessions), which only devices that ask to
  mirror (the phone) can have. A desktop assistant therefore cannot answer
  or read the logs of another machine's routines; the main, the owning
  machine and the phone can.
- **Leaving the network.** A Maya that leaves the network, or changes role,
  drops the other machines' routines from its tab.

### 8. The Routines tab

A new tab next to My Work, on every Maya and the phone, with a count while
something waits for the user.

```
Routines                                              [+ New routine]

Waiting for you (1)
  Errands · "Parking permit renewal costs £45. Pay with saved card?"
     [Pay] [Don't pay]  or reply…

Mac
  ● Gmail check     OpenCode · qwen3.8    every 15 min, 08–19 wkdays
    ✓ 10:00  Archived 12, labelled 4, 2 to My Work      next 10:15
    [Run now] [Pause] [History] [Edit]
  ◌ Slack + Outlook claude-work · Sonnet  every 30 min
    ⟳ running 1m 12s                                     [Stop]

laptop
  ● Ears notes      Claude Code · Haiku   weekdays 18:00
    ✗ yesterday  failed: not signed in to Ears           [Run now] …
```

- **Waiting for you** first: each `ask_user` with its option buttons or a
  free-text reply.
- **Routines grouped by machine.** Each row: name, agent and model, the
  schedule in words, the last outcome and summary, the next run, and while
  running, a timer and Stop.
- **History**: that routine's runs (outcome, time, cost, summary); opening
  a run fetches its log from its machine.
- **New routine and Edit** open the form (§2) only for routines on the
  machine in use. Other machines' routines offer Run now, Pause, Resume,
  Stop and History.
- **Phone**: the list, Waiting for you, Run now, Pause, Stop and answering.
  No create or edit.
- Repaints use `morph` (`src/morph.ts`), not `replaceChildren`. Buttons use
  the pending spinners with per-row names (`routine-run:<id>`).

## Giving a local agent Gmail (how-to, not code)

The claude.ai Gmail connector only works for Claude. A Gmail routine on
OpenCode with an Ollama model needs its own Gmail tool server, set up in
OpenCode's config on that machine: a Gmail MCP server with the user's own
Google OAuth client, or an IMAP server with an app password. PR 3b adds a
short page to `docs/` on doing this; Maya ships no Gmail code.

## Checks before or during building

Claude cannot start agent sessions on this machine, so these need the
user:

1. A custom agent's alias resolves through the login shell (zsh, bash,
   PowerShell).
2. Finding a custom Claude agent's config folder from its command (§1).
3. A run under `claude-work` sees Maya's tool server alongside its own.
4. The claude.ai connectors (Gmail, Slack, Calendar) load in a
   non-interactive `claude -p` run.
5. OpenCode with an Ollama model calls Maya's tools reliably.
6. Each driver's no-prompt flags work in a one-off run (§2).
7. The Routines tab, Waiting for you, and reminders on the phone.

## Testing

- Rust: schedule maths (next due, active hours, chosen days, missed runs
  after sleep, clock changes, "once" in the past); the runner against a
  fake agent script (output to log, summary, timeout, Stop, overlap skip);
  the tool server's new tools and `due`; the snapshot merge and request
  forwarding; due-time firing and snooze.
- Web: the shared picker and Custom form; the Routines tab painting and
  buttons; the routine form; reminders in My Work.
- Windows: the PowerShell launch path, with tests gated by `cfg` where
  they are Unix-only.
