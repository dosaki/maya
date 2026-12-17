# Routines on This Machine (PR 3a) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The user creates routines on this machine (instructions, an agent and model, a folder, a schedule, a time limit); Maya runs them unattended on schedule, keeps their history and logs, gives each run her tools (My Work, `notify`, `tell_maya`, `ask_user`), and shows them in a new Routines tab with Waiting for you.

**Architecture:** Routines, their state, runs and questions live under `~/.claude/maya/routines/` on the machine that runs them (`core/src/routine/`). A scheduler loop in the app (`src-tauri/src/routines_app.rs`) checks every 15 s which are due (`routine::schedule`), and starts each run on its own thread through `routine::run`, a one-shot unattended launch per agent kind built beside `launch::oneshot_text`: output goes to a log file, Maya's tool server is passed in (Claude `--mcp-config`, Codex `-c`; other kinds use the server the user added to their own config), and `MAYA_ROUTINE` / `MAYA_RUN` reach the tools. Run tools write notes to a routines inbox that the app claims.

**Tech Stack:** Rust (`core/`, `src-tauri/`, `hook/`), `chrono` (already in core); TypeScript with vitest/jsdom (`src/`).

**Spec:** `docs/superpowers/specs/2026-12-16-routines-design.md` §2, §3, §4, §8. PRs 1a, 1b, 2 shipped (0.72.0–0.74.0).

## Global Constraints

- **Split (ruling):** the spec's PR 3 is built as **3a (this plan): routines on this machine** and **3b: between machines and the phone** (§7: routines snapshot, the `routines` cap, forwarded requests, away machines, the phone tab, the form's machine field). 3a has no network code: the tab lists this machine's routines only.
- **Out of scope here:** "Maya (herself)" as an agent and anything reaching the brain (`tell_maya`, `ask_user`, the three-failures alert reach her in PR 4). In 3a, `tell_maya` is kept on the run's record and, with `urgent`, raises a banner.
- Storage: `~/.claude/maya/routines/routines.json` (definitions + per-routine state), `~/.claude/maya/routines/waiting.json` (questions), `~/.claude/maya/routines/<id>/runs.json` (last **50** runs) and `~/.claude/maya/routines/<id>/logs/<run>.log`. Written with `config::write_private_atomic`. The default work folder is `~/.claude/maya/routines/<id>/`.
- Defaults: time limit **30 minutes**; scheduler check every **15 s**; routines inbox claimed every **1 s**.
- Times are this machine's local time. Missed runs: **one** run when Maya is back, marked `late` when it starts more than 2 min after its slot. Overlap: a slot during a run records a **`skipped`** run.
- Outcomes: `done`, `failed`, `timed out`, `stopped`, `skipped` (serde `done|failed|timedOut|stopped|skipped`, plus `running` while live).
- Three `failed`/`timedOut` runs in a row raise **one** banner: `"<name> has failed 3 times: <reason>"`. `done` resets the count; `stopped`/`skipped` don't count.
- Built-in agents launch with their binary; custom agents through `Program` (the login shell), as everywhere else.
- Wording: "this machine", never "this Mac". UI repaints use `morph`; buttons use pending spinners with per-row names (`routine-run:<id>`, `routine-stop:<id>`, `routine-pause:<id>`, `routine-answer:<question id>`).
- Never hold the store, work or routines lock across slow work (spawning, waiting, banners, speech); never two locks at once.
- Unix-only tests `#[cfg(unix)]`. The repo doesn't use `cargo fmt`.
- Version: `feat` → 0.74.0 → **0.75.0** via `sh scripts/set-version.sh 0.75.0` (check `Cargo.lock`), with a `# 0.75.0` section in `RELEASE_NOTES.md`, committed as `chore(release): 0.75.0`.

## Review Focus

