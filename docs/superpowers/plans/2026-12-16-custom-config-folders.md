# Custom Claude Config Folders Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Sessions of custom Claude agents with their own config folder (`claude-max`, where `CLAUDE_CONFIG_DIR=$HOME/.claude-max`) show on the board, get Maya's hooks, are listed in Resume and resumed with their custom command, and come back after a restart.

**Architecture:** The store reads Claude's session registry and transcripts from `~/.claude` and from each config folder its custom Claude agents use. Each registry entry and card carries the folder it came from (`config_dir`, `None` for `~/.claude`). Resume (local, remembered and relayed) picks a custom agent, lists sessions from that agent's folder, and resumes with its command. Hooks go into every folder's `settings.json`. They all run the same hook in `~/.claude/maya`, so every event lands in the one log Maya already reads.

**Tech Stack:** Rust (`core/`, `src-tauri/`), TypeScript with vitest/jsdom (`src/`).

**Spec:** `docs/superpowers/specs/2026-12-16-routines-design.md`, §1 "Custom Claude config folders" and the "PR 1b" bullet. PR 1a (custom agents, shipped in 0.72.0 as #125) is in place: `CustomAgent { id, command, kind, config_dir }` (`core/src/custom_agent.rs`), `program::terminal_program(agent, custom)`, `Program::shell_line(agent)`, the shared picker `src/agent-picker.ts`, and cap `custom-agents`.

## Global Constraints

- Maya's own folder stays `~/.claude/maya` for every agent. Only Claude Code's own files (`sessions/`, `projects/`, `settings.json`) are read from or written to another config folder.
- A config folder is used only when it is absolute and is not `~/.claude` itself, compared by path component (a trailing slash does not matter). Folders are deduplicated, and listed in the order of `config.custom_agents`.
- If a session id shows up in two folders, the first folder wins, with `~/.claude` first.
- Wording says "this machine", never "this Mac". UI repaints use `morph`, not `replaceChildren` (CLAUDE.md lore).
- Unix-only tests are gated with `#[cfg(unix)]`. Paths are compared by component (memory: Windows CI).
- Every PR bumps the version: this is a `feat`, so 0.72.0 → **0.73.0** with `sh scripts/set-version.sh 0.73.0`. It is committed with a `# 0.73.0` section in `RELEASE_NOTES.md` as `chore(release): 0.73.0`.
- **Out of scope (my rulings):**
  - **Maya's status line stays in `~/.claude` only.** Its wrapper keeps a single inner command. Cards from another folder use the transcript's context estimate and show **no account limits**, which beats showing another account's.
  - **The `maya` CLI's `hooks install` stays `~/.claude` only.**
  - **The watcher is not extended.** Hook events land in `~/.claude/maya`, which is already watched, and the 5 s tick catches the rest.

## Review Focus

1. **A custom agent deleted after its session was remembered.** Resuming must fail with a clear reason. It must not resume with plain `claude` against the wrong account (Task 2 test `a_remembered_session_whose_folder_no_agent_uses_is_not_resumed`).
2. **Two custom agents sharing one folder.** The sessions are listed once, and a remembered one resumes with the first agent that uses the folder (Task 1 `config_dirs_are_absolute_distinct_and_not_the_claude_dir`, Task 2 `remembered_sessions_resume_with_the_first_agent_using_their_folder`).
3. **The brain running on `claude-max`.** Its own session stays hidden from the board and from remembered sessions, because hiding is by session id (Task 1 `a_hidden_session_in_another_folder_stays_hidden`).
4. **An assistant on 0.72.0.** It ignores `custom` in a relayed Resume and would resume from `~/.claude`. The main refuses before sending (Task 3 `a_custom_resume_needs_the_assistant_to_say_it_can`).
5. **A config folder that does not exist yet.** It produces no cards and no error. Installing hooks creates the folder's `settings.json` (Task 1 `a_missing_config_folder_lists_nothing`, Task 4 `hooks_go_into_a_folder_that_has_no_settings_yet`).

---

### Task 1: The board reads every config folder

**Files:**
- Modify: `core/src/custom_agent.rs` (add `config_dirs`, `own_config_dir`, remove `board_note`), `core/src/registry.rs` (field), `core/src/model.rs` (`Card.config_dir`), `core/src/store.rs` (`registry()`, `transcript_path_for`, refresh, `claude_card`, limits, 1M default), `core/src/actions.rs` (`session_commands`), `core/src/remembered.rs` (`LiveSession`/`Remembered` field), `src-tauri/src/lib.rs` (`save_custom_agent` uses `own_config_dir`)
- Test: same files' `mod tests`

**Interfaces:**
- Produces:
  - `custom_agent::config_dirs(agents: &[CustomAgent], claude_dir: &Path) -> Vec<PathBuf>`: the folders of `KIND == ClaudeCode` agents per Global Constraints.
  - `custom_agent::own_config_dir(found: Option<String>, claude_dir: &Path) -> Option<String>`: `found`, unless it is `claude_dir` by component. It replaces `board_note` in `save_custom_agent`; `SavedCustomAgent.note` stays and Task 4 fills it.
  - `RegistrySession.config_dir: Option<String>` (`#[serde(skip)]`, `None` = `~/.claude`).
  - `Card.config_dir: Option<String>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`).
  - `Remembered.config_dir` and `LiveSession.config_dir: Option<String>` (serde as on `Card`), copied from the card by `LiveSession::of`.
  - `Store::config_dirs(&self) -> Vec<PathBuf>` (wraps the function with `self.config.custom_agents` and `self.claude_dir`).
  - `Store::claude_dir_of(&self, config_dir: Option<&str>) -> PathBuf`.

- [ ] **Step 1: Write the failing tests**

  In `custom_agent.rs`:
  - `config_dirs_are_absolute_distinct_and_not_the_claude_dir`. The agents are:
    - `claude-max` → `/h/.claude-max`
    - `claude-max2` → `/h/.claude-max/` (trailing slash)
    - `claude-home` → `/h/.claude`
    - `claude-rel` → `rel/dir`
    - a Codex agent with `/h/.codex-x`
    - `claude-personal` → `/h/.claude-personal`

    With claude dir `/h/.claude`, the result is `[/h/.claude-max, /h/.claude-personal]`.
  - `own_config_dir_drops_the_claude_dir_itself`:
    - `own_config_dir(Some("/h/.claude/"), "/h/.claude") == None`
    - `own_config_dir(Some("/h/.claude-max"), …) == Some("/h/.claude-max")`
    - `own_config_dir(None, …) == None`

  In `store.rs`, use the existing fake-claude-dir pattern of `refresh_builds_cards_from_a_fake_claude_dir`. Add a custom agent with `config_dir` = `<tmp>/max`, and a registry entry plus transcript under `<tmp>/max`:
  - `refresh_builds_cards_from_a_custom_agents_config_folder`: one card for the `max` session, with:
    - `config_dir == Some(<tmp>/max)`
    - the transcript's model
    - `limits == None`, even when `~/.claude` has a recorded limits reading
  - `a_session_in_both_folders_is_one_card_from_the_claude_dir`: the same session id in both registries gives one card, with `config_dir == None`.
  - `a_missing_config_folder_lists_nothing`: an agent whose folder does not exist gives only the `~/.claude` cards, and no panic.
  - `a_hidden_session_in_another_folder_stays_hidden`: `hide_session(Some(id))` on a `max` session leaves it off the cards and out of `remembered_entry`.
  - `claude_card_reads_a_custom_folders_transcript`: `claude_card(id)` for the `max` session is `Some`, with the snippet taken from the `max` transcript.

  In `remembered.rs`:
  - `a_remembered_session_keeps_its_config_folder`: `observe` with a `LiveSession { config_dir: Some("/h/.claude-max"), .. }` stores `config_dir`.
  - Its JSON leaves the key out when `None`.
  - Old JSON without the key reads as `None`.