1. **The machine slept through many slots.** On waking, the routine runs once, marked late — not once per slot (Task 1 `a_missed_run_runs_once_and_late`).
2. **A run hangs.** At its time limit it is stopped as `timedOut` and everything it started is gone (Task 2 `a_run_past_its_limit_is_timed_out_and_killed`).
3. **A routine is deleted while running or while it has a question waiting.** The run is stopped and its questions are dropped; nothing is written for it afterwards (Task 4 `deleting_a_routine_stops_its_run_and_drops_its_questions`).
4. **The agent can't start** (a custom agent was removed, a binary is missing). The run fails at once with the reason and counts towards the three-failures banner (Task 4 `a_run_whose_agent_is_gone_fails_with_the_reason`).
5. **A clock change.** "Every 15 min" across a skipped hour gives no slot in the gap and no duplicate in a repeated hour (Task 1 `slots_skip_a_missing_hour_and_dont_repeat`).

---

### Task 1: Routines, schedules and their files

**Files:**
- Create: `core/src/routine/mod.rs` (types, store), `core/src/routine/schedule.rs` (maths, words); `pub mod routine;` in `core/src/lib.rs`
- Test: both files' `mod tests`

**Interfaces:**
- Produces:
  - `Routine { id: String, name: String, instructions: String, agent: Harness, custom: Option<String> /* custom agent id */, model: Option<String>, folder: Option<String> /* None = default */, schedule: Schedule, limit_min: u32 /* default 30 */, enabled: bool, created_at: u64 }` (serde camelCase).
  - `Schedule` (serde tag `kind`, camelCase): `Every { minutes: u32, window: Option<Window>, days: Days }`, `At { times: Vec<u16> /* minutes after midnight */, days: Days }`, `Once { at: u64 }`, `Manual`. `Window { from: u16, to: u16 }` (minutes after midnight, slots inclusive of `to`). `Days(u8)`: bit 0 Monday … bit 6 Sunday; `0` = every day.
  - `Outcome` (serde camelCase): `Running`, `Done`, `Failed`, `TimedOut`, `Stopped`, `Skipped`. `Trigger` (serde camelCase): `Schedule`, `RunNow`, `Answer`.
  - `State { since: u64 /* slots up to here are consumed */, failures: u32 }`; `RunRecord { id, routine, started: u64, ended: Option<u64>, outcome: Outcome, summary: Option<String>, cost_usd: Option<f64>, error: Option<String>, late: bool, trigger: Trigger /* schedule|runNow|answer */, notes: Vec<String> }`; `Question { id, routine, run, question, options: Vec<String>, at: u64 }`.
  - Store: `routine::dir(claude_dir) -> PathBuf` (`<claude>/maya/routines`), `RoutinesFile { routines: Vec<Routine>, state: BTreeMap<String, State> }` with `load(dir) -> RoutinesFile` / `save(dir, &RoutinesFile) -> Result<(), String>`; `load_runs(dir, id) -> Vec<RunRecord>` / `save_runs(dir, id, &[RunRecord])` keeping the newest 50 and deleting the logs of dropped runs; `load_waiting(dir) -> Vec<Question>` / `save_waiting`; `work_folder(dir, &Routine) -> PathBuf`; `log_path(dir, id, run) -> PathBuf`. Missing or unreadable files read as empty.
  - `schedule::last_slot_in<Tz: TimeZone>(s: &Schedule, after: u64, until: u64, tz: &Tz) -> Option<u64>` (the latest slot in `(after, until]`; for `Every`/`At` it looks back at most 8 days).
  - `schedule::next_slot<Tz>(s, after: u64, tz) -> Option<u64>` (first slot `> after`, looking ahead 8 days; `Manual` → None; `Once` in the past → None).
  - `schedule::due<Tz>(s, state: &State, now: u64, tz) -> Option<(u64 /*slot*/, bool /*late*/)>`; late = `now - slot > 120_000`.
  - `schedule::words(s: &Schedule) -> String` with `Local` for `Once`: `"every 15 min, weekdays 08:00–19:00"`, `"every 2 h"`, `"weekdays at 09:00"`, `"Mon, Wed at 09:00 and 17:30"`, `"once, Friday 18 Dec at 15:00"`, `"only when asked"`. Days: all → nothing, Mon–Fri → `weekdays`, Sat+Sun → `weekends`, else short names joined by `", "`. Minutes divisible by 60 are written in hours.
  - `routine::validate(&Routine) -> Result<(), String>`: name 1–80 chars, instructions non-empty, `Every.minutes` 1..=1440, window `from < to`, `At.times` non-empty and each `< 1440`, `limit_min` 1..=720.
  - Local times that don't exist are skipped; ambiguous ones take the earlier (as `work::due` does).