- [ ] **Step 2: Run them and see them fail**

  Run: `cargo test -p maya-core config_dir custom_agents_config_folder both_folders missing_config_folder hidden_session_in_another claude_card_reads remembered_session_keeps`
  Expected: compile errors for the missing fields and functions.

- [ ] **Step 3: Implement**
  - `Store::registry()` lists `claude_dir/sessions` first, then `<dir>/sessions` for each `config_dirs()` entry. It sets `config_dir` on the entries from extra folders and drops ids already seen.
  - `transcript_path_for` falls back to `registry::transcript_path(&self.claude_dir_of(s.config_dir.as_deref()), s)`.
  - In `refresh_with`, set `card.config_dir = s.config_dir.clone()`. Set `limits` only on cards whose `config_dir` is `None`.
  - Compute the 1M-context default per folder, from that folder's `settings.json` (`default_window_is_1m(&Path)`).
  - In `claude_card`, set `config_dir`.
  - `session_commands` builds `Homes { claude: store.claude_dir_of(card.config_dir.as_deref()), .. }`.
  - Remove `board_note` and its test, and switch `save_custom_agent` to `own_config_dir`. It always returns `note: None` until Task 4.

- [ ] **Step 4: Run the tests**

  Run: `cargo test -p maya-core && cargo test -p maya --lib`
  Expected: all pass.

- [ ] **Step 5: Commit**

  `git commit -m "feat: the board shows sessions from custom Claude agents' own config folders"`

---

### Task 2: Resume and remembered sessions use the custom agent

**Files:**
- Modify: `core/src/resume.rs`, `core/src/actions.rs` (`list_resumable_sessions`, `resume_session`, `resume_remembered_with`, `resume_one`, `resume_relayed`), `src-tauri/src/lib.rs` (the `list_resumable_sessions` and `resume_session` commands, local path), `src-tauri/src/remembered_app.rs` if it calls the changed signatures
- Test: `core/src/resume.rs`, `core/src/actions.rs` tests

**Interfaces:**
- Consumes (Task 1): `Remembered.config_dir`, `Store::config_dirs`, `custom_agent` folders.
- Produces:
  - `resume::resume_command(agent: Harness, dir: &Path, id: &str, program: &Program) -> String`. The line is `cd <d> && <program.shell_line(agent)> <resume args> <i>`, with today's resume args per agent (`--resume`, `resume`, `--conversation`, `-r`, `--resume-id` after Kiro's `chat`, `--session`).
  - `AgentDirs::with_claude(self, claude: PathBuf) -> AgentDirs`.
  - `actions::list_resumable_sessions(l, agent, custom: Option<&str>, dir)` and `actions::resume_session(l, agent, custom: Option<&str>, dir, session_id)`. An unknown `custom` id, or one whose `kind != agent`, gives `Err("That custom agent is not on this machine.")`.
  - `actions::resume_relayed(l, agent, custom: Option<&str>, dir, session_id)`.
  - `pub const NO_CUSTOM_AGENT: &str = "no custom agent uses its config folder now"`. This is a banner reason: lowercase, with no full stop.
  - A remembered entry with `config_dir: Some(d)` resumes with the **first** `ClaudeCode` custom agent whose `config_dir` matches `d` by component. Its sessions are listed from `d`, and the line runs that agent's command. With no such agent, it fails with `NO_CUSTOM_AGENT`.

- [ ] **Step 1: Write the failing tests**

  In `resume.rs`:
  - Change `resume_commands_per_agent_quote_folder_and_id` to pass `&Program::Binary(binary_name(agent).into())`. Its expectations stay the same.
  - Add `a_custom_agent_resumes_through_its_shell_command`. With `Program::Shell { shell: "/bin/zsh", command: "claude-max" }`, `resume_command(ClaudeCode, "/r/a", "abc", &p) == "cd '/r/a' && '/bin/zsh' -ic 'claude-max \"$@\"' maya-agent --resume 'abc'"`.
  - Kiro `kiro-work` ends with `maya-agent chat --resume-id 'abc'`.

  In `actions.rs`, build on the existing `resume_refuses_ids_the_agent_did_not_record_and_resumes_known_ones` setup, with a fake terminal that records the line:
  - `resume_with_a_custom_agent_lists_and_opens_from_its_folder`:
    - A session recorded only under `<tmp>/max/projects/...` is not resumable as plain Claude Code ("No such session in that folder.").
    - With `custom = Some("agent-1")`, it is listed, and the opened line contains `-ic 'claude-max "$@"'` and `--resume '<id>'`.
  - `an_unknown_custom_agent_is_refused`: `custom = Some("agent-9")` gives `Err("That custom agent is not on this machine.")`.
  - `remembered_sessions_resume_with_the_first_agent_using_their_folder`: two agents share `<tmp>/max`, and the line uses the first one's command.
  - `a_remembered_session_whose_folder_no_agent_uses_is_not_resumed`: gives `Err(NO_CUSTOM_AGENT)`, and opens no terminal.

- [ ] **Step 2: Run them and see them fail**

  Run: `cargo test -p maya-core resume`
  Expected: compile errors for the changed signatures.

- [ ] **Step 3: Implement.** Program comes from `program::terminal_program(agent, custom)`. Resolve the agent and folders under the store lock, and leave `terminal_program` (which may look up the shell) to after the lock is released. CLAUDE.md lore: don't hold the store lock across slow work. Update every caller of the changed functions. Tauri `list_resumable_sessions` and `resume_session` gain `custom: Option<String>`; the remote path keeps passing `None` until Task 3.

- [ ] **Step 4: Run the tests**

  Run: `cargo test -p maya-core && cargo test -p maya --lib`
  Expected: all pass.

- [ ] **Step 5: Commit**

  `git commit -m "feat: resume a custom Claude agent's sessions with its own command"`

---

### Task 3: Resume a custom agent's session on another machine

**Files:**
- Modify:
  - `core/src/net/protocol.rs`: `CAP_CUSTOM_RESUME`, plus the `custom` field on `Resume` and `ListResumable`.
  - `core/src/net/merge.rs`: `RemoteBoard.custom_resume: bool` and `custom_resume_of`.
  - `core/src/net/server.rs`: set it from `can(CAP_CUSTOM_RESUME)`.
  - `core/src/net/routing.rs`: `check_remote_resume`, and `AgentsReply.custom_resume`.
  - `src-tauri/src/net_app.rs`: caps list, executor arms.
  - `src-tauri/src/lib.rs`: remote paths of `list_resumable_sessions`, `resume_session` and `list_agents`.
- Test: the same files' tests.

**Interfaces:**
- Consumes (Task 2): `actions::list_resumable_sessions(l, agent, custom, dir)` and `actions::resume_relayed(l, agent, custom, dir, id)`.
- Produces:
  - `pub const CAP_CUSTOM_RESUME: &str = "custom-resume"`.
  - `CommandKind::Resume { .., custom: Option<String> }` and `CommandKind::ListResumable { .., custom: Option<String> }`, with `#[serde(default, skip_serializing_if = "Option::is_none")]`.
  - `routing::check_remote_resume(custom: Option<&str>, remote_custom: &Option<Vec<CustomAgent>>, can: bool, machine: &str) -> Result<(), String>`. It returns `Ok` for `None`. Without the cap it gives `Err("{machine} runs an older Maya that cannot resume with custom agents.")`. Otherwise it is `check_remote_custom`.
  - `AgentsReply.custom_resume: bool` (camelCase `customResume`): `true` locally, the cap remotely.