- [ ] **Step 1: Write the failing tests** (use `chrono::Utc` and `FixedOffset`; for the clock-change test, a hand-made `TimeZone` with a gap and a repeat, like `work/due.rs`'s tests)

```rust
#[test] fn every_15_min_in_a_window_on_weekdays() { /* next_slot from Fri 18:50 → Fri 19:00; from Fri 19:01 → Mon 08:00 */ }
#[test] fn at_times_on_chosen_days() { /* At [540, 1050] Mon+Wed: from Mon 10:00 → Mon 17:30; from Mon 18:00 → Wed 09:00 */ }
#[test] fn once_in_the_past_is_due_once_and_late() { /* due(Once{at}, since < at, now = at + 1h) == Some((at, true)); with since >= at → None */ }
#[test] fn a_missed_run_runs_once_and_late() { /* Every 15, since = 09:00, now = 13:07 → Some((13:00 slot, true)) — one slot, the latest */ }
#[test] fn manual_is_never_due() { }
#[test] fn slots_skip_a_missing_hour_and_dont_repeat() { }
#[test] fn schedule_words() { /* each example string above */ }
#[test] fn validate_refuses_bad_routines() { }
#[test] fn runs_keep_the_newest_50_and_drop_old_logs() { }
#[test] fn missing_files_read_as_empty() { }
```

- [ ] **Step 2: Run** `cargo test -p maya-core routine` → FAIL.
- [ ] **Step 3: Implement** (walk local days with `chrono`; keep the maths in `schedule.rs`, files in `mod.rs`).
- [ ] **Step 4: Run** `cargo test -p maya-core` → PASS.
- [ ] **Step 5: Commit** `feat: routines and their schedules`.

### Task 2: The runner

**Files:**
- Create: `core/src/routine/run.rs`
- Modify: `core/src/launch.rs` only if a shared helper (`clean_env`, `final_text`) needs `pub(crate)`
- Test: `run.rs` `mod tests` (a fake agent script, `#[cfg(unix)]`)

**Interfaces:**
- Consumes: `Routine`, `Outcome`, `launch::{clean_env, final_text}`, `program::{Program, own_session, kill_tree}`.
- Produces:
  - `run::prompt(r: &Routine, answered: Option<(&str, &str)>) -> String`: a preamble, then the instructions, then (for an answer) `"Earlier you asked the user: <q>\nTheir answer: <a>"`. Preamble (exact): `You are running the routine "<name>" for the user, unattended, with nobody watching. Put anything the user must do on their list with add_action_item. Use notify for something they should see now, and tell_maya to pass something to Maya. Before spending money, changing an account, or doing anything that cannot be undone, ask with ask_user and stop. End with a one-line summary of what you did.`
  - `RunArgs { args: Vec<String>, stdin: Option<String> }` and `run::args(agent: Harness, model: Option<&str>, name: &str, prompt: &str, mcp: Option<&McpServer>) -> Result<RunArgs, String>` (`Err` for `Harness::Other`). `McpServer { command: PathBuf, env: Vec<(String, String)> }`. Per kind (check each flag against `<binary> --help` where the binary is installed — a read-only call — and report any that don't exist):
    - Claude: `-p --output-format stream-json --verbose --permission-mode auto [--model M] [--mcp-config <json>]`, prompt on **stdin**. `<json>` = `{"mcpServers":{"maya":{"type":"stdio","command":"<command>","args":["mcp"],"env":{…}}}}`.
    - Codex: `exec --json --skip-git-repo-check --full-auto --color never [-m M] [-c mcp_servers.maya.command="<command>" -c mcp_servers.maya.args=["mcp"] -c mcp_servers.maya.env={K="V",…}] -- <prompt>` (TOML-quoted values).
    - Grok: `-p <prompt> --output-format json --permission-mode auto [-m M]`.
    - Kiro: `chat --no-interactive --trust-all-tools --output-format stream-json [--model M] -- <prompt>`.
    - Antigravity: `--output-format json --mode auto [--model M] -p=<prompt>`.
    - OpenCode: `run --format json --title <name> [-m M] <prompt>` (plus its no-prompt flag if `opencode run --help` shows one).
    - Grok, Kiro, Antigravity and OpenCode get no per-run server: they reach Maya only through their own config (`mcp_install` snippets).
  - `run::reaches_maya_by_itself(agent) -> bool`: true for Claude and Codex (the form warns for the others).
  - `run::outcome_of(agent, output: &str) -> (Option<String> /*summary*/, Option<f64> /*cost*/, Result<(), String>)`: Claude reads the last `{"type":"result"}` line (`result`, `total_cost_usd`, `is_error`); the others use `launch::final_text`. A custom agent's output is cut with `Program::after_start` first.
  - `RunSpec { agent, program: Program, model, name, prompt, cwd: PathBuf, env: Vec<(String,String)>, mcp: Option<McpServer>, log: PathBuf, limit: Duration }` and `run::run(spec: &RunSpec, stop: &AtomicBool) -> Finished`, `Finished { outcome: Outcome, summary, cost_usd, error }`. It creates `cwd` and the log's folder, spawns `program.command()` with `own_session` (Unix, also for binaries), `env_clear()` + `clean_env` + `spec.env`, stdout and stderr to the log file, writes `stdin` then closes it, polls every 100 ms; at `limit` → `kill_tree`, `TimedOut`; when `stop` is set → `kill_tree`, `Stopped`; on exit → `outcome_of` over the log: non-zero exit or an error → `Failed` with the reason (the agent's error, else the last non-empty log line, cut to 200 chars). A spawn failure → `Failed` with its message.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn claude_args_carry_the_tool_server_and_the_prompt_on_stdin() { }
#[test] fn codex_args_carry_the_tool_server_as_overrides() { }
#[test] fn other_kinds_get_no_server() { }
#[cfg(unix)] #[test] fn a_run_logs_its_output_and_reads_the_summary_and_cost() { /* script prints Claude stream-json incl. a result line with total_cost_usd and the env var MAYA_RUN → Done, summary, cost, log has the env */ }
#[cfg(unix)] #[test] fn a_failing_run_says_why() { /* exit 3 after printing "not signed in" → Failed, error "not signed in" */ }
#[cfg(unix)] #[test] fn a_run_past_its_limit_is_timed_out_and_killed() { /* script starts `sleep 60 &` then sleeps; limit 300 ms → TimedOut; the background sleep's pid is gone */ }
#[cfg(unix)] #[test] fn stop_ends_the_run() { }
#[test] fn the_prompt_carries_the_answer() { }
```

- [ ] **Step 2: Run** `cargo test -p maya-core routine::run` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p maya-core` → PASS.
- [ ] **Step 5: Commit** `feat: Maya runs a routine unattended and keeps its log`.

### Task 3: Maya's tools for runs

**Files:**
- Create: `core/src/routine/inbox.rs`
- Modify: `hook/src/mcp.rs` (tools, gating, the routine label on items), `hook/src/main.rs` (env into `McpEnv`)
- Test: `inbox.rs`, `hook/src/mcp.rs` `mod tests`

**Interfaces:**
- Produces:
  - `Note { id: String, at: u64, routine: String, run: String, kind: NoteKind }`, `NoteKind` (serde tag `kind`): `Notify { title: String, body: String }`, `TellMaya { text: String, urgent: bool }`, `AskUser { question: String, options: Vec<String> }`.
  - `inbox::dir(claude_dir) -> PathBuf` = `<claude>/maya/routines/inbox`; `inbox::write(dir, &Note) -> Result<(), String>` (atomic, id-safe file name); `inbox::claim(dir) -> Vec<Note>` (reads and removes; an unreadable file is moved to `rejected/`).
  - `McpEnv` gains `routine: Option<RoutineEnv { id, run, name, agent: Harness }>` from `MAYA_ROUTINE`, `MAYA_RUN`, `MAYA_ROUTINE_NAME`, `MAYA_AGENT` (all four set → Some).
  - Tools `notify {title, body}`, `tell_maya {text, urgent?}`, `ask_user {question, options?}` are listed and callable **only** when `routine` is Some (otherwise not in `tools/list`, and a call returns the error `"Only a routine run can use this tool."`). Limits: title 100 chars, body/text/question 2000 chars, at most 6 options of 60 chars. Each writes a `Note` and returns `"Sent."` (`ask_user`: `"Asked. The user's answer starts a new run of this routine; end this run now."`).
  - Under a routine, `add_action_item` builds the op with `by: CreatedBy::Agent { harness: <agent>, label: Some(<name>) }` so My Work shows the routine as the source.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn run_tools_are_listed_only_for_a_routine_run() { }
#[test] fn notify_writes_a_note_for_the_run() { }
#[test] fn ask_user_keeps_its_options() { }
#[test] fn a_run_tool_outside_a_run_is_refused() { }
#[test] fn an_item_a_routine_adds_names_the_routine() { }
#[test] fn claim_takes_each_note_once_and_sets_bad_files_aside() { }
```

- [ ] **Step 2: Run** `cargo test -p maya-core routine::inbox` and `cargo test -p maya-hook` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p maya-core && cargo test -p maya-hook` → PASS.
- [ ] **Step 5: Commit** `feat: routine runs reach Maya with notify, tell_maya and ask_user`.

### Task 4: The scheduler and the app side

**Files:**
- Create: `src-tauri/src/routines_app.rs`
- Modify: `src-tauri/src/lib.rs` (`AppState.routines`, spawn the loop in setup, stop runs on `RunEvent::Exit`, register commands), `core/src/notify.rs` (`BannerClick::Routines` → `open-tab` `"routines"` in `banner_clicked`)
- Test: `routines_app.rs` `mod tests` (pure parts on a `RoutineService` without Tauri)

**Interfaces:**
- Consumes: Tasks 1–3; `program::program_for(agent, custom)`; `crate::mcp_command(claude_dir)` for the tool server (only when that file exists); `reminder_rules(app)` for every banner here (banner on this Maya; spoken only where reminders are).
- Produces:
  - `RoutineService { dir, file: RoutinesFile, waiting: Vec<Question>, running: HashMap<String /*routine*/, Live { run: String, started: u64, stop: Arc<AtomicBool> }> }` with pure methods the tests drive: `save_routine(r, now) -> Result<Routine, String>` (new id `routine-<n>` when empty; `state.since = now` on create, on enable and on a schedule change), `delete(id)` (sets the live run's stop, drops its questions and state, removes its folder only if it is the default one), `set_enabled(id, on, now)`, `due_now(now, tz) -> Vec<(String, bool /*late*/, bool /*skip*/)>` (consumes slots: `since = now`), `note(n: Note, now) -> Effect` (`Banner{title, body, speak: Option<String>}` / `Nothing`; unknown routine → `Nothing`), `answer(question_id, answer) -> Option<(Routine, String /*q*/, String /*a*/)>`, `dismiss(question_id)`, `finished(routine, record) -> Option<String /*three-failures banner body*/>`, `view(now) -> RoutinesView`.
  - `RoutinesView { routines: Vec<RoutineRow>, waiting: Vec<Question> }`, `RoutineRow { routine, schedule_text, next: Option<u64>, last: Option<RunRecord>, running: Option<{ run, started }>, failures: u32, reaches_maya: bool }` (serde camelCase; `reaches_maya` = `run::reaches_maya_by_itself`).
  - The loop `routines_app::poll(app)`: every 1 s claim the inbox and apply notes; every 15 s `due_now` and start runs (a due slot while running records a `skipped` run). A run starts on its own thread: resolve the program (custom agent gone or binary missing → a `failed` record with the reason, no thread), env `MAYA_ROUTINE`, `MAYA_RUN`, `MAYA_ROUTINE_NAME`, `MAYA_AGENT` (`Harness` serde name), the tool server when present, `run::run`, then `finished` (save runs, failures, three-failures banner) and emit.
  - Notes: `Notify` → banner `title`/`body`, spoken `"<name>: <title>."` where reminders speak; `TellMaya` → appended to the live run's `notes` (or the last run's) and, when `urgent`, a banner `"<name>"`/`text`, not spoken; `AskUser` → a `Question` (waiting.json) and a banner `"<name> asks"`/`question`.
  - Event `"routines"` with `RoutinesView` after every change. Tauri commands: `routines_view() -> RoutinesView`, `routine_save(routine) -> Routine`, `routine_delete(id)`, `routine_run_now(id)`, `routine_set_enabled(id, enabled)`, `routine_stop(id)`, `routine_history(id) -> Vec<RunRecord>`, `routine_log(id, run) -> String` (the last 256 KB), `routine_answer(id /*question*/, answer)`, `routine_dismiss(id /*question*/)`. Run now on a running routine → `Err("<name> is already running.")`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_new_routine_does_not_run_for_slots_before_it_existed() { }
#[test] fn a_due_slot_while_running_is_skipped() { }
#[test] fn deleting_a_routine_stops_its_run_and_drops_its_questions() { }
#[test] fn a_run_whose_agent_is_gone_fails_with_the_reason() { }
#[test] fn three_failures_in_a_row_raise_one_banner() { /* 3rd → Some("Gmail check has failed 3 times: <reason>"); 4th → None; done resets */ }
#[test] fn an_answer_starts_a_new_run_with_the_question_and_answer() { }
#[test] fn notes_for_an_unknown_routine_are_dropped() { }
#[test] fn the_view_says_the_schedule_next_run_and_last_outcome() { }
```

- [ ] **Step 2: Run** `cargo test -p maya routines_app` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p maya-core && cargo test -p maya` → PASS.
- [ ] **Step 5: Commit** `feat: Maya schedules routines and handles what their runs send`.

### Task 5: The Routines tab

**Files:**
- Create: `src/routines.ts`, `src/routines.test.ts`
- Modify: `src/tabs.ts` (`"routines"` in `Tab`, `PANES`, `asTab`; a `setRoutineCount(n)`), `index.html` (tab button after My Work with `#routines-count`, `<section id="routines" hidden>`), `src/main.ts` (pane, `routines_view` on start, `listen("routines")`, count = waiting), `src/types.ts` (the view types), `src/styles.css`
- Test: `src/routines.test.ts`

**Interfaces:**
- Consumes: Task 4's commands and event.
- Produces: `renderRoutines(root: HTMLElement, view: RoutinesView, now: number, deps: RoutinesDeps): void` (`deps.invoke`, `deps.openForm(routine | null)` for Task 6), painting with `morph`:
  - **Waiting for you (n)** first, when any: `routine name · "question"`, one button per option (`routine-answer:<id>`), a free-text reply with Send, and Dismiss.
  - **This machine**: a row per routine — a dot (`●` on, `◌` paused), name, `agent · model` (custom agents by their label), the schedule text, the last outcome with its time and summary (`✓`/`✗`/`⏱`/`■`/`↷`), `next HH:MM` (today) or `next Fri 09:00`; running → `⟳ running 1m 12s` and Stop. Buttons: Run now, Pause/Resume, History, Edit.
  - **History** expands under the row: each run's outcome, time, cost (`$0.04`), summary, notes; clicking a run shows its log (`routine_log`) in a `<pre>`.
  - **New routine** button in the header (calls `deps.openForm(null)`).
  - Empty state: `"No routines yet. A routine runs an agent on a schedule on this machine."`

- [ ] **Step 1: Write the failing tests**

```ts
it("lists waiting questions first, with their options", ...);
it("answering sends routine_answer with the option", ...);
it("a row shows agent, schedule, last outcome and next run", ...);
it("a running routine shows its timer and Stop", ...);
it("Run now, Pause and Stop send their commands with per-row pending names", ...);
it("History lists runs and opens a run's log", ...);
it("repaints keep the same nodes (morph)", ...);
```

- [ ] **Step 2: Run** `pnpm vitest run src/routines.test.ts` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `pnpm test && pnpm tsc --noEmit` → PASS.
- [ ] **Step 5: Commit** `feat: the Routines tab`.

### Task 6: The routine form

**Files:**
- Create: `src/routine-form.ts`, `src/routine-form.test.ts`
- Modify: `src/main.ts` (open the form from the tab), `src/styles.css`
- Test: `src/routine-form.test.ts`

**Interfaces:**
- Consumes: `src/agent-picker.ts` (`agentOptions`, `fillAgentSelect`, `parseAgentValue`, `agentValue`; no "Custom…" new-agent entry here — `allowNew` false); the model choices New session uses (`optionFields` in `src/newsession.ts`, or the `AgentInfo.models` list from `list_agents`), with "Default"; `routine_save`, `routine_delete`.
- Produces: `openRoutineForm(root, routine: Routine | null, deps): void` — fields: Name, Instructions (textarea; placeholder `What should the agent do? You can call a skill, e.g. /inbox-watch.`), Agent, Model, Folder (blank = Maya's own folder for it), Schedule, Time limit (minutes, default 30), On. Schedule kinds: **Every** (number + min/h, optional "only between" from–to, days), **At** (one or more times, days), **Once** (date and time), **Only when asked**. Days are seven toggle buttons Mon–Sun with "every day" when none is on.
  - Notes shown by the agent picker: when `reaches_maya` would be false (`Grok`, `Kiro`, `Antigravity`, `OpenCode`): `"This agent reaches Maya's tools only if you added them to its own settings (Settings → Maya's tools)."`; always: `"Runs are unattended. Put what needs asking (payments, account changes) in the instructions; the agent decides when to stop and ask, and small local models are less reliable at that."`
  - Save → `routine_save` (errors shown in the form); Delete (edit only) → `routine_delete` after a second click on "Delete — click again".

- [ ] **Step 1: Write the failing tests**

```ts
it("a new routine saves every field", ...);
it("each schedule kind saves its shape", ...);     // Every with window+days, At with two times, Once, Manual
it("editing fills the form from the routine", ...);
it("agents that can't reach Maya on their own get the note", ...);
it("a save error stays in the form", ...);
it("delete needs a second click", ...);
```

- [ ] **Step 2: Run** `pnpm vitest run src/routine-form.test.ts` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `pnpm test && pnpm tsc --noEmit` → PASS.
- [ ] **Step 5: Commit** `feat: create and edit routines`.

### Task 7: Release

**Files:** `RELEASE_NOTES.md`, version files via `scripts/set-version.sh`, `docs/superpowers/specs/2026-12-16-routines-design.md` (record the 3a/3b split and 3a's rulings, as PR 1b and PR 2 were recorded)

- [ ] **Step 1:** `sh scripts/set-version.sh 0.75.0`; confirm `Cargo.lock` changed.
- [ ] **Step 2:** `# 0.75.0` / `## New` in plain words: the Routines tab; what a routine is and its schedules; runs are unattended, logged, with history and cost; missed runs run once when Maya is back; Stop and the time limit; Maya's tools for runs (My Work items name the routine, notify, tell_maya, ask_user and Waiting for you, where an answer starts a new run); the three-failures banner; which agents reach Maya's tools by themselves; routines run only on this machine for now.
- [ ] **Step 3:** `cargo test --workspace && pnpm test && pnpm tsc --noEmit` → PASS.
- [ ] **Step 4: Commit** `docs: routines spec records PR 3a` and `chore(release): 0.75.0`.