- [ ] **Step 1: Write the failing tests**
  - `protocol.rs` `a_resume_with_a_custom_agent_round_trips`:
    - The old JSON `{"kind":"resume","dir":"d","session":"s"}` gives `custom: None`.
    - One with `custom: Some("agent-1")` round-trips.
    - With `None`, the key is left out.
    - The same for `ListResumable`.
  - `routing.rs` `a_custom_resume_needs_the_assistant_to_say_it_can`:
    - `check_remote_resume(Some("agent-1"), &Some(vec![max]), false, "laptop")` gives the older-Maya error.
    - With `true` it is `Ok`.
    - With `true` and an unknown id, it gives `"That custom agent is not on laptop."`.
    - `None` is always `Ok`.
  - `net_app.rs`: `caps_list()` contains `CAP_CUSTOM_RESUME`.
  - `server.rs`: following `pair_client_caps(.., &[CAP_CUSTOM_AGENTS])` at line ~3500, a client with `CAP_CUSTOM_RESUME` shows `custom_resume == true` on its `RemoteBoard`, and one without shows `false`.

- [ ] **Step 2: Run them and see them fail**

  Run: `cargo test -p maya-core net:: && cargo test -p maya --lib net_app`
  Expected: compile errors.

- [ ] **Step 3: Implement.**
  - The Tauri remote paths call `check_remote_resume` before `route_done` and route `custom` through.
  - The executor arms pass `custom.as_deref()` to the Task 2 functions.
  - `list_agents` fills `custom_resume`.

- [ ] **Step 4: Run the tests**

  Run: `cargo test -p maya-core && cargo test -p maya --lib`
  Expected: all pass.

- [ ] **Step 5: Commit**

  `git commit -m "feat: resume a custom agent's session on another machine"`

---

### Task 4: Maya's hooks in every config folder

**Files:**
- Modify: `core/src/hook_install.rs`, `src-tauri/src/lib.rs` (`hook_status`, `install_hook`, `remove_hook`, `save_custom_agent`)
- Test: `core/src/hook_install.rs` tests

**Interfaces:**
- Consumes (Task 1): `Store::config_dirs()` and `custom_agent::own_config_dir`.
- Produces:
  - `hook_install::hook_command() -> String`. On macOS this is the hook script's command, `"$HOME/<SCRIPT_MARKER>"`. On Linux and Windows it is the hook binary's, `"$HOME/<HOOK_MARKER>"`. Both quoted as today, and `install_script_to`, `install_with` and `install_to` use it.
  - `hook_install::install_in_folder(folder: &Path) -> Result<(), String>`. It creates `folder` if it is missing, then writes `install(settings, &hook_command())` with the same backup as today. It copies no script or binary, because those stay in `~/.claude/maya`.
  - Tauri:
    - `hook_status` is `true` only when `~/.claude` and every `config_dirs()` folder have the hooks.
    - `install_hook` installs into `~/.claude` (as today), then runs `install_in_folder` for each folder, stopping at the first error.
    - `remove_hook` runs `remove_from` on each folder.
    - `save_custom_agent`: when the saved agent has a `config_dir` and `hook_install::status(~/.claude)` is `Ok(true)`, it runs `install_in_folder`. On failure the save still succeeds, and `note` is `Some("Maya could not add her hooks to {dir}: {e}")`.

- [ ] **Step 1: Write the failing tests**
  - `hooks_go_into_a_folder_that_has_no_settings_yet`: `install_in_folder(<tmp>/max)` on a missing folder creates `<tmp>/max/settings.json`, where `is_installed` is true and every hook's command is `hook_command()`.
  - `hooks_in_a_config_folder_keep_its_settings_and_point_at_mayas_own_hook`:
    - Given an existing `{"model":"opus","hooks":{"Stop":[<user hook>]}}`, the user hook and `model` stay.
    - A `settings.json.maya-backup-*` is written.
    - No `maya/` folder is created inside `<tmp>/max`.

- [ ] **Step 2: Run them and see them fail**

  Run: `cargo test -p maya-core hook_install`
  Expected: compile errors.

- [ ] **Step 3: Implement** as in the Interfaces above. The Tauri commands read `config_dirs()` under the lock, then release it before touching files.

- [ ] **Step 4: Run the tests**

  Run: `cargo test -p maya-core && cargo test -p maya --lib`
  Expected: all pass.

- [ ] **Step 5: Commit**

  `git commit -m "feat: Maya's hooks go into custom Claude agents' config folders"`

---

### Task 5: The Resume dialog offers custom agents, and the 1a notes go

**Files:**
- Modify: `src/resume.ts`, `src/newsession.ts` (drop the board note), `src/settings.ts` (drop the note in the custom agents list), `src/custom-agent-form.ts` (show `note` if it does not already)
- Test: `src/resume*.test.ts` (whichever file tests the Resume dialog; create `src/resume-custom.test.ts` if none fits), `src/newsession-flow.test.ts`, the settings tests that assert the note

**Interfaces:**
- Consumes:
  - `list_agents` reply `{ agents, names, terminals?, custom?: CustomAgent[], customResume?: boolean }` (Task 3).
  - `agentOptions`, `agentValue` and `parseAgentValue` from `src/agent-picker.ts`.
  - The invoke args `list_resumable_sessions { dir, machine, agent, custom? }` and `resume_session { dir, sessionId, machine, agent, custom?, terminal? }`.
- Produces: `ResumeModel.custom?: string` and `ResumeModel.customAgents: CustomAgent[]`. `customAgents` is empty unless the reply has `customResume === true`.

- [ ] **Step 1: Write the failing tests** (vitest/jsdom, invoke mocked as the existing Resume tests do):
  - `the agent list offers the machine's custom agents after the built-in ones`:
    - The reply has `custom: [{id:"agent-1",command:"claude-max",kind:"claude-code"}]` and `customResume: true`.
    - The select's options include the label `claude-max · Claude Code`, after `Claude Code`.
    - The list does not offer `Custom…`.
  - `picking a custom agent lists and resumes with it`:
    - After you pick it, `list_resumable_sessions` is invoked with `custom: "agent-1"` and `agent: "claude-code"`.
    - Clicking Resume invokes `resume_session` with `custom: "agent-1"`.
  - `a machine that cannot resume with custom agents offers none`: with `customResume` missing, there is no `claude-max` option.
  - Delete the two `newsession-flow.test.ts` expectations of "won't show on the board yet", and the settings one. Replace them with `expect(document.querySelector(".newsession__board-note")).toBeNull()`.

- [ ] **Step 2: Run them and see them fail**

  Run: `pnpm vitest run src/resume src/newsession-flow.test.ts src/settings`
  Expected: the new tests fail.

- [ ] **Step 3: Implement.**
  - The Resume agent `<select>` is filled by `fillAgentSelect(select, agentOptions(m.agents, m.customAgents, false), agentValue(m.agent, m.custom))`.
  - Its change handler uses `parseAgentValue`, and `onAgent(agent, custom?)` stores both.
  - `chooseMachine` resets `custom` and `customAgents`.
  - The select shows when there is more than one option, counting custom agents.

- [ ] **Step 4: Run the tests**

  Run: `pnpm vitest run && pnpm tsc --noEmit`
  Expected: all pass.

- [ ] **Step 5: Commit**

  `git commit -m "feat: the Resume dialog offers custom agents"`

---

### Task 6: Release 0.73.0

**Files:** `RELEASE_NOTES.md`, the version files via `scripts/set-version.sh`, and `docs/superpowers/specs/2026-12-16-routines-design.md`. In the spec, change "Until PR 1b" to past tense and note the Global Constraints rulings.

- [ ] **Step 1:** `sh scripts/set-version.sh 0.73.0`, then check that `Cargo.lock` changed (memory: set-version can miss the lockfile).
- [ ] **Step 2:** Add `# 0.73.0` / `## New` at the top of `RELEASE_NOTES.md`, with these bullets:
  - Sessions of custom Claude agents that use their own config folder (like `claude-max`) now show on the board.
  - Resume lists those sessions and reopens them with the same command.
  - Sessions running when Maya stopped come back with it, too.
  - Installing Maya's hooks in Settings also installs them in those folders.
  - Their cards show no account limits.
- [ ] **Step 3:** Run the full suites: `cargo test --workspace` and `pnpm vitest run`, all pass.
- [ ] **Step 4:** `git commit -m "chore(release): 0.73.0"` (the spec edit goes in as `docs:`, in its own commit).
